//! One connection: handshake, then request after request until it ends.

use std::sync::Arc;
use std::time::Duration;

use graftwood_proto::wire::{
    ClientHello, DEPRECATED_VERSIONS, ErrorCode, FrameError, Reply, Request, SUPPORTED_VERSIONS,
    ServerHello, WireError, encode_reply,
};
use tokio::time::timeout;

use super::frames::{read_frame, write_frame};
use super::{Context, Handler, Identity, Stream, TlsAcceptor};

/// Hellos are small. Anything bigger is not a hello.
const MAX_HELLO: usize = 64 * 1024;

/// How long to spend telling a turned-away connection why.
const REJECT_TIME: Duration = Duration::from_secs(2);

/// Tell a connection the server is full, and close it.
pub(super) async fn reject_busy<H>(
    mut stream: Box<dyn Stream>,
    peer: String,
    tls: bool,
    ctx: Arc<Context<H>>,
) where
    H: Handler,
{
    tracing::warn!(%peer, "rejecting a connection: at capacity");
    ctx.config.metrics.connection_rejected();
    let hello = ServerHello::Rejected(WireError::new(
        ErrorCode::Unavailable,
        "the server is at its connection limit, try again shortly",
    ));
    // Over TLS the client is owed a handshake before anything readable, and
    // doing one for a connection we are turning away would cost what the limit
    // protects. Those are simply closed.
    if !tls {
        let _ = timeout(REJECT_TIME, write_frame(&mut stream, &hello.encode())).await;
    }
    drop(ctx);
}

/// Counts a connection as open until it is dropped.
struct Open(Arc<super::metrics::Metrics>);

impl Open {
    fn new(metrics: &Arc<super::metrics::Metrics>) -> Self {
        metrics.connection_opened();
        Self(Arc::clone(metrics))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.connection_closed();
    }
}

/// Serve one connection to its end.
pub(super) async fn run<H>(
    stream: Box<dyn Stream>,
    peer: String,
    tls: Option<TlsAcceptor>,
    ctx: Arc<Context<H>>,
) where
    H: Handler,
{
    let _open = Open::new(&ctx.config.metrics);
    let mut stream: Box<dyn Stream> = match tls {
        None => stream,
        Some(acceptor) => {
            match timeout(ctx.config.handshake_timeout, acceptor.accept(stream)).await {
                Ok(Ok(secured)) => Box::new(secured),
                Ok(Err(err)) => {
                    tracing::debug!(%peer, "TLS handshake failed: {err}");
                    return;
                }
                Err(_) => {
                    tracing::debug!(%peer, "TLS handshake timed out");
                    return;
                }
            }
        }
    };
    let (version, who, _lease) = match handshake(&mut stream, &peer, &ctx).await {
        Ok(Some(accepted)) => accepted,
        Ok(None) => return,
        Err(err) => {
            tracing::debug!(%peer, "handshake failed: {err}");
            return;
        }
    };
    tracing::debug!(%peer, "connected");
    if let Err(err) = requests(&mut stream, &peer, version, &who, &ctx).await {
        tracing::debug!(%peer, "connection ended: {err}");
    }
}

/// Exchange hellos. `Ok(Some((version, who)))` means the client is in as `who`,
/// speaking that protocol version, and `Ok(None)` that it was
/// refused and told why.
async fn handshake<H>(
    stream: &mut Box<dyn Stream>,
    peer: &str,
    ctx: &Context<H>,
) -> Result<Option<(u16, Identity, Option<super::limiter::Lease>)>, FrameError>
where
    H: Handler,
{
    let budget = ctx.config.handshake_timeout;
    let frame = match read_frame(stream, MAX_HELLO, budget, budget).await? {
        Some(frame) => frame,
        None => return Ok(None),
    };

    let refuse =
        |code: ErrorCode, message: String| ServerHello::Rejected(WireError::new(code, message));
    let mut who = None;
    let mut lease = None;
    let reply = match ClientHello::decode(&frame) {
        Err(_) => refuse(
            ErrorCode::BadRequest,
            "this is not a graftwood hello".into(),
        ),
        Ok(hello) => match hello.negotiate(SUPPORTED_VERSIONS) {
            None => refuse(
                ErrorCode::UnsupportedVersion,
                format!("this server speaks protocol versions {SUPPORTED_VERSIONS:?}"),
            ),
            Some(version) => match ctx.auth.authenticate(&hello.credentials) {
                Err(err) => {
                    tracing::warn!(%peer, client = %hello.client, "authentication failed: {err}");
                    ctx.config.metrics.auth_failed();
                    refuse(ErrorCode::Unauthorized, err.to_string())
                }
                Ok(identity) => match ctx.config.limiter.open(&identity) {
                    None => {
                        ctx.config.metrics.rate_limited();
                        tracing::warn!(%peer, who = %identity, "too many connections for this identity");
                        refuse(
                            ErrorCode::RateLimited,
                            "this identity has too many connections open: close one or retry shortly".into(),
                        )
                    }
                    Some(l) => {
                        lease = Some(l);
                        tracing::info!(%peer, client = %hello.client, version, who = %identity, "client accepted");
                        if DEPRECATED_VERSIONS.contains(&version) {
                            tracing::warn!(
                                %peer, client = %hello.client, version, who = %identity,
                                "this client speaks protocol version {version}, which is deprecated and will be removed: upgrade it"
                            );
                        }
                        who = Some(identity);
                        ServerHello::Accepted {
                            version,
                            server: ctx.config.server_name.clone(),
                            max_frame: ctx.config.max_frame as u64,
                        }
                    }
                },
            },
        },
    };
    let accepted = match (&reply, who) {
        (ServerHello::Accepted { version, .. }, Some(who)) => Some((*version, who, lease)),
        _ => None,
    };
    write_frame(stream, &reply.encode()).await?;
    Ok(accepted)
}

/// Answer requests until the client leaves, the connection fails, or the
/// server shuts down. A request that is running when shutdown starts is
/// finished and answered first.
async fn requests<H>(
    stream: &mut Box<dyn Stream>,
    peer: &str,
    version: u16,
    who: &Identity,
    ctx: &Arc<Context<H>>,
) -> Result<(), FrameError>
where
    H: Handler,
{
    let cfg = &ctx.config;
    let mut stop = ctx.shutdown.clone();
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        let frame = tokio::select! {
            frame = read_frame(stream, cfg.max_frame, cfg.idle_timeout, cfg.stall_timeout) => frame,
            _ = stop.changed() => return Ok(()),
        };
        let payload = match frame {
            Ok(Some(payload)) => payload,
            Ok(None) => return Ok(()),
            Err(FrameError::TooLarge { len, max }) => {
                // The body was not read, so the stream cannot be resynchronised:
                // say why, then close.
                let error = WireError::new(
                    ErrorCode::TooLarge,
                    format!("a frame of {len} bytes exceeds the limit of {max}"),
                );
                let _ = write_frame(stream, &encode_reply(0, &Err(error))).await;
                return Err(FrameError::TooLarge { len, max });
            }
            Err(err) => return Err(err),
        };

        let (request_id, reply) = match Request::decode(&payload) {
            Ok((id, request)) => {
                let opcode = request.opcode();
                let op = super::metrics::Metrics::op_name(opcode);
                // Everything logged while this request runs, including by the
                // handler on its own thread, carries these fields.
                let span = tracing::info_span!("request", %peer, who = %who, op, id);
                let started = std::time::Instant::now();
                let upload = match &request {
                    Request::UploadBlob { frame, .. } => frame.len() as u64,
                    Request::UploadBlobs { blobs, .. } => {
                        blobs.iter().map(|(_, frame)| frame.len() as u64).sum()
                    }
                    _ => 0,
                };
                let limited = if opcode == 0 {
                    Ok(())
                } else {
                    cfg.limiter.admit(who, upload)
                };
                let reply = if let Err(wait) = limited {
                    cfg.metrics.rate_limited();
                    let ms = wait.as_millis().max(1);
                    tracing::debug!(parent: &span, wait_ms = ms as u64, "rate limited");
                    Err(WireError::new(
                        ErrorCode::RateLimited,
                        format!("rate limit exceeded: retry in {ms} ms"),
                    ))
                } else if request.min_version() > version {
                    // An operation the agreed version does not have.
                    let error = WireError::new(
                        ErrorCode::BadRequest,
                        format!(
                            "operation {} needs protocol version {}, but this connection uses {version}",
                            request.opcode(),
                            request.min_version()
                        ),
                    );
                    Err(error)
                } else {
                    run_blocking(ctx, who, request, span.clone()).await
                };
                let took = started.elapsed();
                cfg.metrics.request(opcode, took, &reply);
                let slow = took > cfg.slow_request && opcode != 12;
                if slow {
                    cfg.metrics.slow_request();
                }
                let _in = span.enter();
                match &reply {
                    Ok(_) if slow => tracing::warn!(ms = took.as_millis() as u64, "slow request"),
                    Ok(_) => tracing::debug!(ms = took.as_millis() as u64, "request done"),
                    Err(e) if matches!(e.code, ErrorCode::Internal) => {
                        tracing::error!(ms = took.as_millis() as u64, error = %e, "request failed")
                    }
                    Err(e) => {
                        tracing::debug!(ms = took.as_millis() as u64, error = %e, "request refused")
                    }
                }
                (id, reply)
            }
            Err(err) => {
                // A well-framed message we cannot read. Frames delimit
                // messages, so the connection stays usable.
                (
                    0,
                    Err(WireError::new(
                        ErrorCode::BadRequest,
                        format!("could not read the request: {err}"),
                    )),
                )
            }
        };
        write_frame(stream, &encode_reply(request_id, &reply)).await?;
    }
}

/// Run a request on the blocking pool: operations are synchronous and may wait
/// on storage or on a ref to move.
async fn run_blocking<H>(
    ctx: &Arc<Context<H>>,
    who: &Identity,
    request: Request,
    span: tracing::Span,
) -> Reply
where
    H: Handler,
{
    let handler = Arc::clone(&ctx.handler);
    let who = who.clone();
    match tokio::task::spawn_blocking(move || span.in_scope(|| handler.handle_as(&who, request)))
        .await
    {
        Ok(reply) => reply,
        Err(err) => {
            // A panic inside an operation. Report it and keep the connection.
            tracing::error!("a request panicked: {err}");
            Err(WireError::new(ErrorCode::Internal, "internal error"))
        }
    }
}

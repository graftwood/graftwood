//! Async reading and writing of frames (the format is in `docs/wire.md`).

use std::time::Duration;

use graftwood_proto::wire::{FrameError, HEADER_LEN, frame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

const CHUNK: usize = 64 * 1024;

fn stalled() -> FrameError {
    FrameError::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the peer stopped sending in the middle of a frame",
    ))
}

/// Read one frame.
///
/// `first_wait` is how long to wait for the first byte, which is how long a
/// connection may sit idle between requests. `stall` is how long any single
/// read may then take, so a peer that starts a frame and stops cannot hold the
/// connection, while a large frame on a slow link is fine as long as it keeps
/// arriving.
///
/// `Ok(None)` means the peer closed the connection cleanly between frames.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    max: usize,
    first_wait: Duration,
    stall: Duration,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut prefix = [0u8; HEADER_LEN];
    let mut filled = 0;
    while filled < HEADER_LEN {
        let wait = if filled == 0 { first_wait } else { stall };
        match timeout(wait, reader.read(&mut prefix[filled..])).await {
            Err(_) if filled == 0 => {
                return Err(FrameError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "idle",
                )));
            }
            Err(_) => return Err(stalled()),
            Ok(Ok(0)) if filled == 0 => return Ok(None),
            Ok(Ok(0)) => return Err(FrameError::Truncated),
            Ok(Ok(n)) => filled += n,
            Ok(Err(err)) => return Err(err.into()),
        }
    }
    let len = u64::from(u32::from_be_bytes(prefix));
    if len > max as u64 {
        return Err(FrameError::TooLarge { len, max });
    }

    let len = len as usize;
    let mut payload = Vec::new();
    while payload.len() < len {
        let take = CHUNK.min(len - payload.len());
        let start = payload.len();
        payload.resize(start + take, 0);
        match timeout(stall, reader.read_exact(&mut payload[start..])).await {
            Err(_) => return Err(stalled()),
            Ok(Ok(_)) => {}
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(FrameError::Truncated);
            }
            Ok(Err(err)) => return Err(err.into()),
        }
    }
    Ok(Some(payload))
}

/// Write one frame and flush it.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), FrameError> {
    writer.write_all(&frame::header(payload.len())?).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

//! What the transport measures about itself (task 8.2, ADR 0053).
//!
//! Every tier serves requests through the same transport, so every tier
//! reports the same figures in the same shape: requests, errors and latency
//! per operation, and connections. Recording is a few atomic additions per
//! request, with no locks and no allocation, so it is on all the time.

use std::fmt::{self, Write};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use graftwood_proto::wire::{ErrorCode, Reply};

/// Operation numbers 0 to 28, by name. Anything above is `other`.
const OPS: [&str; 30] = [
    "ping",
    "get_changeset",
    "get_root_tree",
    "get_tree",
    "get_blob",
    "upload_blob",
    "missing_blobs",
    "create_changeset",
    "get_ref",
    "list_refs",
    "move_ref",
    "delete_ref",
    "ref_updates",
    "land",
    "merge",
    "rebase",
    "rebase_stack",
    "revert",
    "history",
    "diff_changesets",
    "diff_against_merge_base",
    "merge_bases",
    "is_ancestor",
    "is_landed",
    "list_unlanded",
    "path_history",
    "blame",
    "copies_in",
    "search_paths",
    "upload_blobs",
];

/// Latency bucket upper bounds, in seconds.
const BOUNDS: [f64; 12] = [
    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// Error codes 1 to 19 by name, then everything else.
const CODES: [&str; 22] = [
    "none",
    "internal",
    "bad_request",
    "id_mismatch",
    "too_large",
    "missing_blob",
    "missing_changeset",
    "invalid_change",
    "invalid_changeset",
    "ref_not_allowed",
    "ref_not_deletable",
    "not_fast_forward",
    "multiple_merge_bases",
    "cannot_rebase",
    "bad_cursor",
    "limit_exceeded",
    "unauthorized",
    "unsupported_version",
    "unavailable",
    "forbidden",
    "rate_limited",
    "other",
];

#[derive(Default)]
struct Op {
    requests: AtomicU64,
    errors: AtomicU64,
    micros: AtomicU64,
    /// Not cumulative: each request is counted in the first bucket it fits.
    /// The last slot is everything over the largest bound.
    buckets: [AtomicU64; BOUNDS.len() + 1],
}

/// Counters for one transport, shared by all its connections.
#[derive(Default)]
pub struct Metrics {
    ops: [Op; OPS.len() + 1],
    errors_by_code: [AtomicU64; CODES.len()],
    active: AtomicI64,
    accepted: AtomicU64,
    rejected: AtomicU64,
    auth_failures: AtomicU64,
    slow: AtomicU64,
    limited: AtomicU64,
}

impl fmt::Debug for Metrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Metrics")
    }
}

impl Metrics {
    pub fn op_name(opcode: u8) -> &'static str {
        OPS.get(usize::from(opcode)).copied().unwrap_or("other")
    }

    /// Count a finished request.
    pub fn request(&self, opcode: u8, took: Duration, reply: &Reply) {
        let op = &self.ops[usize::from(opcode).min(OPS.len())];
        op.requests.fetch_add(1, Relaxed);
        op.micros
            .fetch_add(u64::try_from(took.as_micros()).unwrap_or(u64::MAX), Relaxed);
        let secs = took.as_secs_f64();
        let slot = BOUNDS
            .iter()
            .position(|b| secs <= *b)
            .unwrap_or(BOUNDS.len());
        op.buckets[slot].fetch_add(1, Relaxed);
        if let Err(err) = reply {
            op.errors.fetch_add(1, Relaxed);
            let code = usize::from(err.code.to_u8()).min(CODES.len() - 1);
            let code = if matches!(err.code, ErrorCode::Other(_)) {
                CODES.len() - 1
            } else {
                code
            };
            self.errors_by_code[code].fetch_add(1, Relaxed);
        }
    }

    pub fn connection_opened(&self) {
        self.accepted.fetch_add(1, Relaxed);
        self.active.fetch_add(1, Relaxed);
    }

    pub fn connection_closed(&self) {
        self.active.fetch_sub(1, Relaxed);
    }

    pub fn connection_rejected(&self) {
        self.rejected.fetch_add(1, Relaxed);
    }

    pub fn auth_failed(&self) {
        self.auth_failures.fetch_add(1, Relaxed);
    }

    pub fn rate_limited(&self) {
        self.limited.fetch_add(1, Relaxed);
    }

    pub fn slow_request(&self) {
        self.slow.fetch_add(1, Relaxed);
    }

    pub fn requests_total(&self) -> u64 {
        self.ops.iter().map(|o| o.requests.load(Relaxed)).sum()
    }

    pub fn errors_total(&self) -> u64 {
        self.ops.iter().map(|o| o.errors.load(Relaxed)).sum()
    }

    pub fn active_connections(&self) -> i64 {
        self.active.load(Relaxed)
    }

    pub fn auth_failures(&self) -> u64 {
        self.auth_failures.load(Relaxed)
    }

    /// The Prometheus text format, every series labelled with the tier.
    pub fn render(&self, tier: &str) -> String {
        let mut o = String::new();
        let family = |o: &mut String, name: &str, kind: &str, help: &str| {
            let _ = writeln!(
                o,
                "# HELP graftwood_{name} {help}\n# TYPE graftwood_{name} {kind}"
            );
        };

        family(
            &mut o,
            "wire_requests_total",
            "counter",
            "Requests answered, by operation.",
        );
        for (i, op) in self.ops.iter().enumerate() {
            let n = op.requests.load(Relaxed);
            if n > 0 {
                let name = Self::op_name(i as u8);
                let _ = writeln!(
                    o,
                    "graftwood_wire_requests_total{{tier=\"{tier}\",op=\"{name}\"}} {n}"
                );
            }
        }
        family(
            &mut o,
            "wire_request_errors_total",
            "counter",
            "Requests answered with an error, by operation.",
        );
        for (i, op) in self.ops.iter().enumerate() {
            let n = op.errors.load(Relaxed);
            if n > 0 {
                let name = Self::op_name(i as u8);
                let _ = writeln!(
                    o,
                    "graftwood_wire_request_errors_total{{tier=\"{tier}\",op=\"{name}\"}} {n}"
                );
            }
        }
        family(
            &mut o,
            "wire_errors_total",
            "counter",
            "Error replies, by error code.",
        );
        for (i, c) in self.errors_by_code.iter().enumerate() {
            let n = c.load(Relaxed);
            if n > 0 {
                let _ = writeln!(
                    o,
                    "graftwood_wire_errors_total{{tier=\"{tier}\",code=\"{}\"}} {n}",
                    CODES[i]
                );
            }
        }
        family(
            &mut o,
            "wire_request_seconds",
            "histogram",
            "Time to answer a request, by operation.",
        );
        for (i, op) in self.ops.iter().enumerate() {
            let count = op.requests.load(Relaxed);
            if count == 0 {
                continue;
            }
            let name = Self::op_name(i as u8);
            let mut running = 0;
            for (b, bound) in BOUNDS.iter().enumerate() {
                running += op.buckets[b].load(Relaxed);
                let _ = writeln!(
                    o,
                    "graftwood_wire_request_seconds_bucket{{tier=\"{tier}\",op=\"{name}\",le=\"{bound}\"}} {running}"
                );
            }
            let _ = writeln!(
                o,
                "graftwood_wire_request_seconds_bucket{{tier=\"{tier}\",op=\"{name}\",le=\"+Inf\"}} {count}"
            );
            let sum = op.micros.load(Relaxed) as f64 / 1e6;
            let _ = writeln!(
                o,
                "graftwood_wire_request_seconds_sum{{tier=\"{tier}\",op=\"{name}\"}} {sum}"
            );
            let _ = writeln!(
                o,
                "graftwood_wire_request_seconds_count{{tier=\"{tier}\",op=\"{name}\"}} {count}"
            );
        }
        let single = |o: &mut String, name: &str, kind: &str, help: &str, value: i64| {
            family(o, name, kind, help);
            let _ = writeln!(o, "graftwood_{name}{{tier=\"{tier}\"}} {value}");
        };
        single(
            &mut o,
            "connections_active",
            "gauge",
            "Connections open now.",
            self.active.load(Relaxed),
        );
        single(
            &mut o,
            "connections_total",
            "counter",
            "Connections accepted.",
            self.accepted.load(Relaxed) as i64,
        );
        single(
            &mut o,
            "connections_rejected_total",
            "counter",
            "Connections turned away at the limit.",
            self.rejected.load(Relaxed) as i64,
        );
        single(
            &mut o,
            "auth_failures_total",
            "counter",
            "Clients refused for bad credentials.",
            self.auth_failures.load(Relaxed) as i64,
        );
        single(
            &mut o,
            "rate_limited_total",
            "counter",
            "Requests or connections refused by a rate limit or quota.",
            self.limited.load(Relaxed) as i64,
        );
        single(
            &mut o,
            "slow_requests_total",
            "counter",
            "Requests slower than the slow-request limit.",
            self.slow.load(Relaxed) as i64,
        );
        o
    }
}

#[cfg(test)]
mod tests {
    use graftwood_proto::wire::WireError;

    use super::*;

    #[test]
    fn requests_errors_and_latency_are_counted_per_operation() {
        let m = Metrics::default();
        m.request(
            4,
            Duration::from_micros(500),
            &Ok(graftwood_proto::wire::Response::Pong),
        );
        m.request(
            4,
            Duration::from_millis(300),
            &Err(WireError::new(ErrorCode::Forbidden, "no")),
        );
        m.request(
            200,
            Duration::from_secs(60),
            &Err(WireError::new(ErrorCode::Other(77), "?")),
        );
        assert_eq!(m.requests_total(), 3);
        assert_eq!(m.errors_total(), 2);

        let text = m.render("cache");
        assert!(
            text.contains("graftwood_wire_requests_total{tier=\"cache\",op=\"get_blob\"} 2"),
            "{text}"
        );
        assert!(
            text.contains("graftwood_wire_request_errors_total{tier=\"cache\",op=\"get_blob\"} 1")
        );
        assert!(text.contains("graftwood_wire_requests_total{tier=\"cache\",op=\"other\"} 1"));
        assert!(text.contains("graftwood_wire_errors_total{tier=\"cache\",code=\"forbidden\"} 1"));
        assert!(text.contains("graftwood_wire_errors_total{tier=\"cache\",code=\"other\"} 1"));
        // Buckets are cumulative: 0.5 ms is under every bound, 300 ms from 0.5 s.
        assert!(text.contains("op=\"get_blob\",le=\"0.001\"} 1"));
        assert!(text.contains("op=\"get_blob\",le=\"0.25\"} 1"));
        assert!(text.contains("op=\"get_blob\",le=\"0.5\"} 2"));
        assert!(text.contains("op=\"get_blob\",le=\"+Inf\"} 2"));
        assert!(
            text.contains("graftwood_wire_request_seconds_count{tier=\"cache\",op=\"get_blob\"} 2")
        );
    }

    #[test]
    fn connections_are_a_gauge_and_a_counter() {
        let m = Metrics::default();
        m.connection_opened();
        m.connection_opened();
        m.connection_closed();
        m.connection_rejected();
        m.auth_failed();
        let text = m.render("server");
        assert!(text.contains("graftwood_connections_active{tier=\"server\"} 1"));
        assert!(text.contains("graftwood_connections_total{tier=\"server\"} 2"));
        assert!(text.contains("graftwood_connections_rejected_total{tier=\"server\"} 1"));
        assert!(text.contains("graftwood_auth_failures_total{tier=\"server\"} 1"));
    }
}

//! What a tier reports about itself (task 6.7, ADR 0045).
//!
//! The number that matters is the hit rate: the share of object requests a
//! tier answered without asking the tier above. The design target is above
//! 99% at every tier, so a cache failure or a cold start is visible as a
//! dip, and the tier above is shown to be protected. Everything is exposed in
//! the Prometheus text format at `/metrics` on the health listener.

use std::fmt::Write;

/// Writes metric lines for one tier.
pub struct Prom {
    tier: &'static str,
    out: String,
}

impl Prom {
    pub fn new(tier: &'static str) -> Self {
        Self {
            tier,
            out: String::new(),
        }
    }

    fn line(&mut self, kind: &str, name: &str, help: &str, value: impl std::fmt::Display) {
        let tier = self.tier;
        let _ = writeln!(
            self.out,
            "# HELP graftwood_{name} {help}\n# TYPE graftwood_{name} {kind}\ngraftwood_{name}{{tier=\"{tier}\"}} {value}"
        );
    }

    pub fn counter(&mut self, name: &str, help: &str, value: u64) {
        self.line("counter", name, help, value);
    }

    pub fn gauge(&mut self, name: &str, help: &str, value: impl std::fmt::Display) {
        self.line("gauge", name, help, value);
    }

    pub fn finish(self) -> String {
        self.out
    }
}

/// Something that can report its numbers.
pub trait Metered {
    fn report(&self, out: &mut Prom);
}

/// The share of requests answered without asking above, from 0 to 1, or 1
/// for a tier nobody has asked anything yet (it has failed nobody).
pub fn hit_rate(answered_here: u64, asked_above: u64) -> f64 {
    let total = answered_here + asked_above;
    if total == 0 {
        1.0
    } else {
        answered_here as f64 / total as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_is_the_share_answered_here() {
        assert_eq!(hit_rate(0, 0), 1.0);
        assert_eq!(hit_rate(99, 1), 0.99);
        assert_eq!(hit_rate(0, 5), 0.0);
    }

    #[test]
    fn lines_are_in_the_prometheus_format() {
        let mut p = Prom::new("cache");
        p.counter("requests_total", "Requests.", 7);
        p.gauge("hit_rate", "Hit rate.", 0.5);
        let text = p.finish();
        assert!(text.contains(
            "# TYPE graftwood_requests_total counter\ngraftwood_requests_total{tier=\"cache\"} 7\n"
        ));
        assert!(text.contains("graftwood_hit_rate{tier=\"cache\"} 0.5\n"));
    }
}

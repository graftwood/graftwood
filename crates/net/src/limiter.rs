//! Rate limits and quotas per caller (task 8.3, ADR 0054).
//!
//! One caller must not be able to starve the rest: a CI job in a loop, a
//! stuck client retrying without a pause, a token leaked to something that
//! hammers. Each identity gets a token bucket for requests, a second one for
//! uploaded bytes, and a cap on open connections. The transport asks before
//! it runs a request, so every tier enforces the same limits the same way.
//! A refused request costs the server almost nothing: it is answered before
//! the handler or the store is touched.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::Identity;

/// What every caller gets unless an override says otherwise. Zero means
/// unlimited, so the defaults change nothing.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Quotas {
    /// Sustained requests per second per identity. `Ping` is never counted.
    pub requests_per_sec: f64,
    /// How many requests may arrive at once after a quiet time. Zero means
    /// twice the rate (at least one).
    pub request_burst: u32,
    /// Sustained uploaded blob bytes per second per identity.
    pub upload_bytes_per_sec: u64,
    /// Zero means twice the rate.
    pub upload_burst_bytes: u64,
    /// Most connections open at once per identity.
    pub max_connections: usize,
    /// Different numbers for particular identities.
    #[serde(rename = "override")]
    pub overrides: Vec<Override>,
}

/// Replaces some of the defaults for one identity, named as `kind:name`
/// (`job:nightly`). `unlimited` lifts every limit, for the identity the tiers
/// use to talk upstream, for example.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Override {
    pub who: String,
    pub unlimited: bool,
    pub requests_per_sec: Option<f64>,
    pub request_burst: Option<u32>,
    pub upload_bytes_per_sec: Option<u64>,
    pub upload_burst_bytes: Option<u64>,
    pub max_connections: Option<usize>,
}

impl Quotas {
    /// Whether any limit is set at all.
    pub fn any(&self) -> bool {
        self.requests_per_sec > 0.0
            || self.upload_bytes_per_sec > 0
            || self.max_connections > 0
            || !self.overrides.is_empty()
    }

    /// Why these numbers cannot be used, if they cannot.
    pub fn check(&self) -> Result<(), String> {
        let rates = std::iter::once(("quota", self.requests_per_sec)).chain(
            self.overrides
                .iter()
                .filter_map(|o| o.requests_per_sec.map(|r| ("a quota override", r))),
        );
        for (what, rate) in rates {
            if !rate.is_finite() || rate < 0.0 {
                return Err(format!("{what} requests_per_sec must be zero or more"));
            }
        }
        for o in &self.overrides {
            if o.who
                .split_once(':')
                .is_none_or(|(k, n)| k.is_empty() || n.is_empty())
            {
                return Err(format!(
                    "a quota override names `{}`: write the identity as kind:name",
                    o.who
                ));
            }
        }
        Ok(())
    }
}

/// The numbers that apply to one identity.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Effective {
    req_rate: f64,
    req_burst: f64,
    up_rate: f64,
    up_burst: f64,
    conns: usize,
}

impl Effective {
    fn unlimited() -> Self {
        Self {
            req_rate: 0.0,
            req_burst: 0.0,
            up_rate: 0.0,
            up_burst: 0.0,
            conns: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn full(burst: f64, now: Instant) -> Self {
        Self {
            tokens: burst,
            at: now,
        }
    }

    /// Take `cost`, or say how long until it could be taken.
    fn take(&mut self, cost: f64, rate: f64, burst: f64, now: Instant) -> Result<(), Duration> {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate).min(burst);
        self.at = now;
        // Something bigger than the whole bucket could never be admitted, so
        // it is charged the whole bucket.
        let cost = cost.min(burst);
        if self.tokens >= cost {
            self.tokens -= cost;
            Ok(())
        } else {
            Err(Duration::from_secs_f64((cost - self.tokens) / rate))
        }
    }
}

struct Entry {
    requests: Bucket,
    uploads: Bucket,
    connections: usize,
    last_seen: Instant,
}

/// Enforces `Quotas`. Cheap to share.
pub struct Limiter {
    quotas: Quotas,
    state: Mutex<HashMap<String, Entry>>,
}

impl std::fmt::Debug for Limiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Limiter")
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(Quotas::default())
    }
}

/// How many identities are remembered before idle ones are forgotten.
const REMEMBER: usize = 4096;
const IDLE: Duration = Duration::from_secs(600);

impl Limiter {
    pub fn new(quotas: Quotas) -> Self {
        Self {
            quotas,
            state: Mutex::new(HashMap::new()),
        }
    }

    fn effective(&self, who: &str) -> Effective {
        let q = &self.quotas;
        let mut e = Effective {
            req_rate: q.requests_per_sec,
            req_burst: burst(q.request_burst as f64, q.requests_per_sec, 1.0),
            up_rate: q.upload_bytes_per_sec as f64,
            up_burst: burst(
                q.upload_burst_bytes as f64,
                q.upload_bytes_per_sec as f64,
                1.0,
            ),
            conns: q.max_connections,
        };
        if let Some(o) = q.overrides.iter().find(|o| o.who == who) {
            if o.unlimited {
                return Effective::unlimited();
            }
            if let Some(r) = o.requests_per_sec {
                e.req_rate = r;
                e.req_burst = burst(o.request_burst.map_or(0.0, f64::from), r, 1.0);
            } else if let Some(b) = o.request_burst {
                e.req_burst = burst(f64::from(b), e.req_rate, 1.0);
            }
            if let Some(r) = o.upload_bytes_per_sec {
                e.up_rate = r as f64;
                e.up_burst = burst(
                    o.upload_burst_bytes.map_or(0.0, |b| b as f64),
                    r as f64,
                    1.0,
                );
            } else if let Some(b) = o.upload_burst_bytes {
                e.up_burst = burst(b as f64, e.up_rate, 1.0);
            }
            if let Some(c) = o.max_connections {
                e.conns = c;
            }
        }
        e
    }

    fn entry<'a>(
        map: &'a mut HashMap<String, Entry>,
        who: &str,
        e: &Effective,
        now: Instant,
    ) -> &'a mut Entry {
        if map.len() >= REMEMBER && !map.contains_key(who) {
            map.retain(|_, v| v.connections > 0 || now.duration_since(v.last_seen) < IDLE);
        }
        let entry = map.entry(who.to_owned()).or_insert_with(|| Entry {
            requests: Bucket::full(e.req_burst, now),
            uploads: Bucket::full(e.up_burst, now),
            connections: 0,
            last_seen: now,
        });
        entry.last_seen = now;
        entry
    }

    /// Whether `who` may make one more request now, uploading `upload_bytes`
    /// with it. `Err` says how long to wait.
    pub fn admit(&self, who: &Identity, upload_bytes: u64) -> Result<(), Duration> {
        self.admit_at(who, upload_bytes, Instant::now())
    }

    fn admit_at(&self, who: &Identity, upload_bytes: u64, now: Instant) -> Result<(), Duration> {
        if !self.quotas.any() {
            return Ok(());
        }
        let name = who.to_string();
        let e = self.effective(&name);
        if e.req_rate <= 0.0 && e.up_rate <= 0.0 {
            return Ok(());
        }
        let mut map = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let entry = Self::entry(&mut map, &name, &e, now);
        if e.req_rate > 0.0 {
            entry.requests.take(1.0, e.req_rate, e.req_burst, now)?;
        }
        if e.up_rate > 0.0 && upload_bytes > 0 {
            entry
                .uploads
                .take(upload_bytes as f64, e.up_rate, e.up_burst, now)?;
        }
        Ok(())
    }

    /// Count a new connection for `who`, or `None` if they have too many.
    /// The connection counts until the lease is dropped.
    pub fn open(self: &Arc<Self>, who: &Identity) -> Option<Lease> {
        let name = who.to_string();
        let e = self.effective(&name);
        let now = Instant::now();
        let mut map = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if e.conns == 0 && !self.quotas.any() {
            return Some(Lease(None));
        }
        let entry = Self::entry(&mut map, &name, &e, now);
        if e.conns > 0 && entry.connections >= e.conns {
            return None;
        }
        entry.connections += 1;
        Some(Lease(Some((Arc::clone(self), name))))
    }

    fn close(&self, name: &str) {
        let mut map = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = map.get_mut(name) {
            e.connections = e.connections.saturating_sub(1);
        }
    }
}

/// A connection counted against its identity's cap.
pub struct Lease(Option<(Arc<Limiter>, String)>);

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some((limiter, name)) = self.0.take() {
            limiter.close(&name);
        }
    }
}

/// A bucket holds at least one unit, and by default two seconds' worth.
fn burst(configured: f64, rate: f64, min: f64) -> f64 {
    if configured > 0.0 {
        configured
    } else {
        (rate * 2.0).max(min)
    }
}

#[cfg(test)]
mod tests {
    use crate::Kind;

    use super::*;

    fn who(name: &str) -> Identity {
        Identity {
            name: name.to_owned(),
            kind: Kind::Job,
        }
    }

    fn limiter(q: Quotas) -> Arc<Limiter> {
        Arc::new(Limiter::new(q))
    }

    #[test]
    fn no_quotas_means_no_limits() {
        let l = limiter(Quotas::default());
        let now = Instant::now();
        for _ in 0..10_000 {
            assert!(l.admit_at(&who("a"), 1 << 30, now).is_ok());
        }
        assert!(l.open(&who("a")).is_some());
    }

    #[test]
    fn a_burst_is_allowed_then_the_rate_holds() {
        let l = limiter(Quotas {
            requests_per_sec: 10.0,
            request_burst: 5,
            ..Quotas::default()
        });
        let t0 = Instant::now();
        for _ in 0..5 {
            assert!(l.admit_at(&who("a"), 0, t0).is_ok());
        }
        let wait = l.admit_at(&who("a"), 0, t0).unwrap_err();
        assert_eq!(wait, Duration::from_millis(100), "one token at 10 a second");
        // A tenth of a second later there is one token again, not five.
        let t1 = t0 + Duration::from_millis(100);
        assert!(l.admit_at(&who("a"), 0, t1).is_ok());
        assert!(l.admit_at(&who("a"), 0, t1).is_err());
        // A long quiet time refills to the burst and no further.
        let t2 = t1 + Duration::from_secs(3600);
        for _ in 0..5 {
            assert!(l.admit_at(&who("a"), 0, t2).is_ok());
        }
        assert!(l.admit_at(&who("a"), 0, t2).is_err());
    }

    #[test]
    fn one_caller_cannot_use_up_anothers_allowance() {
        let l = limiter(Quotas {
            requests_per_sec: 1.0,
            request_burst: 1,
            ..Quotas::default()
        });
        let t = Instant::now();
        assert!(l.admit_at(&who("noisy"), 0, t).is_ok());
        assert!(l.admit_at(&who("noisy"), 0, t).is_err());
        assert!(l.admit_at(&who("quiet"), 0, t).is_ok());
    }

    #[test]
    fn uploads_are_limited_by_bytes_and_oversize_ones_are_charged_the_bucket() {
        let l = limiter(Quotas {
            upload_bytes_per_sec: 1000,
            upload_burst_bytes: 2000,
            ..Quotas::default()
        });
        let t = Instant::now();
        assert!(l.admit_at(&who("a"), 1500, t).is_ok());
        assert!(l.admit_at(&who("a"), 1500, t).is_err());
        // Bigger than the bucket: still possible, once the bucket is full.
        let later = t + Duration::from_secs(10);
        assert!(l.admit_at(&who("a"), 50_000, later).is_ok());
        assert!(l.admit_at(&who("a"), 1, later).is_err());
        // Requests that upload nothing are not held by the byte limit.
        assert!(l.admit_at(&who("a"), 0, later).is_ok());
    }

    #[test]
    fn overrides_replace_defaults_and_unlimited_lifts_them() {
        let l = limiter(Quotas {
            requests_per_sec: 1.0,
            request_burst: 1,
            overrides: vec![
                Override {
                    who: "job:fast".into(),
                    requests_per_sec: Some(100.0),
                    request_burst: Some(50),
                    ..Override::default()
                },
                Override {
                    who: "job:free".into(),
                    unlimited: true,
                    ..Override::default()
                },
            ],
            ..Quotas::default()
        });
        let t = Instant::now();
        for _ in 0..50 {
            assert!(l.admit_at(&who("fast"), 0, t).is_ok());
        }
        assert!(l.admit_at(&who("fast"), 0, t).is_err());
        for _ in 0..1000 {
            assert!(l.admit_at(&who("free"), 0, t).is_ok());
        }
        assert!(l.admit_at(&who("other"), 0, t).is_ok());
        assert!(l.admit_at(&who("other"), 0, t).is_err());
    }

    #[test]
    fn connections_are_capped_and_a_closed_one_frees_its_place() {
        let l = limiter(Quotas {
            max_connections: 2,
            ..Quotas::default()
        });
        let a = l.open(&who("a")).unwrap();
        let _b = l.open(&who("a")).unwrap();
        assert!(l.open(&who("a")).is_none());
        assert!(l.open(&who("other")).is_some(), "the cap is per identity");
        drop(a);
        assert!(l.open(&who("a")).is_some());
    }

    #[test]
    fn bad_quota_settings_are_named() {
        let bad = Quotas {
            requests_per_sec: -1.0,
            ..Quotas::default()
        };
        assert!(bad.check().unwrap_err().contains("requests_per_sec"));
        let bad = Quotas {
            overrides: vec![Override {
                who: "nobody".into(),
                ..Override::default()
            }],
            ..Quotas::default()
        };
        assert!(bad.check().unwrap_err().contains("kind:name"));
        assert!(Quotas::default().check().is_ok());
    }

    #[test]
    fn idle_identities_are_forgotten_so_the_table_stays_bounded() {
        let l = limiter(Quotas {
            requests_per_sec: 1.0,
            ..Quotas::default()
        });
        let t = Instant::now();
        for i in 0..REMEMBER {
            let _ = l.admit_at(&who(&format!("w{i}")), 0, t);
        }
        let later = t + IDLE + Duration::from_secs(1);
        let _ = l.admit_at(&who("fresh"), 0, later);
        let size = l.state.lock().unwrap().len();
        assert!(size < REMEMBER, "{size}");
    }
}

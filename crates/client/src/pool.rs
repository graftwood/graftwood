//! Connections made on demand and shared, requests retried, and requests for
//! the same thing coalesced (tasks 5.3 and 6.3, ADR 0031 and 0043).
//!
//! These are the parts of fetching that do not depend on what is fetched, so
//! the client's fetcher and the cache tier's upstream both use them.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::ClientError;

type Result<T> = std::result::Result<T, ClientError>;

/// How hard to try before giving up on a transient failure.
#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    /// Tries per request, including the first.
    pub attempts: u32,
    pub first_pause: Duration,
    pub longest_pause: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 5,
            first_pause: Duration::from_millis(100),
            longest_pause: Duration::from_secs(5),
        }
    }
}

impl RetryPolicy {
    pub fn pause(&self, attempt: u32) -> Duration {
        self.first_pause
            .saturating_mul(1 << attempt.min(16))
            .min(self.longest_pause)
    }
}

struct State<S> {
    idle: Vec<S>,
    /// Connections idle or in use.
    open: usize,
    /// How many connections have been made in all.
    made: u64,
}

/// A bounded pool of connections made by a factory.
pub struct Pool<S, F> {
    factory: F,
    retry: RetryPolicy,
    max: usize,
    state: Mutex<State<S>>,
    changed: Condvar,
}

impl<S, F> Pool<S, F>
where
    S: Send,
    F: Fn() -> Result<S> + Send + Sync,
{
    pub fn new(factory: F, max: usize, retry: RetryPolicy) -> Self {
        Self {
            factory,
            retry,
            max: max.max(1),
            state: Mutex::new(State {
                idle: Vec::new(),
                open: 0,
                made: 0,
            }),
            changed: Condvar::new(),
        }
    }

    /// How many connections have been made so far.
    pub fn connections_made(&self) -> u64 {
        self.state.lock().unwrap().made
    }

    /// Borrow a connection, making one if there is room, else waiting for one
    /// to come back.
    fn checkout(&self) -> Result<S> {
        let mut state = self.state.lock().unwrap();
        loop {
            if let Some(source) = state.idle.pop() {
                return Ok(source);
            }
            if state.open < self.max {
                state.open += 1;
                state.made += 1;
                drop(state);
                return (self.factory)().inspect_err(|_| {
                    self.state.lock().unwrap().open -= 1;
                    self.changed.notify_one();
                });
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    fn give_back(&self, source: S) {
        self.state.lock().unwrap().idle.push(source);
        self.changed.notify_one();
    }

    /// A connection that failed is not reused.
    fn discard(&self, source: S) {
        drop(source);
        self.state.lock().unwrap().open -= 1;
        self.changed.notify_one();
    }

    /// Run `request` on a connection, retrying transient failures on new ones.
    pub fn with_retries<T>(&self, mut request: impl FnMut(&mut S) -> Result<T>) -> Result<T> {
        let mut attempt = 0;
        loop {
            let outcome = match self.checkout() {
                Ok(mut source) => match request(&mut source) {
                    Ok(value) => {
                        self.give_back(source);
                        return Ok(value);
                    }
                    Err(err) if err.is_transient() => {
                        self.discard(source);
                        err
                    }
                    Err(err) => {
                        // The connection is fine, the request is not.
                        self.give_back(source);
                        return Err(err);
                    }
                },
                Err(err) if err.is_transient() => err,
                Err(err) => return Err(err),
            };
            attempt += 1;
            if attempt >= self.retry.attempts {
                return Err(outcome);
            }
            std::thread::sleep(self.retry.pause(attempt - 1));
        }
    }
}

/// One request in flight that others may be waiting on.
struct Flight<T> {
    /// The answer, or the failure's text and whether trying again could help.
    result: Mutex<Option<std::result::Result<T, (String, bool)>>>,
    done: Condvar,
}

/// Runs a piece of work once however many threads ask for the same key at
/// once. The first to ask does the work, and the rest wait for its answer.
pub struct Coalescer<K, T> {
    flights: Mutex<HashMap<K, Arc<Flight<T>>>>,
}

impl<K, T> Default for Coalescer<K, T> {
    fn default() -> Self {
        Self {
            flights: Mutex::new(HashMap::new()),
        }
    }
}

impl<K: Clone + Eq + std::hash::Hash, T: Clone> Coalescer<K, T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `fetch` for `key`, or wait for the run already in progress. The
    /// flag says whether this call was the one that did the work.
    pub fn run_marked(&self, key: K, fetch: impl FnOnce() -> Result<T>) -> (Result<T>, bool) {
        let (flight, leader) = {
            let mut map = self.flights.lock().unwrap();
            match map.get(&key) {
                Some(existing) => (Arc::clone(existing), false),
                None => {
                    let flight = Arc::new(Flight {
                        result: Mutex::new(None),
                        done: Condvar::new(),
                    });
                    map.insert(key.clone(), Arc::clone(&flight));
                    (flight, true)
                }
            }
        };
        if leader {
            let outcome = fetch();
            *flight.result.lock().unwrap() = Some(match &outcome {
                Ok(value) => Ok(value.clone()),
                Err(err) => Err((err.to_string(), err.is_transient())),
            });
            self.flights.lock().unwrap().remove(&key);
            flight.done.notify_all();
            return (outcome, true);
        }
        let mut result = flight.result.lock().unwrap();
        while result.is_none() {
            result = flight.done.wait(result).unwrap();
        }
        let shared = match result.as_ref().unwrap() {
            Ok(value) => Ok(value.clone()),
            // A follower is told the leader's failure in the same terms: if
            // trying again could help the leader, it can help the follower.
            Err((message, true)) => Err(ClientError::Io(std::io::Error::other(format!(
                "a shared request failed: {message}"
            )))),
            Err((message, false)) => Err(ClientError::Protocol(format!(
                "a shared request failed: {message}"
            ))),
        };
        (shared, false)
    }

    pub fn run(&self, key: K, fetch: impl FnOnce() -> Result<T>) -> Result<T> {
        self.run_marked(key, fetch).0
    }

    /// Requests being made right now.
    pub fn in_flight(&self) -> usize {
        self.flights.lock().unwrap().len()
    }
}

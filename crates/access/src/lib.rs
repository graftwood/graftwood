//! Per-directory permissions (ADR 0048).
//!
//! A [`Policy`] is a list of rules read from a file. Each rule says that some
//! identities may or may not read, write or administer a directory of a
//! repository. [`Policy::allows`] answers for one path: the rule on the
//! deepest directory that covers it decides, a denial beats an allowance on the
//! same directory, and no rule means no.

mod policy;

pub use policy::{Perm, Policy, PolicyError, PolicyFile};

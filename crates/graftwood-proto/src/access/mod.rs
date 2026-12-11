//! Access control: who a token names and what it may do
//! (`docs/specs/graftwood-access-control.md`).

mod types;

pub use types::{PrincipalInfo, WhoAmI};

#[cfg(test)]
mod test;

//! Pure result derivation for the versioned [report contract](../../docs/contracts/report.md).
//!
//! Inputs are finalized evidence, not live processes. No function performs I/O,
//! catches panics, reads cancellation flags, or advances job phases. Callers
//! snapshot cancellation at check admission and record caught failures explicitly.
//! Wire tokens are independent of Rust names; canonical serialization is in
//! [`wire`]. Observed coverage and classes survive invariant failures unchanged.

pub mod derive;
mod display;
mod documents;
mod file_io;
mod groups;
pub mod interactive;
mod judging;
mod persistent;
mod playback;
mod roles;
mod session;
mod types;
pub mod wire;

pub use derive::*;
pub use display::*;
pub use documents::*;
pub use file_io::*;
pub use groups::*;
pub use judging::*;
pub use persistent::*;
pub use playback::*;
pub use roles::*;
pub use session::*;
pub use types::*;

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod display_tests;
#[cfg(test)]
mod group_tests;
#[cfg(test)]
mod tests;

pub mod debug;

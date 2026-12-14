//! Opt-in build reuse primitives shared by managed job execution.
//!
//! Callers finish a typed `Recipe` after capture and executable resolution,
//! acquire a key guard with the job cancellation token (without a workspace
//! lock), and lookup into a fresh
//! job destination. Ordinary phase-3 spec and reservation validation must
//! already have passed; slots never waive the rendered spec size limit.
//! Keep the guard/pin until ordinary generated-program and
//! reservation checks finish. Only the verified job copy may be executed.
mod codec;
mod key;
mod maintenance;
mod model;
pub use maintenance::*;
mod store;
pub use key::{ResolvedRecipeInputs, keyed_environment, sha256, tree_digest};
pub use model::*;
pub use store::*;

#[cfg(test)]
mod tests;

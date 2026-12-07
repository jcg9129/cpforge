//! HTTP building blocks. The dispatcher owns requests, deadlines and retries.
//!
//! No command uses this module until fetching is available.

pub mod body;
pub mod client;

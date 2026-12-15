//! The snapshot workflow: tie the filesystem scan to durable storage.

mod incremental;
pub mod service;

pub use service::{SnapshotOutcome, SnapshotService, StatusReport};

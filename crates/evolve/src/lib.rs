//! Personal OS Evolution Engine: the transactional core that applies changes to
//! a running system, with automatic snapshots and rollback.
//!
//! Two properties matter for safety and are enforced by tests:
//!
//! 1. Every mutation happens inside a `Store::apply` call, which first records
//!    the previous contents of every touched path.
//! 2. If the post-change health check fails, the rollback is performed
//!    automatically before the error is reported, so a half-applied change can
//!    never be left behind.

pub mod planner;
pub mod transaction;

pub use planner::{plan_from_json, Plan, RulePlanner, ValidationReport};
pub use transaction::{
    ApplyOutcome, Change, HealthStatus, SnapshotInfo, Store, SnapshotId,
};

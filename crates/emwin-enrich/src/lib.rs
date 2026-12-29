//! Classify archived weather narratives independently of live ingestion.

pub mod client;
pub mod lsr;
/// Verify retained prose before classification.
mod warning;
/// Drive one independent stream of archive claims.
mod worker;
pub use worker::{Family, run_worker};

pub use client::{EnrichmentError, JevClient};

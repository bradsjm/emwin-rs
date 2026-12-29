//! Classify archived weather narratives independently of live ingestion.

pub mod client;
pub mod lsr;

pub use client::{EnrichmentError, JevClient};

//! Command implementations for the EMWIN CLI.
//!
//! This module contains shared CLI presentation helpers.
//!
//! ## Output Contract
//!
//! Live command diagnostics are written to `stderr` via `tracing`.

/// Review and release Jev classifications independently of the worker.
#[cfg(feature = "enrich-worker")]
pub mod enrich;
/// Read canonical archive data.
#[cfg(feature = "query")]
pub mod query;
/// Build archive response payloads.
#[cfg(feature = "query")]
pub mod query_output;

/// Emit one machine-readable command result per line.
pub(crate) fn write_json<T: serde::Serialize>(
    writer: &mut dyn std::io::Write,
    value: &T,
) -> crate::error::CliResult<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    Ok(())
}

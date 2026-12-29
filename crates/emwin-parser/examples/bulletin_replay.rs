//! Decode the length-delimited replay stream from scripts/bulletin_corpus.py.

use std::io::{self, BufRead, Read, Write};

use chrono::{DateTime, Utc};
use emwin_parser::{detail_product_v2, enrich_product_at, summarize_product_v2};

/// Preserve embedded controls, non-UTF8 bytes and the caller's original UTC anchor.
fn main() -> io::Result<()> {
    // Each JSON header precedes exactly one unmodified payload.
    let mut input = io::stdin().lock();
    // One line per result lets the caller detect missing or extra responses.
    let mut output = io::BufWriter::new(io::stdout().lock());
    // Reuse buffers across all cases in the pack.
    let mut header = String::new();
    // Keep bytes separate from the UTF-8 control stream.
    let mut bytes = Vec::new();
    while input.read_line(&mut header)? != 0 {
        // The framing belongs to the test utility, not the bulletin parser.
        let (filename, timestamp, size): (String, DateTime<Utc>, usize) =
            serde_json::from_str(&header)?;
        header.clear();
        bytes.resize(size, 0);
        input.read_exact(&mut bytes)?;
        // Use the same entry point as live ingestion and persistence.
        let product = enrich_product_at(&filename, &bytes, timestamp);
        // Compare user-facing facts and issue codes without freezing diagnostic prose.
        let mut detail = detail_product_v2(&product);
        detail.issues.clear();
        serde_json::to_writer(
            &mut output,
            &serde_json::json!({
                "detail": detail,
                "summary": summarize_product_v2(&product),
                "quality": product.extraction_quality_with_source(&bytes),
                "issues": product.issues.iter().map(|issue| (issue.kind, issue.code)).collect::<Vec<_>>(),
            }),
        )?;
        writeln!(output)?;
    }
    output.flush()
}

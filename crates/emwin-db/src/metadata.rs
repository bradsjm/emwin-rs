#![allow(missing_docs)]

use chrono::{DateTime, Utc};
use emwin_parser::{ProductParseIssue, enrich_product, enrich_product_at};
pub use emwin_service::CompletedFileMetadata;
use emwin_service::SourceKind;
use sha2::{Digest, Sha256};

/// Builds the shared metadata DTO from raw product bytes at the persistence boundary.
pub fn build_completed_file_metadata(
    filename: &str,
    timestamp_utc: u64,
    origin: SourceKind,
    data: &[u8],
) -> CompletedFileMetadata {
    // Convert the source timestamp explicitly so unresolved instants stay visible in issues.
    let reference_time = i64::try_from(timestamp_utc)
        .ok()
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0));
    let product = match reference_time {
        Some(reference_time) => enrich_product_at(filename, data, reference_time),
        None => {
            let mut product = enrich_product(filename, data);
            product.issues.insert(
                0,
                ProductParseIssue {
                    kind: "source_timestamp",
                    code: "invalid_source_timestamp",
                    message: "could not resolve the product source timestamp".to_string(),
                    line: Some(timestamp_utc.to_string()),
                },
            );
            product
        }
    };

    CompletedFileMetadata {
        filename: filename.to_string(),
        size: data.len(),
        content_sha256: format!("{:x}", Sha256::digest(data)),
        timestamp_utc,
        origin,
        product,
    }
}

#[cfg(test)]
mod tests {
    use super::build_completed_file_metadata;
    use emwin_service::SourceKind;

    #[test]
    fn serialization_preserves_existing_sidecar_shape() {
        let metadata = build_completed_file_metadata(
            "AFDBOX.TXT",
            1,
            SourceKind::Qbt,
            b"000 \nFXUS61 KBOX 022101\nAFDBOX\nBody\n",
        );

        let value = serde_json::to_value(&metadata).expect("metadata should serialize");
        assert_eq!(value["filename"], "AFDBOX.TXT");
        assert_eq!(value["size"], metadata.size);
        assert_eq!(value["timestamp_utc"], 1);
        assert_eq!(value["product"]["schema_version"], 2);
        assert!(value.get("origin").is_none());
        assert!(value.get("product_summary").is_none());
    }

    #[test]
    fn metadata_uses_source_timestamp_for_header_resolution() {
        let cwa = b"000 \nFAUS22 KZLC 100229\nCWAZLC\nZLC2 CWA 100230\nZLC CWA 202 VALID UNTIL 100630\nFROM 75W BIL-15NNE SHR-55SW DDY-45S OCS-35SSE SLC-75W BIL\nAREA MOD/ISO SEV MTN WAVE FL350-ABV FL450. ALTITUDE CHANGE OF +/-25KTS. RPRTD BY ACFT. VISIBLE ON SATELLITE. CWSU 100230Z. CO ID MT UT WY\n=\n";
        let timestamp_utc = chrono::DateTime::parse_from_rfc3339("2026-03-10T05:00:00Z")
            .expect("valid source timestamp")
            .timestamp() as u64;
        let metadata =
            build_completed_file_metadata("CWAZLC.TXT", timestamp_utc, SourceKind::Qbt, cwa);
        let bulletin = metadata
            .product
            .parsed
            .as_ref()
            .and_then(emwin_parser::ProductArtifact::as_cwa)
            .expect("CWA artifact");

        assert_eq!(bulletin.issue_time, "2026-03-10T02:30:00+00:00");
        assert_eq!(bulletin.expire_time, "2026-03-10T06:30:00+00:00");
    }

    #[test]
    fn metadata_marks_invalid_source_timestamp_without_clock_fallback() {
        let metadata = build_completed_file_metadata(
            "AFDBOX.TXT",
            u64::MAX,
            SourceKind::Qbt,
            b"000 \nFXUS61 KBOX 022101\nAFDBOX\nBody\n",
        );

        assert_eq!(metadata.product.family, Some("nws_text_product"));
        assert!(
            metadata
                .product
                .issues
                .iter()
                .any(|issue| issue.code == "invalid_source_timestamp")
        );
    }
}

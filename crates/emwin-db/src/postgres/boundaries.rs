//! On-demand display boundaries, independent of the product's own geometry.

use super::{PersistError, PersistResult, Postgres, prepare::PreparedProduct};
use sqlx::Transaction;
use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::sync::OnceLock;
use zip::ZipArchive;

/// Read one verified source area, leaving missing identifiers unmapped.
fn geometry(code: &str, fire: bool) -> PersistResult<Option<Vec<u8>>> {
    // Cache only the ZIP directory and borrow each compressed entry from the executable.
    static DATA: OnceLock<Result<ZipArchive<Cursor<&[u8]>>, String>> = OnceLock::new();
    // A corrupt embedded catalog must not silently remove map coverage.
    let mut archive = DATA
        .get_or_init(|| {
            ZipArchive::new(Cursor::new(
                include_bytes!("../../data/nws-20260416.zip").as_slice(),
            ))
            .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| PersistError::InvalidConfig(e.clone()))?
        .clone();
    // Internally the parser marks marine and fire zones M and F. NWS uses Z.
    let mut key = code.to_owned();
    if matches!(key.as_bytes().get(2), Some(b'M' | b'F')) {
        key.replace_range(2..3, "Z");
    }
    if fire {
        key.insert_str(0, "fire/");
    }
    // Retired codes can remain in older text products.
    let mut entry = match archive.by_name(&key) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(PersistError::InvalidConfig(err.to_string())),
    };
    // PostGIS consumes the complete WKB including islands and interior rings.
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Populate missing references in the same transaction as the incident products.
pub(super) async fn ensure(
    tx: &mut Transaction<'_, Postgres>,
    product: &PreparedProduct,
) -> PersistResult<()> {
    // The same zone may belong to several hazards on one bulletin.
    let mut codes = BTreeSet::new();
    for area in &product.ugc_areas {
        for event in product
            .vtec
            .iter()
            .filter(|v| v.status == "O" && v.segment_index == area.segment_index)
        {
            codes.insert((
                area.ugc_code.as_str(),
                area.area_kind == "fire_zone"
                    || (area.area_kind == "zone" && event.phenomena == "FW"),
            ));
        }
    }
    if codes.is_empty() {
        return Ok(());
    }
    // Sort writes consistently when concurrent products have overlapping areas.
    let (keys, fire): (Vec<_>, Vec<_>) = codes.into_iter().unzip();
    // A cache hit avoids transferring or decompressing large outlines again.
    let missing = sqlx::query_as::<_,(String,bool)>(
        "SELECT ugc_code,fire FROM unnest($1::text[],$2::boolean[]) AS a(ugc_code,fire)
         WHERE NOT EXISTS (SELECT FROM nws_boundaries b WHERE (b.ugc_code,b.fire)=(a.ugc_code,a.fire))
         ORDER BY ugc_code,fire"
    ).bind(keys).bind(fire).fetch_all(&mut **tx).await?;
    // Only send regions with known shapes.
    let mut shapes = Vec::new();
    for (code, fire) in missing {
        if let Some(bytes) = geometry(&code, fire)? {
            shapes.push((code, fire, bytes));
        }
    }
    if !shapes.is_empty() {
        // Preserve the edition so clients can distinguish display boundaries from original warnings.
        let mut sql =
            super::QueryBuilder::new("INSERT INTO nws_boundaries(ugc_code,fire,edition,geom) ");
        sql.push_values(shapes, |mut row, (key, fire, bytes)| {
            row.push_bind(key)
                .push_bind(fire)
                .push("DATE '2026-04-16'")
                .push("ST_Multi(ST_GeomFromWKB(")
                .push_bind_unseparated(bytes)
                .push_unseparated(",4326))");
        });
        sql.push(" ON CONFLICT DO NOTHING")
            .build()
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::geometry;

    #[test]
    fn distinct_display_layers_have_real_boundaries() {
        for (code, fire) in [
            ("PAC013", false),
            ("IAZ001", false),
            ("AMM650", false),
            ("PZM900", false),
            ("WAZ658", true),
        ] {
            assert!(geometry(code, fire).unwrap().is_some(), "{code}");
        }
        assert!(geometry("XXC000", false).unwrap().is_none());
    }
}

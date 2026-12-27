#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyshp==3.2.0", "shapely==2.2.0"]
# ///
"""Build the display boundaries from the NWS GIS release effective April 16, 2026."""

import hashlib
import io
import json
import re
import urllib.request
import zipfile
from pathlib import Path

import shapefile
import shapely
from shapely.geometry import shape

# Keep the published checksums next to the release names.
SOURCES = {
    "County/c_16ap26": "503f9d697a97bdbfd8a7cfe6b3b666801f43392fa220294987a68cac0bd3f03b",
    "WSOM/z_16ap26": "010dc5eab64b6e326c969e252bd016f56a037b0444df8303658707bca4cc7fd8",
    "WSOM/mz16ap26": "97f6317f4ebef4994940b3851e9f889a71b06914eb41d77dd6edbebd46b5184d",
    "WSOM/oz16ap26": "07d1514e9bf4b434b2d1f14f803751cd2a3a1dc8119507ec88edcb5c99b4932f",
    "WSOM/fz16ap26": "daeb5cf94f8cd9ee850d6d142f1d98c77e6a7234f021a6b4c7aeba5763fd7486",
}
# The archive stores each code separately so ingestion need not read the entire dataset.
OUTPUT = Path(__file__).resolve().parents[1] / "crates/emwin-db/data/nws-20260416.zip"


def records(source, digest):
    """Read verified geographic coordinates without extracting arbitrary archive paths."""
    # Keep the input bytes in memory until the checksum matches.
    url = f"https://www.weather.gov/source/gis/Shapefiles/{source}.zip"
    with urllib.request.urlopen(url, timeout=60) as response:
        # Raw bytes bind both the geometry and associated dBASE attributes.
        raw = response.read()
    if hashlib.sha256(raw).hexdigest() != digest:
        raise ValueError(f"checksum mismatch: {url}")
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        # NWS geographic layers use longitude and latitude, not projected meters.
        stem = Path(source).name
        if not archive.read(stem + ".prj").startswith(b"GEOGCS"):
            raise ValueError(f"unexpected coordinate system: {stem}")
        with shapefile.Reader(
            shp=io.BytesIO(archive.read(stem + ".shp")),
            dbf=io.BytesIO(archive.read(stem + ".dbf")),
            shx=io.BytesIO(archive.read(stem + ".shx")),
            encoding="latin1",
        ) as reader:
            for item in reader.iterShapeRecords():
                # Public and fire zones can share a UGC identifier but not a boundary.
                row = item.record
                if source.startswith("County/"):
                    # The final three digits are the county part of the state FIPS code.
                    code = row.STATE + "C" + row.FIPS[-3:]
                elif stem.startswith(("mz", "oz")):
                    code = row.ID
                else:
                    code = row.STATE + "Z" + row.ZONE
                if not re.fullmatch("[A-Z]{2}[CZ][0-9]{3}", code):
                    raise ValueError((source, code))
                # Fire zones use the same code format in their own namespace.
                key = ("fire/" if stem.startswith("fz") else "") + code
                yield key, shape(item.shape), row


def write_zones(zones):
    """Keep legacy public and marine codes, and publish fire lookups separately."""
    # A missing public zone must never get a fire-zone name from a shared identifier.
    base = OUTPUT.parents[2] / "emwin-parser/data"
    public = base / "ugc_zones.json"
    # Preserve the original metadata for existing codes and retired districts.
    catalog = json.loads(public.read_text())
    for code, entry in zones["public"].items():
        catalog.setdefault(code, entry)
    public.write_text(json.dumps(dict(sorted(catalog.items())), indent=2, ensure_ascii=False) + "\n")
    # Fire identifiers use the same Z prefix in transmitted forecasts.
    fire = base / "ugc_fire_zones.json"
    fire.write_text(json.dumps(dict(sorted(zones["fire"].items())), indent=2, ensure_ascii=False) + "\n")


def main():
    """Merge split districts and preserve islands and holes at display precision."""
    # Some counties have more than one forecast office or source record.
    regions = {}
    # NWS publishes one point per part. Keep the first published point for a split district.
    zones = {"public": {}, "fire": {}}
    for source, digest in SOURCES.items():
        for key, geometry, row in records(source, digest):
            if source.startswith(("WSOM/z_", "WSOM/fz")):
                # The two editions have separate names and representative locations.
                catalog = zones["fire" if key.startswith("fire/") else "public"]
                catalog.setdefault(key.removeprefix("fire/"), {
                    "name": row.NAME, "latitude": row.LAT, "longitude": row.LON,
                })
            regions.setdefault(key, []).append(shapely.make_valid(geometry))
    write_zones(zones)
    OUTPUT.parent.mkdir(exist_ok=True)
    with zipfile.ZipFile(OUTPUT, "w") as output:
        for key, parts in sorted(regions.items()):
            # Discard non-area artifacts of the validity repair.
            polygons = [part for part in shapely.get_parts(parts) if part.area > 0]
            # Limit display displacement to 0.001 degree before rounding.
            merged = shapely.union_all(polygons)
            # Keep each shape valid when quantizing coordinates for storage.
            boundary = shapely.set_precision(merged.simplify(0.001), 0.00001)
            if boundary.is_empty or not boundary.is_valid or boundary.geom_type not in ("Polygon", "MultiPolygon"):
                raise ValueError(f"invalid boundary for {key}")
            # Fix timestamps and byte order for reproducibility.
            output.writestr(zipfile.ZipInfo(key), shapely.to_wkb(boundary, byte_order=1),
                            compress_type=zipfile.ZIP_DEFLATED)
    print(f"{len(regions)} NWS boundaries in {OUTPUT}")


if __name__ == "__main__":
    main()

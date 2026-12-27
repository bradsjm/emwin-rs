#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyarrow==27.0.0"]
# ///
"""Extract the IEM station and forecast-domain data used by WPC text outlooks."""

import io
import json
import struct
from pathlib import Path
from urllib.request import urlopen

import pyarrow.parquet as parquet

# Fix all inputs to the same public reference revision.
SOURCE = "https://raw.githubusercontent.com/akrherz/pyIEM/07628b15c296ffc3559ad7d97e3c150ab1fc1b2f/"
# Keep the license with the derived data.
BASE = Path(__file__).resolve().parents[1] / "crates/emwin-parser/data"


def read(path):
    """Read one file from the pinned revision."""
    with urlopen(SOURCE + path, timeout=30) as response:
        return response.read()


def main():
    """Store points as latitude and longitude in decimal degrees."""
    # The public station table uses point WKB and station IDs without the domestic K.
    data = read("src/pyiem/data/geodf/sfstns.parquet")
    # Keep named stations only, without descriptive metadata.
    stations = {}
    for row in parquet.read_table(io.BytesIO(data)).to_pylist():
        # Reject a changed WKB type or byte order.
        order, kind, lon, lat = struct.unpack("<BIdd", row["geometry"])
        if order != 1 or kind != 1 or not (-90 <= lat <= 90 and -180 <= lon <= 180):
            raise ValueError(row["sid"])
        stations[row["sid"]] = (lat, lon)
    # Source rings run clockwise in longitude,latitude order.
    outline = read("src/pyiem/data/conus_marine_bnds.txt").decode().splitlines()
    # Use the same order as the station coordinates.
    points = [list(reversed(list(map(float, pair.split(","))))) for pair in outline]
    (BASE / "IEM-LICENSE").write_bytes(read("LICENSE"))
    (BASE / "outlook_stations.json").write_text(json.dumps(stations, sort_keys=True, separators=(",\n", ":")) + "\n")
    (BASE / "outlook_domain.json").write_text(json.dumps(points) + "\n")
    print(f"{len(stations)} stations and {len(points)} domain vertices")


if __name__ == "__main__":
    main()

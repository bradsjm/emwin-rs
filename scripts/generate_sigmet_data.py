"""Regenerate the domestic convective SIGMET fix table from the FAA NAVAID system."""
import hashlib
import json
from pathlib import Path
from urllib.request import urlopen

# Pin the ordered FAA ArcGIS pages. Review edition changes before replacing the digests.
SOURCE = "https://services6.arcgis.com/ssFJjBXIUyZDrSYZ/ArcGIS/rest/services/NAVAIDSystem/FeatureServer/0/query?where=1%3D1&outFields=IDENT,TYPE_CODE,COUNTRY,STATE&outSR=4326&orderByFields=OBJECTID&f=json&resultOffset="
DIGESTS = (
    "3a67c93f99e41bcabf7385650ce75fc6671bac4a0255a3c655f5140851c7b7f1",
    "d63034be61a4b2636cac1bf9bd538ff3ace1c8fe1502c6f3add1ee978efc63d0",
)


# GEMPAK preserves the AWC reference points used after a radio aid retires.
VORS = "https://raw.githubusercontent.com/Unidata/gempak/3407da92f35accf276393cf4f15a90dfe6979fca/gempak/tables/stns/vors.tbl"
VORS_SHA256 = "1030bd27c3b8842e56b0f3d28381f5ef369386f3952511ad5e643f493c3e628f"


def main():
    """Keep distinct domestic VOR, DME and TACAN identifiers for the contiguous US."""
    # Use the radio aid, never the airport carrying a similar identifier.
    fixes = {}
    for index, digest in enumerate(DIGESTS):
        with urlopen(SOURCE + str(index * 1000), timeout=60) as response:
            page = response.read()
        if hashlib.sha256(page).hexdigest() != digest:
            raise ValueError("The FAA navigation data changed. Check the new edition.")
        for feature in json.loads(page)["features"]:
            row = feature["attributes"]
            if row["COUNTRY"] != "UNITED STATES" or row["TYPE_CODE"] not in (5, 6, 7, 8, 9):
                continue
            point = feature["geometry"]
            if not (-126 <= point["x"] <= -65 and 24 <= point["y"] <= 50):
                continue
            code = row["IDENT"]
            if code in fixes:
                raise ValueError(f"Ambiguous FAA identifier: {code}")
            fixes[code] = [round(point["y"], 6), round(point["x"], 6)]
    with urlopen(VORS, timeout=60) as response:
        table = response.read()
    if hashlib.sha256(table).hexdigest() != VORS_SHA256:
        raise ValueError("Check the pinned GEMPAK VOR edition.")
    # Reject ambiguous entries and give the current FAA table precedence.
    historical = {}
    for line in table.decode("ascii").splitlines():
        if not line.strip() or line.startswith("!"):
            continue
        code, *_, country, lat, lon, elevation, priority = line.split()
        point = [int(lat) / 100, int(lon) / 100]
        if (country == "US" or (country, code) == ("CN", "YSJ")) and 24 <= point[0] <= 50 and -126 <= point[1] <= -65:
            if code in historical:
                raise ValueError(f"Ambiguous historical identifier: {code}")
            historical[code] = point
    # The November 2012 AWC entry records Vero Beach's change from VRB to TRV.
    historical["VRB"] = historical["TRV"]
    fixes = historical | fixes
    output = Path(__file__).resolve().parents[1] / "crates/emwin-parser/data/sigmet_fixes.json"
    output.write_text(json.dumps(fixes, sort_keys=True, separators=(",", ":")).replace("],", "],\n") + "\n")
    print(f"{len(fixes)} navigation fixes")


if __name__ == "__main__":
    main()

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
    output = Path(__file__).resolve().parents[1] / "crates/emwin-parser/data/sigmet_fixes.json"
    output.write_text(json.dumps(fixes, sort_keys=True, separators=(",", ":")).replace("],", "],\n") + "\n")
    print(f"{len(fixes)} FAA fixes")


if __name__ == "__main__":
    main()

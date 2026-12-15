"""The Seoul GIS preview gives every building the same height tiers as the OSM dataset."""

import json
from pathlib import Path
import runpy
import sqlite3
import sys
import tempfile
import unittest
from zipfile import ZipFile

import shapefile
from pyproj import CRS

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))
gis = runpy.run_path(str(SCRIPTS / "preview-vworld-gis.py"))
STEM = "AL_D010_11_20261209"


def square(index):
    west, south = 126.97 + index * 0.001, 37.56
    return [[(west, south), (west, south + 0.0005), (west + 0.0005, south + 0.0005), (west + 0.0005, south),
             (west, south)]]


def write_archive(path, rows):
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp) / STEM
        with shapefile.Writer(str(base), shapeType=shapefile.POLYGON, encoding="cp949") as writer:
            writer.field("A16", "N", 12, 2)
            writer.field("A24", "C", 40)
            writer.field("A26", "N", 9)
            for index, (height, name, levels) in enumerate(rows):
                writer.poly(square(index))
                writer.record(height, name, levels)
        Path(str(base) + ".prj").write_text(CRS.from_epsg(4326).to_wkt())
        with ZipFile(path, "w") as zipped:
            for suffix in (".shp", ".shx", ".dbf", ".prj"):
                zipped.write(str(base) + suffix, STEM + suffix)


class HeightTierTest(unittest.TestCase):
    def test_registered_height_then_floors_then_unknown_marker(self):
        rows = [(21.1, "등록", 7), (0, "층수", 4), (None, "", 12), (0, "없음", 0), (None, "", None)]
        with tempfile.TemporaryDirectory() as tmp:
            archive, index = Path(tmp) / (STEM + ".zip"), Path(tmp) / "buildings.sqlite"
            write_archive(archive, rows)
            counts = gis["index_archive"](archive, index, STEM, "0" * 64)
            with sqlite3.connect(index) as db:
                stored = [json.loads(row[0]) for row in db.execute(
                    "SELECT properties FROM buildings ORDER BY CAST(substr(gid,5) AS INTEGER)")]
                geometry_types = {row[0] for row in db.execute("SELECT typeof(geometry) FROM buildings")}

        self.assertEqual(geometry_types, {"blob"})
        self.assertEqual([(p["source"], p["height"], p["renderHeight"]) for p in stored], [
            ("vworld-building-register", 21.1, 21.1),
            ("building:levels", 12, 12),
            ("building:levels", 36, 36),
            ("unknown", None, gis["MARKER_HEIGHT"]),
            ("unknown", None, gis["MARKER_HEIGHT"]),
        ])
        self.assertEqual(counts["vworld-building-register"], 1)
        self.assertEqual(counts["building:levels"], 2)
        self.assertEqual(counts["unknown"], 2)
        self.assertNotIn("footprintOnly", counts)


if __name__ == "__main__":
    unittest.main()

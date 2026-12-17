"""The Seoul GIS preview gives every building the same height tiers as the OSM dataset."""

import json
import re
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


ROOT = SCRIPTS.parent
PACKAGED = ('\ndeployment.defaultDataset = "korea-261212-pages-outline-v6";\ndeployment.subway = false;\n'
            'deployment.metro = {"path": "../data/metro/x/network.geojson"};\n'
            'deployment.searchBase = "../data/search/korea-261009-poi-search-v1/";\ndeployment.routingUrl = null;\n')


def packaged_site(root, deployment=None):
    """A packaged national site: an older app, OSM metro/search data and the
    deployment settings packaging appends."""
    (root / "beta_3").mkdir(parents=True)
    for folder in ("data/korea/korea-261212-pages-outline-v6", "data/metro/x", "data/search/s"):
        (root / folder).mkdir(parents=True)
        (root / folder / "kept.json").write_text("{}")
    current = (ROOT / "dist/beta_3/deployment.js").read_text()
    (root / "beta_3/deployment.js").write_text((deployment or current) + PACKAGED)
    (root / "beta_3/main.js").write_text("// an older app\n")
    (root / "beta_3/obsolete.js").write_text("// removed from dist\n")


class SiteTest(unittest.TestCase):
    def test_the_app_is_the_current_dist_app_with_the_packaged_metro_and_search(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, preview = Path(tmp) / "base", Path(tmp) / "preview"
            packaged_site(base)
            options = gis["stage_app"](base, preview, "seoul-261209-vworld-gis")
            self.assertEqual(options, {"search": True, "metro": True})
            for name in gis["tracked_dist"]():
                relative = name.relative_to("dist")
                if str(relative) in ("beta_3/deployment.js", "beta_3/index.html"):
                    continue
                self.assertEqual((preview / relative).read_bytes(), (ROOT / name).read_bytes(), relative)
            config = (preview / "beta_3/deployment.js").read_text()
            self.assertIn('deployment.defaultDataset = "seoul-261209-vworld-gis";', config)
            self.assertIn('deployment.searchBase = "../data/search/korea-261009-poi-search-v1/";', config)
            self.assertIn('deployment.metro = {"path": "../data/metro/x/network.geojson"};', config)
            self.assertTrue((preview / "data/metro/x/kept.json").is_file())
            self.assertTrue((preview / "data/search/s/kept.json").is_file())
            self.assertFalse((preview / "data/korea").exists(), "the national buildings are not published")
            self.assertFalse((preview / "beta_3/obsolete.js").exists(), "no app file outside dist remains")
            page = (preview / "beta_3/index.html").read_text()
            self.assertIn("<h1>서울 GIS 건물 비교판</h1>", page)
            self.assertNotIn("배경지도와 건물에 OpenStreetMap", page)
            self.assertNotIn("ODbL 1.0으로 제공합니다", page)
            self.assertIn(gis["height_policy_ko"](), page)
            self.assertIn("공공누리 제1유형·브이월드 CC BY", page)
            self.assertIn("장소 검색은 OpenStreetMap 가공 자료(ODbL 1.0)", page)
            self.assertIn(f'href="{gis["SOURCE"]}"', page)
            self.assertIn(f'href="{gis["PORTAL"]}"', page)
            for module in ("main.js", "stream.js", "resources.js"):
                token = re.search(rf"\./{module}\?v=([\w-]+)", page)
                self.assertIsNotNone(token, module)

    def test_a_site_packaged_from_another_deployment_config_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "base"
            packaged_site(base, deployment="export const deployment = {};\n")
            with self.assertRaisesRegex(ValueError, "package it again"):
                gis["stage_app"](base, Path(tmp) / "preview", "seoul-261209-vworld-gis")

    def test_published_data_names_the_gis_source_and_one_height_rule(self):
        with tempfile.TemporaryDirectory() as tmp:
            dataset = Path(tmp)
            (dataset / "manifest.json").write_text(json.dumps({"datasetId": "seoul-261209-vworld-gis",
                                                               "heightPolicy": "old", "attribution": "Copernicus"}))
            (dataset / "sources.json").write_text(json.dumps({"files": [], "buildings": {}}))
            text = gis["finish_dataset"](dataset, "2026-12-09", {"search": True, "metro": False})
            manifest = json.loads((dataset / "manifest.json").read_text())
            sources = json.loads((dataset / "sources.json").read_text())
        self.assertEqual(manifest["licenseUrl"], "DATA-LICENSE.txt")
        self.assertEqual(manifest["attribution"], "Copernicus", "the terrain notice is kept")
        self.assertEqual(manifest["heightPolicy"], sources["buildings"]["heightPolicy"])
        apartment, building = gis["estimated_heights"]()
        self.assertIn(f"{apartment} m for apartment names and {building} m otherwise", manifest["heightPolicy"])
        self.assertEqual(sources["buildings"]["license"], gis["LICENSE"])
        self.assertEqual(sources["buildings"]["downloadLicense"], gis["VWORLD_LICENSE"])
        building_notice = text.split("\n\n")[1]
        self.assertIn(gis["height_policy_ko"](), building_notice)
        self.assertIn("ODbL이 적용되지 않습니다", building_notice)
        self.assertNotIn("© OpenStreetMap contributors", building_notice)
        self.assertNotIn("Open Database License", text, "no OSM building database is published")
        for section in ("장소 검색", "배경 지도 타일", "지형"):
            self.assertIn("\n\n" + section + "\n", text)
        self.assertNotIn("전국 도시철도 평면 자료", text)
        self.assertIn("Copernicus WorldDEM-30", text)
        # The detail panel's wording for a building without height.
        self.assertIn("const missing = '데이터 없음';", (ROOT / "dist/beta_3/feature-details.js").read_text())

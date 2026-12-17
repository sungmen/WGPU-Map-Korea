"""OSM outlines fill only real GIS gaps inside the boundary, above ground and one-to-one."""

from pathlib import Path
import runpy
import sys
import unittest

import shapely
from shapely.geometry import box

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))
tool = runpy.run_path(str(SCRIPTS / "supplement-gis-with-osm.py"))
select, tag_reason = tool["select"], tool["tag_reason"]

# Near Seoul, 1e-6 normalized units are about 31.7 m.
U = 1e-6
X0, Y0 = 0.8528, 0.3872
REGION = box(X0, Y0, X0 + 100 * U, Y0 + 100 * U)


def square(x, y, side=0.5):
    return box(X0 + x * U, Y0 + y * U, X0 + (x + side) * U, Y0 + (y + side) * U)


def candidate(gid, geometry, tags=None, properties=None, area=None):
    meters = tool["meters_per_unit"](geometry.centroid.y)
    return {"gid": gid, "geometry": geometry, "area": area if area is not None else geometry.area * meters**2,
            "tags": {"building": "yes", **(tags or {})}, "properties": properties or {"source": "unknown"}}


class SelectTest(unittest.TestCase):
    def run_select(self, candidates, gis=()):
        return select(candidates, list(gis) or [square(90, 90, 0.1)], REGION)

    def test_a_gap_is_added_and_an_identical_outline_is_left_to_gis(self):
        added, reasons, shares = self.run_select(
            [candidate("way/1", square(10, 10)), candidate("way/2", square(20, 20))], [square(20, 20)])
        self.assertEqual(added, ["way/1"])
        self.assertEqual(reasons, {"way/2": "same-as-gis"})
        self.assertEqual(shares["way/1"], 0)

    def test_a_shifted_or_partial_copy_is_never_added(self):
        gis = [square(10, 10), square(30, 30, 2)]
        # Shifted by a fifth of its width: most of it is the GIS building.
        shifted = candidate("way/3", square(10.1, 10))
        # A small OSM outline inside a big GIS one is the same building too.
        inside = candidate("way/4", square(30.5, 30.5, 0.2))
        # A sliver of overlap (3% of the outline): ambiguous, left out.
        edge = candidate("way/5", square(31.985, 31))
        clear = candidate("way/6", square(30, 32.2))
        added, reasons, _ = self.run_select([shifted, inside, edge, clear], gis)
        self.assertEqual(reasons["way/3"], "same-as-gis")
        self.assertEqual(reasons["way/4"], "same-as-gis")
        self.assertEqual(reasons["way/5"], "partial-gis-overlap")
        self.assertEqual(added, ["way/6"])

    def test_touching_neighbours_are_added(self):
        # Shares a wall with a GIS building but covers none of it.
        added, _, shares = self.run_select([candidate("way/7", square(10.5, 10))], [square(10, 10)])
        self.assertEqual(added, ["way/7"])
        self.assertLess(shares["way/7"], 1e-9)

    def test_the_boundary_not_its_bounding_box_decides(self):
        # An L-shaped city: its bounding box covers the empty corner.
        city = shapely.union(box(X0, Y0, X0 + 100 * U, Y0 + 50 * U), box(X0, Y0, X0 + 50 * U, Y0 + 100 * U))
        corner = candidate("way/8", square(80, 80))
        across = candidate("way/9", square(49.6, 70))
        inside = candidate("way/10", square(20, 70))
        added, reasons, _ = select([corner, across, inside], [square(90, 10, 0.1)], city)
        self.assertEqual(reasons, {"way/8": "outside-boundary", "way/9": "crosses-boundary"})
        self.assertEqual(added, ["way/10"])

    def test_two_osm_outlines_over_the_same_ground_are_both_left_out(self):
        added, reasons, _ = self.run_select([candidate("way/11", square(40, 40)),
                                             candidate("relation/12", square(40.1, 40.1)),
                                             candidate("way/13", square(60, 60))])
        self.assertEqual(added, ["way/13"])
        self.assertEqual(reasons, {"way/11": "osm-overlap", "relation/12": "osm-overlap"})

    def test_underground_accessory_floating_and_not_standing_are_left_out(self):
        cases = {
            "way/20": ({"location": "underground"}, "underground-tag"),
            "way/21": ({"layer": "-1"}, "underground-tag"),
            "way/22": ({"building": "retail", "name": "강남역지하쇼핑센터"}, "underground-name"),
            "way/23": ({"name": "을지로 지하상가"}, "underground-name"),
            "way/24": ({"building": "roof"}, "accessory-roof"),
            "way/25": ({"building": "carport"}, "accessory-roof"),
            "way/26": ({"min_height": "5"}, "floating-part"),
            "way/27": ({"building": "construction"}, "not-standing"),
            "way/28": ({"demolished:building": "yes"}, "not-standing"),
        }
        candidates = [candidate(gid, square(2 * i, 5), tags) for i, (gid, (tags, _)) in enumerate(cases.items())]
        added, reasons, _ = self.run_select(candidates)
        self.assertEqual(added, [])
        self.assertEqual(reasons, {gid: reason for gid, (_, reason) in cases.items()})

    def test_above_ground_names_and_tags_stay(self):
        # A station building, a layer above ground and a bridge are real.
        for tags in ({"name": "지하철 2호선 역사"}, {"layer": "1"}, {"name": "214"}, {"tunnel": "no"}):
            self.assertIsNone(tag_reason({"building": "yes", **tags}, {}), tags)

    def test_tiny_outlines_are_left_out(self):
        added, reasons, _ = self.run_select([candidate("way/30", square(5, 5), area=6.0)])
        self.assertEqual((added, reasons), ([], {"way/30": "tiny"}))


    def test_an_invalid_outline_is_repaired_for_overlap_or_left_out(self):
        bowtie = shapely.Polygon([(X0 + 10 * U, Y0 + 10 * U), (X0 + 11 * U, Y0 + 11 * U),
                                  (X0 + 11 * U, Y0 + 10 * U), (X0 + 10 * U, Y0 + 11 * U)])
        fixed = tool["valid"](bowtie)
        self.assertTrue(shapely.is_valid(fixed))
        added, reasons, _ = self.run_select([candidate("way/40", fixed)], [square(10, 10, 1)])
        self.assertEqual((added, reasons), ([], {"way/40": "same-as-gis"}))


    def test_a_raw_self_intersecting_outline_still_meets_the_overlap_test(self):
        # Like way/788727981: a ring crossing itself, passed in unrepaired.
        def bowtie(x):
            return shapely.Polygon([(X0 + x * U, Y0 + 10 * U), (X0 + (x + 1) * U, Y0 + 11 * U),
                                    (X0 + (x + 1) * U, Y0 + 10 * U), (X0 + x * U, Y0 + 11 * U)])
        self.assertFalse(shapely.is_valid(bowtie(10)))
        added, reasons, _ = self.run_select([candidate("way/788727981", bowtie(10), area=500.0),
                                             candidate("way/41", bowtie(20), area=500.0)], [square(10, 10, 1)])
        self.assertEqual(reasons, {"way/788727981": "same-as-gis"})
        self.assertEqual(added, ["way/41"])


class GuardTest(unittest.TestCase):
    def test_prefix_is_a_plain_slug(self):
        self.assertEqual(tool["dataset_slug"]("seoul"), "seoul")
        self.assertEqual(tool["dataset_slug"]("busan-2"), "busan-2")
        for bad in ("", "Seoul", "../x", "a/b", "a b", "<b>", "x-", "-x", "a" * 33, "서울"):
            with self.assertRaises(ValueError, msg=bad):
                tool["dataset_slug"](bad)

    def test_output_never_inside_the_base_site(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "site"
            base.mkdir()
            self.assertEqual(tool["check_paths"](base, Path(tmp) / "out")[1], (Path(tmp) / "out").resolve())
            for output in (base / "out", base / "data" / "out", base, Path(tmp)):
                with self.assertRaises(ValueError, msg=str(output)):
                    tool["check_paths"](base, output)
            with self.assertRaises(FileNotFoundError):
                tool["check_paths"](Path(tmp) / "missing", Path(tmp) / "out2")

    def test_archive_region_must_match_the_boundary(self):
        tool["check_region_code"]("11", "KR-11")
        tool["check_region_code"]("36", "KR-50")  # Sejong: different codes, same area
        tool["check_region_code"]("11", None)
        for code, iso in (("30", "KR-11"), ("11", "KR-26"), ("11", "KR-99")):
            with self.assertRaises(ValueError, msg=(code, iso)):
                tool["check_region_code"](code, iso)

    def test_a_boundary_the_archive_does_not_cover_is_refused(self):
        tool["check_coverage"](0.99)
        # Seoul boundary over a Daejeon archive: its GIS buildings lie outside.
        with self.assertRaises(ValueError):
            tool["check_coverage"](0.0)

    def test_city_names_are_escaped_in_the_page(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            page = Path(tmp) / "index.html"
            page.write_text("<h1>서울 GIS 건물 비교판</h1><p> 건물 자료에는 OpenStreetMap 자료와 ODbL이 적용되지 않습니다.</p>")
            tool["label_page"](page, "<script>x</script>&", 3)
            text = page.read_text()
            self.assertIn("<h1>&lt;script&gt;x&lt;/script&gt;&amp; GIS+OSM 보완 로컬 시험판</h1>", text)
            self.assertNotIn("<script>", text)
            self.assertIn("ODbL 1.0", text)


class NoticeTest(unittest.TestCase):
    def test_osm_supplement_carries_odbl_and_the_local_only_label(self):
        options = {"search": True, "metro": True}
        text = tool["notice"]("2026-12-09", options, "서울특별시", 2297418, "south-korea-261212.osm.pbf", 123)
        self.assertIn("로컬 시험판", text)
        self.assertIn("공개하거나 배포하지 않습니다", text)
        self.assertIn("© OpenStreetMap contributors. 이 보완 자료에는 ODbL 1.0이 적용됩니다.", text)
        self.assertIn("relation 2297418", text)
        # The small allowed overlap is stated, not "no overlap".
        self.assertIn("외곽선의 1% 미만이면서 2m² 미만", text)
        self.assertIn("국토교통부 GIS건물통합정보", text)
        self.assertIn("Copernicus", text)
        self.assertNotIn("ODbL이 적용되지 않습니다", text)
        # The GIS section comes first, then the supplement, then the base sections.
        self.assertLess(text.index("건물 외곽선·높이"), text.index("건물 보완(OpenStreetMap)"))
        self.assertLess(text.index("건물 보완(OpenStreetMap)"), text.index("지형"))


if __name__ == "__main__":
    unittest.main()

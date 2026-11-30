"""Check how the local metro preview colors tracks and station markers."""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "preview-national.py"
SPEC = importlib.util.spec_from_file_location("preview_national", SCRIPT)
preview = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(preview)

LINE = {"type": "LineString", "coordinates": [[127.0, 37.5], [127.01, 37.51]]}
POINT = {"type": "Point", "coordinates": [127.01, 37.51]}
ROUTES = [
    {"id": "B", "name": "9호선", "color": "#BDB092"},
    {"id": "A", "name": "5호선", "color": "#996CAC"},
    {"id": "C", "name": "1호선", "color": "#0052A4"},
]


class PreviewMetroTest(unittest.TestCase):
    def display(self, *features, **filters):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "metro.geojson"
            path.write_text(json.dumps({"type": "FeatureCollection", "features": features}))
            return json.loads(preview.metro_display_data(path, **filters))["features"]

    def feature(self, geometry, routes):
        return {"type": "Feature", "geometry": geometry,
                "properties": {"osm_id": 1, "name": "환승역", "routes": routes}}

    def test_shared_track_preserves_geometry_and_offsets_routes_symmetrically(self):
        shared, single = (
            self.feature(LINE, ROUTES), self.feature(LINE, ROUTES[:1])
        )
        output = self.display(shared, single)
        self.assertEqual([feature["geometry"] for feature in output], [LINE] * 4)
        self.assertEqual([(feature["properties"]["routeId"], feature["properties"]["color"],
                           feature["properties"]["offset"]) for feature in output],
                         [("A", "#996CAC", -1), ("B", "#BDB092", 0),
                          ("C", "#0052A4", 1), ("B", "#BDB092", 0)])

    def test_station_retains_all_route_colors(self):
        transfer, single = self.display(self.feature(POINT, ROUTES), self.feature(POINT, ROUTES[:1]))
        self.assertEqual(transfer["geometry"], POINT)
        self.assertEqual(transfer["properties"]["color"], "#344556")
        self.assertEqual(single["properties"]["color"], "#BDB092")
        self.assertEqual(json.loads(transfer["properties"]["routes"]),
                         [{"name": route["name"], "color": route["color"]}
                          for route in sorted(ROUTES, key=lambda route: route["id"])])

    def test_selected_route_filters_tracks_and_stations_by_full_id(self):
        selected = {"id": "수도권 전철:1", "name": "수도권 전철 1호선", "color": "#0052A4"}
        connecting = {"id": "수도권 전철:5", "name": "서울 지하철 5호선", "color": "#996CAC"}
        other_city = {"id": "대구 도시철도:1", "name": "대구 도시철도 1호선", "color": "#D93F5C"}
        line, transfer = self.display(
            self.feature(LINE, [connecting, selected]), self.feature(POINT, [connecting, selected]),
            self.feature(LINE, [other_city]), self.feature(POINT, [other_city]),
            route_id=selected["id"],
        )
        self.assertEqual(line["geometry"], LINE)
        track = line["properties"]
        self.assertEqual(track["routeId"], selected["id"])
        self.assertEqual(track["name"], selected["name"])
        self.assertEqual(track["color"], selected["color"])
        self.assertEqual(track["offset"], 0)
        self.assertEqual(transfer["geometry"], POINT)
        self.assertEqual(transfer["properties"]["name"], "환승역")
        self.assertEqual(transfer["properties"]["color"], selected["color"])
        self.assertEqual(json.loads(transfer["properties"]["routes"]),
                         [{"name": selected["name"], "color": selected["color"]}])

    def test_unknown_route_returns_no_features(self):
        self.assertEqual(self.display(self.feature(LINE, ROUTES), self.feature(POINT, ROUTES),
                                      route_id="1"), [])

    def test_reversed_adjacent_track_preserves_route_sides_at_join(self):
        reversed_track = {"type": "LineString", "coordinates": [[127.02, 37.52], LINE["coordinates"][-1]]}
        output = self.display(self.feature(LINE, ROUTES[:2]), self.feature(reversed_track, ROUTES[:2]))
        self.assertEqual([feature["properties"]["offset"] for feature in output], [-0.5, 0.5, 0.5, -0.5])
        self.assertEqual(output[2]["geometry"], reversed_track)

    def test_route_color_is_required(self):
        with self.assertRaisesRegex(ValueError, "Missing route color"):
            self.display(self.feature(LINE, [{**ROUTES[0], "color": ""}]))


if __name__ == "__main__":
    unittest.main()

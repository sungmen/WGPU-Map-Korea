"""Check how the local metro preview colors tracks and station markers."""
from contextlib import closing
from functools import partial
import gzip
import hashlib
from http.client import HTTPConnection
import importlib.util
import json
import sys
import tempfile
from threading import Thread
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.parse import urlencode


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "preview-national.py"
sys.path.insert(0, str(SCRIPT.parent))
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
                         sorted(ROUTES, key=lambda route: route["id"]))

    def test_numeric_platform_way_is_unnamed_and_excluded_from_station_search(self):
        platform = self.feature(POINT, ROUTES[:1])
        platform["properties"].update(osm_type="way", osm_id=2, name=" 3 ")
        station = self.feature(POINT, ROUTES[:2])
        station["properties"].update(osm_type="node", osm_id=3, name="3")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "rail.geojson"
            path.write_text(json.dumps({"type": "FeatureCollection", "features": [platform, station]}))
            metro = preview.MetroData(path)
            self.assertEqual([item[1:3] for item in json.loads(metro.station_search())], [["node/3", "3"]])
            way, node = json.loads(metro.display({ROUTES[0]["id"]}))["features"]
        self.assertEqual(way["geometry"], POINT)
        self.assertEqual(way["properties"]["stationId"], "way/2")
        self.assertEqual(way["properties"]["name"], "")
        self.assertEqual(node["properties"]["stationId"], "node/3")
        self.assertEqual(node["properties"]["name"], "3")
        self.assertTrue(node["properties"]["transfer"])
        self.assertEqual(node["properties"]["color"], ROUTES[0]["color"])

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
        self.assertEqual(json.loads(transfer["properties"]["routes"]), [selected])
        self.assertIsNone(transfer["properties"]["network"])
        self.assertIsNone(transfer["properties"]["mode"])

    def test_station_exposes_only_actual_selected_routes_and_source_tags(self):
        subway = dict(ROUTES[0], network="수도권 전철", mode="subway")
        train = dict(ROUTES[1], network="다른 철도망", mode="train")
        station = self.feature(POINT, [subway, train])
        station["properties"].update(osm_id=5863378574, name="잠실", network="수도권 전철", mode="subway")
        feature, = self.display(station, route_id=train["id"])
        details = feature["properties"]
        self.assertEqual(details, {"name": "잠실", "stationId": "node/5863378574", "network": "수도권 전철",
                                   "mode": "subway", "transfer": True, "color": train["color"],
                                   "routes": details["routes"]})
        self.assertEqual(json.loads(details["routes"]), [train])

    def test_unknown_route_returns_no_features(self):
        self.assertEqual(self.display(self.feature(LINE, ROUTES), self.feature(POINT, ROUTES),
                                      route_id="1"), [])

    @patch.object(preview.PreviewHandler, "log_message")
    def test_preview_serves_catalog_and_filters_explicit_route_requests(self, _log):
        subway_2 = {"id": "수도권 전철:2", "name": "서울 지하철 2호선", "color": "#00A84D", "network": "수도권 전철"}
        subway_8 = {"id": "수도권 전철:8", "name": "서울 지하철 8호선", "color": "#E6186C"}
        daegu_1 = {"id": "대구 도시철도:1", "name": "대구 도시철도 1호선", "color": "#D93F5C"}
        routes = [subway_2, subway_8, daegu_1]
        features = [self.feature(LINE, routes[:2]), self.feature(POINT, routes[:2]), self.feature(LINE, routes[2:])]
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        dataset = Path(temporary.name).resolve()
        rail = dataset / "metro.geojson"
        rail.write_text(json.dumps({"type": "FeatureCollection", "coverage": {}, "features": features}))
        node_url = "nodes/7/110/50.json"
        node = json.dumps({"datasetId": dataset.name, "key": "7/110/50", "children": [],
                           "overview": [{}], "terrain": None}).encode()
        (dataset / node_url).parent.mkdir(parents=True)
        (dataset / node_url).write_bytes(node)
        (dataset / "manifest.json").write_text(json.dumps({"datasetId": dataset.name,
                                                           "buildingRepresentation": "footprint-v3",
                                                           "roots": [{"key": "7/110/50", "url": node_url,
                                                                       "pageBytes": len(node),
                                                                       "pageSha256": hashlib.sha256(node).hexdigest()}]}))
        (dataset / "search").mkdir()
        (dataset / "search/index.json").write_text('{"version":1,"shards":{}}')
        metro = preview.MetroData(rail)
        out = SCRIPT.parents[1] / "dist"
        responses = preview.preview_files(out, dataset, metro)
        handler = partial(preview.PreviewHandler, out=out, dataset=dataset, responses=responses, metro=metro)
        server = preview.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        worker = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01})
        worker.start()
        self.addCleanup(server.server_close)
        self.addCleanup(worker.join)
        self.addCleanup(server.shutdown)

        def get(path):
            with closing(HTTPConnection(*server.server_address, timeout=5)) as client:
                client.request("GET", path)
                with client.getresponse() as response:
                    return response.status, response.getheader("Content-Type"), response.read()

        status, _, script = get("/beta_3/main.js")
        self.assertEqual(status, 200)
        self.assertRegex(script, rb"from '\./metro-overlay\.js(?:\?[^']+)?'")
        self.assertNotIn(b"const metroRoutes=", script)
        self.assertEqual(get("/beta_3/metro.css")[:2], (200, "text/css"))
        configuration = get("/beta_3/deployment.js")[2].decode()
        metro_config = json.loads(configuration.removeprefix("export const deployment=").strip().removesuffix(";"))["metro"]
        self.assertEqual(metro_config, {"path": ".." + preview.METRO_NETWORK_PATH,
                                       "byteLength": len(rail.read_bytes()), "sha256": hashlib.sha256(rail.read_bytes()).hexdigest()})
        self.assertEqual(get(preview.METRO_NETWORK_PATH), (200, "application/geo+json", rail.read_bytes()))
        self.assertEqual(get("/beta_3/feature-details.js")[0], 200)
        coverage_url = f"/data/korea/{dataset.name}/coverage.json.gz"
        status, content_type, compressed = get(coverage_url)
        self.assertEqual((status, content_type), (200, "application/gzip"))
        descriptor = json.loads(get(f"/data/korea/{dataset.name}/manifest.json")[2])["coverage"]
        self.assertEqual(descriptor["sha256"], hashlib.sha256(compressed).hexdigest())
        self.assertEqual(json.loads(gzip.decompress(compressed))["tiles"], [[7, 110, 50, 1]])
        html = get("/beta_3/")[2].decode()
        toolbar = html.split('<div class="toolbar-actions">', 1)[1].split('</div>', 1)[0]
        self.assertIn('popovertarget="metro-picker" aria-label="도시철도 호선 선택"', toolbar)
        self.assertIn('aria-controls="metro-picker" aria-expanded="false" hidden>호선</button>', toolbar)
        self.assertIn('popover aria-labelledby="metro-picker-title"', html)
        self.assertIn('<button data-place="jamsil" data-region="서울">잠실</button>', html)
        self.assertLess(html.index('id="metro-legend"'), html.index('<details class="source-note">'))
        self.assertEqual(get(f"/data/korea/{dataset.name}/search/index.json")[0], 200)
        status, _, station_data = get("/local-stations.json")
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(station_data), [["station", "node/1", "환승역", *POINT["coordinates"],
                                                    "수도권 전철 · 서울 지하철 2호선 · 서울 지하철 8호선"]])

        endpoint = "/local-metro.geojson"
        status, content_type, raw = get(endpoint)
        self.assertEqual((status, content_type), (200, "application/geo+json"))
        self.assertEqual(len(json.loads(raw)["features"]), 4)
        self.assertEqual(get(endpoint + "?unrelated=1")[2], raw)

        selection = urlencode([("route", subway_2["id"]), ("route", daegu_1["id"])])
        status, _, raw = get(endpoint + "?" + selection)
        self.assertEqual(status, 200)
        selected = json.loads(raw)["features"]
        self.assertEqual([feature["properties"]["routeId"] for feature in selected
                          if feature["geometry"]["type"] == "LineString"], [subway_2["id"], daegu_1["id"]])
        self.assertEqual(selected[1]["properties"]["color"], subway_2["color"])
        self.assertEqual(json.loads(get(endpoint + "?route=")[2])["features"], [])
        self.assertEqual(get(endpoint + "?route=unknown")[0], 400)
        self.assertEqual(get(endpoint + "?route=%FF")[0], 400)
        self.assertEqual(get(endpoint + "?route=" + "x" * preview.METRO_QUERY_LIMIT)[0], 400)
        for line, route in ((2, subway_2), (8, subway_8)):
            status, _, raw = get(f"/local-metro-{line}.geojson")
            self.assertEqual(status, 200)
            self.assertEqual(raw, get(endpoint + "?" + urlencode({"route": route["id"]}))[2])

    def test_refinement_payloads_stay_inside_the_preview_allowlist(self):
        with tempfile.TemporaryDirectory() as directory:
            dataset = Path(directory).resolve() / "korea-lite"
            handler = preview.PreviewHandler.__new__(preview.PreviewHandler)
            handler.dataset = dataset
            for path, allowed in [
                ("refinement/nationwide/overview/13/6984/3178-0.json.gz", True),
                ("refinement/gunpo/terrain/13/6984/3178.ground.bin.gz", True),
                ("refinement/gunpo/subway/13/6984/3178.mesh.bin.gz", False),
                ("refinement/gunpo/terrain/13/6984/raw.sqlite", False),
            ]:
                target = dataset / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.touch()
                resolved = handler.translate_path(f"/data/korea/{dataset.name}/{path}")
                self.assertEqual(Path(resolved) == target, allowed, path)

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

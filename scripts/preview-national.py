"""Run a local preview with the full building dataset and an OSM rail overlay."""
import io
import json
import re
from argparse import ArgumentParser
from collections import defaultdict
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath
from urllib.parse import parse_qs, unquote, urlsplit

from lib.national_coverage import COVERAGE_PATH, local_coverage

SCRIPT_DIR = Path(__file__).resolve().parent
DATA_PATH = "/data/korea/"
DATA_FOLDERS = {"nodes", "overview", "terrain", "ground", "search"}
DATA_FILES = {"sources.json", "quality.json", "apartment-ids.json.gz"}
MIME = {"js": "text/javascript; charset=utf-8", "html": "text/html; charset=utf-8",
        "css": "text/css; charset=utf-8", "json": "application/geo+json"}
METRO_PATH = "/local-metro.geojson"
METRO_QUERY_LIMIT = 16 * 1024
METRO_PREVIEW_ROUTES = {"2": "수도권 전철:2", "8": "수도권 전철:8"}
METRO_TRIGGER = ('<button id="metro-toggle" type="button" class="metro-trigger" popovertarget="metro-picker" '
                 'aria-label="도시철도 호선 선택" aria-controls="metro-picker" aria-expanded="false">호선</button>')
METRO_LEGEND = '<ul id="metro-legend" class="metro-legend" aria-label="표시 중인 도시철도 호선" role="list" hidden></ul>'
METRO_PICKER = """  <section id="metro-picker" class="metro-picker" popover aria-labelledby="metro-picker-title">
    <header class="metro-picker-header">
      <div><h2 id="metro-picker-title">도시철도 호선</h2><p id="metro-picker-count" class="metro-picker-count" role="status"></p></div>
      <button type="button" class="metro-picker-close" popovertarget="metro-picker" popovertargetaction="hide" aria-label="호선 선택 닫기">×</button>
    </header>
    <div id="metro-regions" class="metro-regions" role="group" aria-label="도시철도 권역"></div>
    <div class="metro-actions">
      <button type="button" id="metro-select-all">전체 선택</button>
      <button type="button" id="metro-clear">모두 해제</button>
    </div>
    <div id="metro-lines" class="metro-lines"></div>
    <p id="metro-error" class="metro-error" role="status" hidden></p>
  </section>
"""


def edit_once(text, before, after):
    if text.count(before) != 1:
        raise ValueError(f"Cannot locate the map preview insertion point: {before}")
    return text.replace(before, after, 1)


def shared_track_directions(features):
    endpoints = defaultdict(list)
    for index, (feature, routes) in enumerate(features):
        geometry = feature["geometry"]
        if geometry["type"] != "LineString" or len(routes) < 2:
            continue
        route_ids = tuple(route["id"] for route in routes)
        for end, position in enumerate((geometry["coordinates"][0], geometry["coordinates"][-1])):
            endpoints[route_ids, tuple(position)].append((index, end))
    adjacent = defaultdict(list)
    for ends in endpoints.values():
        if len(ends) == 2:
            (a, a_end), (b, b_end) = ends
            if a != b:
                sign = -1 if a_end == b_end else 1
                adjacent[a].append((b, sign))
                adjacent[b].append((a, sign))
    directions = {}
    for start in adjacent:
        if start in directions:
            continue
        directions[start] = 1
        pending = [start]
        while pending:
            current = pending.pop()
            for neighbor, sign in adjacent[current]:
                if neighbor not in directions:
                    directions[neighbor] = directions[current] * sign
                    pending.append(neighbor)
    return directions


def station_name(props):
    name = (props["name"] or "").strip()
    if props.get("osm_type") == "way" and re.fullmatch(r"[0-9]+", name):
        return ""
    return name


def station_id(props):
    return f"{props.get('osm_type', 'node')}/{props['osm_id']}"


def station_route_details(route):
    return {key: route[key] for key in ("id", "name", "color", "network", "mode")
            if key in route and isinstance(route[key], str) and route[key].strip()}


class MetroData:
    def __init__(self, rail):
        self.metadata = json.loads(rail.read_bytes())
        self.features = []
        self.catalog = {}
        for feature in self.metadata.pop("features"):
            props = feature["properties"]
            routes = props["routes"]
            if not routes or any(not re.fullmatch(r"#[0-9a-fA-F]{6}", route["color"] or "") for route in routes):
                raise ValueError(f"Missing route color at OSM object {props['osm_id']}")
            for route in routes:
                route_id = route["id"]
                if not isinstance(route_id, str) or not route_id.strip():
                    raise ValueError(f"Invalid route ID at OSM object {props['osm_id']}")
                prefix, separator, _ = route_id.partition(":")
                item = dict(id=route_id, name=route["name"], color=route["color"],
                            network=route.get("network") or (prefix if separator else "기타"))
                if self.catalog.setdefault(route_id, item) != item:
                    raise ValueError(f"Conflicting route details for {route_id}")
            self.features.append((feature, sorted(routes, key=lambda route: route["id"])))
        self.catalog = dict(sorted(self.catalog.items()))

    def station_search(self):
        stations = []
        for feature, routes in self.features:
            if feature["geometry"]["type"] != "Point":
                continue
            props = feature["properties"]
            name = station_name(props)
            if not name:
                continue
            lng, lat = feature["geometry"]["coordinates"]
            networks = dict.fromkeys(self.catalog[route["id"]]["network"] for route in routes)
            label = " · ".join([*networks, *(route["name"] for route in routes)])
            stations.append(["station", station_id(props), name, lng, lat, label])
        return json.dumps(stations, ensure_ascii=False, separators=(",", ":")).encode()

    def selected_routes(self, query):
        if len(query) > METRO_QUERY_LIMIT:
            raise ValueError("Metro route query is too long")
        fields = parse_qs(query, keep_blank_values=True, errors="strict", max_num_fields=len(self.catalog) + 8)
        if "route" not in fields:
            return None
        route_ids = frozenset(fields["route"])
        if route_ids == {""}:
            return frozenset()
        if not route_ids <= self.catalog.keys():
            raise ValueError("Unknown metro route selection")
        return route_ids

    def display(self, route_ids=None):
        features = self.features
        if route_ids is not None:
            features = []
            for feature, routes in self.features:
                selected = [route for route in routes if route["id"] in route_ids]
                if selected:
                    features.append((feature, selected))
        directions = shared_track_directions(features)
        display_features = []
        for feature_index, (feature, routes) in enumerate(features):
            props = feature["properties"]
            if feature["geometry"]["type"] == "LineString":
                for index, route in enumerate(routes):
                    display_features.append({**feature, "properties": {
                        "name": route["name"], "routeId": route["id"], "color": route["color"],
                        "offset": (index - (len(routes) - 1) / 2) * directions.get(feature_index, 1),
                    }})
            else:
                display_features.append({**feature, "properties": {
                    "name": station_name(props), "stationId": station_id(props),
                    "network": props.get("network"), "mode": props.get("mode"),
                    "transfer": len(props["routes"]) > 1,
                    "color": routes[0]["color"] if len(routes) == 1 else "#344556",
                    "routes": json.dumps([station_route_details(route) for route in routes], ensure_ascii=False),
                }})
        data = {**self.metadata, "features": display_features}
        if route_ids is not None:
            data.pop("coverage", None)
        return json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()


def metro_display_data(rail, route_id=None):
    return MetroData(rail).display(None if route_id is None else {route_id})


def preview_files(out, dataset, metro):
    manifest = json.loads((dataset / "manifest.json").read_bytes())
    if manifest.get("buildingRepresentation") != "footprint-v3" or manifest["datasetId"] != dataset.name:
        raise ValueError("Expected the versioned nationwide footprint dataset")
    manifest.pop("subwayStationsUrl", None)
    manifest.pop("filesUrl", None)
    manifest.pop("coverage", None)
    manifest["subway"] = []
    coverage_response = {}
    if manifest.get("roots"):
        try:
            manifest["coverage"], coverage_bytes = local_coverage(dataset, manifest)
            coverage_response[f"{DATA_PATH}{dataset.name}/{COVERAGE_PATH}"] = ("application/gzip", coverage_bytes)
        except (OSError, ValueError, KeyError, TypeError) as error:
            manifest["coverageError"] = True
            print(f"Local coverage index unavailable: {error}", flush=True)
    config = {"dataBase": "../data/korea/", "defaultDataset": dataset.name, "subway": False, "satellite": None,
              "stationSearchFile": "local-stations.json"}

    app = out / "beta_3"
    html = (app / "index.html").read_text(encoding="utf-8")
    html = edit_once(html, '<!-- preview-metro-trigger -->', METRO_TRIGGER)
    html = edit_once(html, '<!-- preview-metro-legend -->', METRO_LEGEND)
    html = edit_once(html, '</head>', '  <link rel="stylesheet" href="/preview-national-metro.css">\n</head>')
    html = edit_once(html, '</body>', METRO_PICKER + '</body>')
    daejeon_button = '<button data-place="daejeon">대전</button>'
    html = edit_once(html, daejeon_button, daejeon_button + '\n'
                     '      <button data-place="daegu">대구</button>\n'
                     '      <button data-place="dogok" data-region="서울">도곡로</button>\n'
                     '      <button data-place="jamsil" data-region="서울">잠실</button>')
    terrain_note = '원본 자료가 없는 지형은 표시하지 않습니다.'
    html = edit_once(html, terrain_note, terrain_note +
                     ' 도시철도 선로와 역 위치, 호선별 색상은 OpenStreetMap 자료를 사용합니다.')
    source = (app / "main.js").read_text(encoding="utf-8")
    source = edit_once(source, 'const PLACES={',
                       'const PLACES={\n'
                       '  jamsil:{center:[127.1012,37.514],zoom:innerWidth<700?13.25:14.15,pitch:30,bearing:0},\n'
                       '  dogok:{center:[127.042,37.4946],zoom:16,pitch:40,bearing:0},\n'
                       '  daegu:{center:[128.6014,35.8714],zoom:14.8,pitch:40,bearing:-20},')
    source = edit_once(source, 'gwangju:{center:[126.8526,35.1595],',
                       'gwangju:{center:[126.84864,35.14677],')
    line = 'map.addControl(new maplibre.ScaleControl'
    catalog = json.dumps(list(metro.catalog.values()), ensure_ascii=False, separators=(",", ":"))
    source = edit_once(source, line, f"const metroRoutes={catalog};\n"
                       "const inspectMetroStation=installMetroOverlay(map,maplibre,document.querySelector('#metro-picker'),osmCredit,metroRoutes,params,mapClickMode.canInspect);\n"
                       + line)
    building_click = "if(!mapClickMode.canInspect(event))return;"
    source = edit_once(source, building_click, building_click +
                       "\n  if(inspectMetroStation(event))return;")
    source = "import {installMetroOverlay} from '/preview-national-metro.js';\n" + source
    return {
        **coverage_response,
        "/beta_3/deployment.js": (MIME["js"], ("export const deployment=" + json.dumps(config) + ";\n").encode()),
        "/beta_3/index.html": (MIME["html"], html.encode()),
        "/beta_3/main.js": (MIME["js"], source.encode()),
        "/preview-national-metro.js": (MIME["js"], (SCRIPT_DIR / "preview-national-metro.js").read_bytes()),
        "/preview-national-metro.css": (MIME["css"], (SCRIPT_DIR / "preview-national-metro.css").read_bytes()),
        "/local-stations.json": ("application/json; charset=utf-8", metro.station_search()),
        METRO_PATH: (MIME["json"], metro.display()),
        **{f"/local-metro-{line}.geojson": (MIME["json"], metro.display({route_id}))
           for line, route_id in METRO_PREVIEW_ROUTES.items()},
        DATA_PATH + dataset.name + "/manifest.json": ("application/json", json.dumps(manifest).encode()),
    }


class PreviewHandler(SimpleHTTPRequestHandler):
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, ".mjs": "text/javascript", ".wasm": "application/wasm"}

    def __init__(self, *args, out, dataset, responses, metro, **kwargs):
        self.dataset = dataset
        self.responses = responses
        self.metro = metro
        super().__init__(*args, directory=str(out), **kwargs)

    def send_head(self):
        request = urlsplit(self.path)
        request_path = request.path
        if request_path == "/beta_3/":
            request_path += "index.html"
        response = self.responses.get(request_path)
        if request_path == METRO_PATH and request.query:
            try:
                route_ids = self.metro.selected_routes(request.query)
            except ValueError:
                self.send_error(400, "Invalid metro route selection")
                return None
            if route_ids is not None:
                response = (MIME["json"], self.metro.display(route_ids))
        if response is not None:
            content_type, body = response
            self.send_response(200)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            return io.BytesIO(body)
        return super().send_head()

    def translate_path(self, path):
        url_path = unquote(urlsplit(path).path)
        if not url_path.startswith(DATA_PATH):
            return super().translate_path(path)
        parts = PurePosixPath(url_path.removeprefix(DATA_PATH)).parts
        if len(parts) >= 2 and parts[0] == self.dataset.name and ".." not in parts:
            candidate = self.dataset.joinpath(*parts[1:]).resolve()
            if candidate.is_relative_to(self.dataset) and candidate.is_file():
                relative = candidate.relative_to(self.dataset).parts
                if relative[0] in DATA_FOLDERS or (len(relative) == 1 and relative[0] in DATA_FILES):
                    return str(candidate)
        return str(SCRIPT_DIR / "missing-preview-file")

    def list_directory(self, path):
        self.send_error(404)
        return None


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--dataset", type=Path, required=True)
    parser.add_argument("--metro", type=Path, required=True, help="Path to the local OSM metro GeoJSON")
    parser.add_argument("--port", type=int, default=8099)
    args = parser.parse_args()
    out, dataset = args.out.resolve(strict=True), args.dataset.resolve(strict=True)
    metro = MetroData(args.metro.resolve(strict=True))
    handler = partial(PreviewHandler, out=out, dataset=dataset, responses=preview_files(out, dataset, metro), metro=metro)
    with ThreadingHTTPServer(("127.0.0.1", args.port), handler) as server:
        print(f"http://127.0.0.1:{args.port}/beta_3/", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()

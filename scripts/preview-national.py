"""Run a local preview with the full building dataset and an OSM rail overlay."""
import io
import json
import re
from argparse import ArgumentParser
from collections import defaultdict
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath
from urllib.parse import unquote, urlsplit


SCRIPT_DIR = Path(__file__).resolve().parent
DATA_PATH = "/data/korea/"
DATA_FOLDERS = {"nodes", "overview", "terrain", "ground"}
DATA_FILES = {"sources.json", "quality.json", "apartment-ids.json.gz"}
MIME = {"js": "text/javascript; charset=utf-8", "html": "text/html; charset=utf-8", "json": "application/geo+json"}
METRO_PREVIEW_ROUTES = {"2": "수도권 전철:2", "8": "수도권 전철:8"}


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


def metro_display_data(rail, route_id=None):
    data = json.loads(rail.read_bytes())
    features = []
    for feature in data["features"]:
        props = feature["properties"]
        routes = sorted(props["routes"], key=lambda route: route["id"])
        if not routes or any(not re.fullmatch(r"#[0-9a-fA-F]{6}", route["color"] or "") for route in routes):
            raise ValueError(f"Missing route color at OSM object {props['osm_id']}")
        if route_id is not None:
            routes = [route for route in routes if route["id"] == route_id]
        if routes:
            features.append((feature, routes))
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
                "name": props["name"], "color": routes[0]["color"] if len(routes) == 1 else "#344556",
                "routes": json.dumps([{"name": route["name"], "color": route["color"]} for route in routes], ensure_ascii=False),
            }})
    if route_id is not None:
        data.pop("coverage", None)
    return json.dumps({**data, "features": display_features}, ensure_ascii=False, separators=(",", ":")).encode()


def preview_files(out, dataset, rail):
    manifest = json.loads((dataset / "manifest.json").read_bytes())
    if manifest.get("buildingRepresentation") != "footprint-v3" or manifest["datasetId"] != dataset.name:
        raise ValueError("Expected the versioned nationwide footprint dataset")
    manifest.pop("subwayStationsUrl", None)
    manifest.pop("filesUrl", None)
    manifest["subway"] = []
    config = {"dataBase": "../data/korea/", "defaultDataset": dataset.name, "subway": False, "satellite": None}

    app = out / "beta_3"
    html = (app / "index.html").read_text(encoding="utf-8")
    metro_views = {
        line: {"url": f"/local-metro-{line}.geojson", "label": f"서울 지하철 {line}호선"}
        for line in METRO_PREVIEW_ROUTES
    }
    route_links = ''.join(f'<a href="?place=jamsil&amp;line={line}">{line}호선</a>' for line in metro_views)
    html = edit_once(html, '<label class="option"><input id="slope"',
                     '<label class="option"><input id="national-metro" type="checkbox" checked>'
                     '<span>전국 도시철도 노선·역</span></label>\n'
                     f'      <nav class="option" aria-label="잠실역 호선 비교">{route_links}'
                     '<a href="?place=jamsil">전체 노선</a></nav>\n      <label class="option"><input id="slope"')
    daejeon_button = '<button data-place="daejeon">대전</button>'
    html = edit_once(html, daejeon_button, daejeon_button + '<button data-place="daegu">대구</button><button data-place="dogok">도곡로</button>')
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
    views = json.dumps(list(metro_views.items()), ensure_ascii=False)
    source = edit_once(source, line, f"const metroView=new Map({views}).get(params.get('line'));\n"
                       "installMetroOverlay(map,maplibre,document.querySelector('#national-metro'),osmCredit,metroView);\n" + line)
    building_click = "map.on('click',event=>{"
    source = edit_once(source, building_click, building_click +
                       "if(map.getLayer('metro-station')&&map.queryRenderedFeatures(event.point,{layers:['metro-station']}).length)return;")
    source = "import {installMetroOverlay} from '/preview-national-metro.js';\n" + source
    return {
        "/beta_3/deployment.js": (MIME["js"], ("export const deployment=" + json.dumps(config) + ";\n").encode()),
        "/beta_3/index.html": (MIME["html"], html.encode()),
        "/beta_3/main.js": (MIME["js"], source.encode()),
        "/preview-national-metro.js": (MIME["js"], (SCRIPT_DIR / "preview-national-metro.js").read_bytes()),
        "/local-metro.geojson": (MIME["json"], metro_display_data(rail)),
        **{metro_views[line]["url"]: (MIME["json"], metro_display_data(rail, route_id))
           for line, route_id in METRO_PREVIEW_ROUTES.items()},
        DATA_PATH + dataset.name + "/manifest.json": ("application/json", json.dumps(manifest).encode()),
    }


class PreviewHandler(SimpleHTTPRequestHandler):
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, ".mjs": "text/javascript", ".wasm": "application/wasm"}

    def __init__(self, *args, out, dataset, responses, **kwargs):
        self.dataset = dataset
        self.responses = responses
        super().__init__(*args, directory=str(out), **kwargs)

    def send_head(self):
        request_path = urlsplit(self.path).path
        if request_path == "/beta_3/":
            request_path += "index.html"
        if request_path in self.responses:
            content_type, body = self.responses[request_path]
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
    rail = args.metro.resolve(strict=True)
    handler = partial(PreviewHandler, out=out, dataset=dataset, responses=preview_files(out, dataset, rail))
    with ThreadingHTTPServer(("127.0.0.1", args.port), handler) as server:
        print(f"http://127.0.0.1:{args.port}/beta_3/", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()

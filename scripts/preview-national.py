"""Run a local preview with the full building dataset and an OSM rail overlay."""
import io
import json
import re
from argparse import ArgumentParser
from collections import defaultdict
from functools import partial
from hashlib import sha256
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath
from urllib.parse import parse_qs, unquote, urlsplit

from lib.national_coverage import COVERAGE_PATH, local_coverage
from lib.public_metro import METRO_DIRECTORY
from lib.public_search import SEARCH_INDEX, SHARED_SEARCH_PATH

SCRIPT_DIR = Path(__file__).resolve().parent
DATA_PATH = "/data/korea/"
DATA_FOLDERS = {"nodes", "overview", "terrain", "ground", "search"}
REFINEMENT_PATH = re.compile(
    r"refinement/(?:gunpo/(?:overview|terrain)|nationwide/overview)/[0-9]+/[0-9]+/[A-Za-z0-9_.-]+\.gz"
)
DATA_FILES = {"sources.json", "quality.json", "apartment-ids.json.gz"}
MIME = {"js": "text/javascript; charset=utf-8", "html": "text/html; charset=utf-8",
        "css": "text/css; charset=utf-8", "json": "application/geo+json"}
METRO_PATH = "/local-metro.geojson"
METRO_NETWORK_PATH = "/data/metro/local-preview/network.geojson"
METRO_QUERY_LIMIT = 16 * 1024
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
        self.raw = rail.read_bytes()
        self.metadata = json.loads(self.raw)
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


def preview_files(out, dataset, metro, routing_url=None):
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
              "metro": {"path": ".." + METRO_NETWORK_PATH, "byteLength": len(metro.raw), "sha256": sha256(metro.raw).hexdigest()}}
    if (out / SHARED_SEARCH_PATH / SEARCH_INDEX).is_file():
        config["searchBase"] = f"../{SHARED_SEARCH_PATH}/"
    if routing_url is not None:
        config["routingUrl"] = routing_url
    bundled_metro = out / METRO_DIRECTORY / "network.geojson"
    if bundled_metro.is_file() and bundled_metro.stat().st_size == len(metro.raw) and bundled_metro.read_bytes() == metro.raw:
        config["metro"].update(path=f"../{METRO_DIRECTORY}/network.geojson",
                               licensePath=f"../{METRO_DIRECTORY}/DATA-LICENSE.txt")

    app = out / "beta_3"
    html = (app / "index.html").read_text(encoding="utf-8")
    daejeon_button = '<button data-place="daejeon">대전</button>'
    html = edit_once(html, daejeon_button, daejeon_button + '\n'
                     '      <button data-place="daegu">대구</button>\n'
                     '      <button data-place="dogok" data-region="서울">도곡로</button>\n'
                     '      <button data-place="jamsil" data-region="서울">잠실</button>')
    source = (app / "main.js").read_text(encoding="utf-8")
    source = edit_once(source, 'const PLACES={',
                       'const PLACES={\n'
                       '  jamsil:{center:[127.1012,37.514],zoom:innerWidth<700?13.25:14.15,pitch:30,bearing:0},\n'
                       '  dogok:{center:[127.042,37.4946],zoom:16,pitch:40,bearing:0},\n'
                       '  daegu:{center:[128.6014,35.8714],zoom:14.8,pitch:40,bearing:-20},')
    source = edit_once(source, 'gwangju:{center:[126.8526,35.1595],',
                       'gwangju:{center:[126.84864,35.14677],')
    return {
        **coverage_response,
        "/beta_3/deployment.js": (MIME["js"], ("export const deployment=" + json.dumps(config) + ";\n").encode()),
        "/beta_3/index.html": (MIME["html"], html.encode()),
        "/beta_3/main.js": (MIME["js"], source.encode()),
        METRO_NETWORK_PATH: (MIME["json"], metro.raw),
        # These view endpoints remain available to local inspection tools.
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
                if (relative[0] in DATA_FOLDERS or (len(relative) == 1 and relative[0] in DATA_FILES)
                        or REFINEMENT_PATH.fullmatch("/".join(relative))):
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
    parser.add_argument("--routing-url", help="Base URL for the local OSRM server")
    parser.add_argument("--port", type=int, default=8099)
    args = parser.parse_args()
    if args.routing_url:
        route = urlsplit(args.routing_url)
        if (route.scheme not in ("http", "https") or route.hostname not in ("127.0.0.1", "localhost", "::1")
                or route.username or route.password or route.query or route.fragment):
            parser.error("--routing-url must be a loopback URL without credentials, query or fragment")
    out, dataset = args.out.resolve(strict=True), args.dataset.resolve(strict=True)
    metro = MetroData(args.metro.resolve(strict=True))
    handler = partial(PreviewHandler, out=out, dataset=dataset,
                      responses=preview_files(out, dataset, metro, args.routing_url), metro=metro)
    with ThreadingHTTPServer(("127.0.0.1", args.port), handler) as server:
        print(f"http://127.0.0.1:{args.port}/beta_3/", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()

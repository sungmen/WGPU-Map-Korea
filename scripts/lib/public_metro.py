"""Validate and stage the separate, flat OSM metro release for a static site."""

import hashlib
import json
import re
from collections import Counter


METRO_DIRECTORY = "data/metro/korea-261009-osm-v1"
METRO_MAX_BYTES = 4 * 1024 * 1024
OSM_FILE = "south-korea-261009.osm.pbf"
OSM_SHA256 = "70007aa979f8e362ca609fdc2d6302164c2f1379f11c8fc5fd39a7a2e79d3c17"
OSM_SNAPSHOT = "2026-10-09"
OSM_COPYRIGHT = "https://www.openstreetmap.org/copyright"
ODBL_URL = "https://opendatacommons.org/licenses/odbl/1-0/"
GEOFABRIK_URL = "https://download.geofabrik.de/asia/south-korea.html"
SOURCE_FIELDS = {
    "name": "OpenStreetMap via Geofabrik South Korea",
    "snapshot": OSM_SNAPSHOT,
    "file": OSM_FILE,
    "replication_timestamp": "2026-10-09T20:21:04Z",
    "sha256": OSM_SHA256,
    "url": GEOFABRIK_URL,
    "attribution": "© OpenStreetMap contributors, Geofabrik",
    "license": "ODbL 1.0",
    "height": "None. Planimetric WGS 84 coordinates only.",
}
NETWORK_COUNTS = {"수도권 전철": 24, "부산 도시철도": 6, "대구 도시철도": 4, "대전 도시철도": 1, "광주 도시철도": 1}
ROUTE_FIELDS = {"id", "name", "network", "mode", "color"}
ROUTE_MODES = ("subway", "light_rail", "monorail", "train")
EXPECTED_STATS = {"route_groups": 36, "relations": 255, "line_features": 3756, "station_features": 986}


class MetroPackageError(ValueError):
    """The requested public metro data cannot be packaged."""


def require(condition, message):
    if not condition:
        raise MetroPackageError(message)


def unique_fields(pairs):
    fields = dict(pairs)
    require(len(fields) == len(pairs), "Public metro GeoJSON contains duplicate JSON fields")
    return fields


def reject_nonstandard_number(value):
    raise MetroPackageError(f"Public metro GeoJSON contains an invalid number: {value}")


def valid_text(value):
    return isinstance(value, str) and 0 < len(value) <= 180 and value == value.strip() and value.isprintable()


def valid_position(position):
    return (isinstance(position, list) and len(position) == 2
            and all(type(value) in (int, float) for value in position)
            and -180 <= position[0] <= 180 and -90 <= position[1] <= 90)


def validate_routes(coverage):
    require(isinstance(coverage, dict) and coverage.keys() == {"criteria", "route_groups", "stats"}
            and isinstance(coverage["criteria"], str) and 0 < len(coverage["criteria"]) <= 1024
            and coverage["criteria"].isprintable(), "Public metro GeoJSON is missing coverage metadata")
    groups, stats = coverage["route_groups"], coverage["stats"]
    require(isinstance(groups, list) and len(groups) == EXPECTED_STATS["route_groups"],
            "Public metro must contain all 36 OSM route groups")
    require(isinstance(stats, dict) and all(stats.get(key) == count for key, count in EXPECTED_STATS.items()),
            "Public metro counts do not match the 2026-10-09 release")
    routes = {}
    networks = Counter()
    relation_count = 0
    for route in groups:
        require(isinstance(route, dict) and route.keys() == ROUTE_FIELDS | {"relations"}
                and all(valid_text(route[key]) for key in ROUTE_FIELDS)
                and route["mode"] in ROUTE_MODES and re.fullmatch(r"#[0-9a-fA-F]{6}", route["color"])
                and route["id"].partition(":")[:2] == (route["network"], ":")
                and bool(route["id"].partition(":")[2]) and route["id"] not in routes
                and type(route["relations"]) is int and route["relations"] > 0,
                "Public metro contains an invalid or duplicate route group")
        routes[route["id"]] = {key: route[key] for key in ROUTE_FIELDS}
        networks[route["network"]] += 1
        relation_count += route["relations"]
    require(networks == NETWORK_COUNTS and relation_count == EXPECTED_STATS["relations"],
            "Public metro route coverage does not match the 2026-10-09 release")
    return routes


def validate_features(features, routes):
    expected = {"LineString": EXPECTED_STATS["line_features"], "Point": EXPECTED_STATS["station_features"]}
    require(isinstance(features, list) and len(features) == sum(expected.values()),
            "Public metro must contain 3,756 tracks and 986 station markers")
    counts = Counter()
    covered = {"LineString": set(), "Point": set()}
    objects = set()
    for number, feature in enumerate(features, 1):
        message = f"Invalid public metro feature {number}"
        require(isinstance(feature, dict) and feature.keys() == {"type", "geometry", "properties"}
                and feature["type"] == "Feature", message)
        geometry, props = feature["geometry"], feature["properties"]
        require(isinstance(geometry, dict) and geometry.keys() == {"type", "coordinates"}
                and geometry["type"] in ("LineString", "Point"), f"{message}: expected a 2D track or station")
        kind, positions = geometry["type"], geometry["coordinates"]
        is_line = kind == "LineString"
        if is_line:
            require(isinstance(positions, list) and len(positions) >= 2 and all(map(valid_position, positions))
                    and any(point != positions[0] for point in positions[1:]), f"{message}: invalid 2D track")
        else:
            require(valid_position(positions), f"{message}: invalid 2D station coordinates")

        fields = {"kind", "name", "network", "mode", "color", "osm_id", "osm_type", "routes"}
        if is_line:
            fields.add("railway")
        require(isinstance(props, dict) and props.keys() == fields
                and props["kind"] == ("line" if is_line else "station") and valid_text(props["name"])
                and type(props["osm_id"]) is int and 0 < props["osm_id"] < 2**53
                and props["osm_type"] in (("way",) if is_line else ("node", "way"))
                and (not is_line or props["railway"] in ("subway", "light_rail", "rail", "monorail"))
                and isinstance(props["routes"], list) and 0 < len(props["routes"]) <= len(routes), message)
        object_id = (props["osm_type"], props["osm_id"])
        require(object_id not in objects, f"{message}: duplicate OSM object")
        objects.add(object_id)

        memberships = set()
        for route in props["routes"]:
            require(isinstance(route, dict) and isinstance(route.get("id"), str)
                    and route == routes.get(route["id"]) and route["id"] not in memberships,
                    f"{message}: inconsistent route membership")
            memberships.add(route["id"])
        primary = props["routes"][0]
        require(all(props[key] == primary[key] for key in ("network", "mode", "color"))
                and (not is_line or props["name"] == primary["name"]), f"{message}: inconsistent route details")
        counts[kind] += 1
        covered[kind].update(memberships)
    require(counts == expected and all(membership == routes.keys() for membership in covered.values()),
            "Public metro route, track or station coverage is incomplete")


def read_public_metro(path):
    try:
        with path.open("rb") as stream:
            raw = stream.read(METRO_MAX_BYTES + 1)
    except OSError as error:
        raise MetroPackageError(f"Cannot read public metro GeoJSON: {error}") from error
    require(0 < len(raw) <= METRO_MAX_BYTES, "Public metro GeoJSON must be between 1 byte and 4 MiB")
    try:
        data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields, parse_constant=reject_nonstandard_number)
    except (UnicodeError, json.JSONDecodeError, RecursionError) as error:
        raise MetroPackageError("Public metro file must contain valid UTF-8 GeoJSON") from error
    require(isinstance(data, dict) and data.keys() == {"type", "source", "coverage", "features"}
            and data["type"] == "FeatureCollection", "Public metro file must be an OSM GeoJSON FeatureCollection")
    source = data["source"]
    require(isinstance(source, dict) and source.keys() == SOURCE_FIELDS.keys() | {"license_url"}
            and all(source[key] == value for key, value in SOURCE_FIELDS.items())
            and source["license_url"] in (ODBL_URL, OSM_COPYRIGHT),
            "Public metro provenance must match the pinned 2026-10-09 Geofabrik OSM snapshot and ODbL 1.0")
    routes = validate_routes(data["coverage"])
    validate_features(data["features"], routes)
    return raw


def check_building_osm_snapshot(path, purpose="public metro"):
    try:
        provenance = json.loads(path.read_bytes())
        pbf = [entry for entry in provenance["files"] if entry["file"].endswith(".osm.pbf")]
        matching = (provenance["snapshot"] == OSM_SNAPSHOT and len(pbf) == 1
                    and pbf[0]["file"] == OSM_FILE and pbf[0]["sha256"] == OSM_SHA256)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        raise MetroPackageError(f"Cannot verify the building dataset's OSM provenance for {purpose}") from error
    require(matching, f"Building and {purpose} data must use the same pinned 2026-10-09 Geofabrik OSM snapshot")


def stage_public_metro(site, raw):
    directory = site / METRO_DIRECTORY
    directory.mkdir(parents=True)
    (directory / "network.geojson").write_bytes(raw)
    (directory / "DATA-LICENSE.txt").write_text(
        "대한민국 도시철도 위치 데이터 · korea-261009-osm-v1\n\n"
        "© OpenStreetMap contributors. 원자료 제공 Geofabrik. 가공 데이터는 ODbL 1.0으로 제공합니다.\n"
        f"{OSM_COPYRIGHT}\n{ODBL_URL}\n{GEOFABRIK_URL}\n\n"
        f"OSM 추출본: {OSM_FILE} ({SOURCE_FIELDS['replication_timestamp']})\n"
        f"원본 SHA-256: {OSM_SHA256}\n\n"
        "같은 폴더의 network.geojson에서 전체 가공 데이터를 무료로 받을 수 있습니다.\n"
        "선로와 역·승강장 위치는 이 스냅샷의 OSM 태그와 관계에서 추출한 WGS 84 평면 좌표입니다.\n"
        "운행 현황이나 공식 역 목록을 보장하지 않으며 높이·심도가 포함되지 않습니다.\n",
        encoding="utf-8",
    )
    return {
        "path": f"../{METRO_DIRECTORY}/network.geojson",
        "byteLength": len(raw),
        "sha256": hashlib.sha256(raw).hexdigest(),
        "licensePath": f"../{METRO_DIRECTORY}/DATA-LICENSE.txt",
    }

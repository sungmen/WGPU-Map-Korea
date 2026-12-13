"""Generate a local A/B preview with identical OSM footprints and two height sources."""

import argparse
import gzip
import hashlib
import json
import math
import shutil
import sqlite3
import struct
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REGISTER_URL = "https://www.data.go.kr/data/15083092/fileData.do"
KOGL_URL = "https://www.kogl.or.kr/info/licenseType1.do"
OSM_URL = "https://www.openstreetmap.org/copyright"
TABLE_COMMIT = "2dd0f61a228186887f147a2ff371969fc9851db5"
TABLE_URL = f"https://raw.githubusercontent.com/dohoon84/bumpinto-world/{TABLE_COMMIT}/data/gangnam_vworld_heights.json"
TABLE_SHA256 = "42cc63ae50a30b6053c953f1cd68a81e26d0e173ea1dee74b358a662bbd1702e"
BOUNDS = (127.023, 37.493, 127.041, 37.507)
LEAF_ZOOM = 13
ROOT_ZOOM = 7
VERTEX_SIZE = 28
INSTANCE_SIZE = 56
EARTH_CIRCUMFERENCE = 40030228.88407185
CASES = ("height-osm", "height-kogl")


def json_bytes(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def read_json(path):
    return json.loads(path.read_bytes())


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def mercator_y(lat):
    return (1 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2


def meter_scale(y):
    return math.cosh(math.pi * (1 - 2 * y)) / EARTH_CIRCUMFERENCE


def read_height_table(path):
    raw = path.read_bytes()
    if sha(raw) != TABLE_SHA256:
        raise ValueError("Height table differs from the pinned GIS building data extract")
    rows = {}
    counts = Counter()
    for osm_id, source, value, _ in json.loads(raw)["rows"]:
        if source != "hg":
            counts["floorOnlyExcluded"] += 1
            continue
        counts["registeredHeights"] += 1
        if osm_id[:1] not in ("w", "r") or not osm_id[1:].isascii() or not osm_id[1:].isdigit():
            counts["splitFootprintsExcluded"] += 1
            continue
        if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
            raise ValueError("Invalid source height")
        gid = ("way/" if osm_id[0] == "w" else "relation/") + osm_id[1:]
        if gid in rows:
            raise ValueError(f"Height table has duplicate ID {gid}")
        rows[gid] = value
    return rows, counts


def find_matches(index, heights, counts):
    west, south, east, north = BOUNDS
    w, e = (west + 180) / 360, (east + 180) / 360
    n, s = mercator_y(north), mercator_y(south)
    tiles = tuple(int(value * 2**LEAF_ZOOM) for value in (w, e, n, s))
    sql = """SELECT gid,x,y,properties FROM buildings
             WHERE x BETWEEN ? AND ? AND y BETWEEN ? AND ?
               AND (west+east)/2 BETWEEN ? AND ?
               AND (north+south)/2 BETWEEN ? AND ? ORDER BY gid"""
    matches = {}
    with sqlite3.connect(index.resolve().as_uri() + "?mode=ro", uri=True) as db:
        source_hash = db.execute("SELECT value FROM meta WHERE key='source'").fetchone()[0]
        for gid, x, y, properties in db.execute(sql, (*tiles, w, e, n, s)):
            counts["footprintsInBounds"] += 1
            if gid in heights:
                props = json.loads(properties)
                matches[gid] = {"tile": f"{LEAF_ZOOM}/{x}/{y}", "height": heights[gid],
                                "osmSource": props["source"]}
    if not matches:
        raise ValueError("No registered heights matched the current OSM footprints")
    counts["missingOsmId"] = len(heights) - len(matches)
    return matches, source_hash


def load_payload(dataset, entry):
    path = (dataset / entry["url"]).resolve(strict=True)
    if not path.is_relative_to(dataset):
        raise ValueError("Payload path escapes the source dataset")
    packed = path.read_bytes()
    if len(packed) != entry["compressedByteLength"] or sha(packed) != entry["sha256"]:
        raise ValueError(f"Payload digest mismatch at {path.name}")
    raw = gzip.decompress(packed)
    if len(raw) != entry["byteLength"] or sha(raw) != entry["uncompressedSha256"]:
        raise ValueError(f"Decoded payload digest mismatch at {path.name}")
    return raw


def save_payload(dataset, url, raw):
    compressed = gzip.compress(raw, compresslevel=6, mtime=0)
    write(dataset / url, compressed)
    return dict(url=url, byteLength=len(raw), compressedByteLength=len(compressed),
                sha256=sha(compressed), uncompressedSha256=sha(raw))


def set_registered_height(building, vertices, instance, origin_y, registered):
    old_floor = building["minHeight"]
    old_roof = building["renderHeight"]
    height = registered["height"]
    for offset in range(0, len(vertices), VERTEX_SIZE):
        y, z = struct.unpack_from("<ff", vertices, offset + 4)
        scale = meter_scale(origin_y + z)
        # The original wire mesh contains a base and a roof per polygon. Use
        # its original Y solely to find which plane each vertex belongs to.
        new_y = height * scale if y > (old_floor + old_roof) * scale * .5 else 0.
        struct.pack_into("<f", vertices, offset + 4, new_y)
    north, south = (struct.unpack_from("<f", instance, i)[0] + origin_y for i in (4, 12))
    roofs = [height * meter_scale(y) for y in (north, south)]
    struct.pack_into("<8f", instance, 16, 0., 0., 0., 0., *roofs, *roofs)
    building.update(source="vworld-building-register", height=height, renderHeight=height,
                    heightMeters=height, minHeight=0, geometricErrorMeters=height, levels=None)


def write_subset(dataset, resource, document, payloads, matches, public):
    mesh, indices, instances = payloads
    new_mesh, new_indices, new_instances = bytearray(), bytearray(), bytearray()
    records = []
    for pos, original in enumerate(document["buildings"]):
        if original["globalId"] not in matches:
            continue
        building = original.copy()
        old_vertex, vertex_count = building["vertexRange"]
        old_index, index_count = building["indexRange"]
        vertices = bytearray(mesh[old_vertex * VERTEX_SIZE:(old_vertex + vertex_count) * VERTEX_SIZE])
        instance = bytearray(instances[pos * INSTANCE_SIZE:(pos + 1) * INSTANCE_SIZE])
        ident = len(records) + 1
        new_vertex, new_index = len(new_mesh) // VERTEX_SIZE, len(new_indices) // 4
        building.update(id=ident, sourceSlot=ident, vertexRange=[new_vertex, vertex_count],
                        indexRange=[new_index, index_count])
        if public:
            set_registered_height(building, vertices, instance, resource["origin"][2], matches[building["globalId"]])
        for offset in range(24, len(vertices), VERTEX_SIZE):
            struct.pack_into("<I", vertices, offset, ident)
        struct.pack_into("<I", instance, 52, ident)
        for (index,) in struct.iter_unpack("<I", indices[old_index * 4:(old_index + index_count) * 4]):
            new_indices.extend(struct.pack("<I", index - old_vertex + new_vertex))
        new_mesh.extend(vertices)
        new_instances.extend(instance)
        records.append(building)
    metadata = json_bytes(dict(document, buildings=records,
                               sourceSlots={b["globalId"]: b["id"] for b in records}))
    stem = "overview/" + resource["key"].removeprefix("overview:").replace(":", "-")
    chunk = resource.copy()
    data = {"mesh": new_mesh, "indices": new_indices, "instances": new_instances, "metadata": metadata}
    for role, raw in data.items():
        chunk[role] = save_payload(dataset, f"{stem}-{role}.gz", raw)
    geometry = len(new_mesh) + len(new_indices)
    reserved = geometry * 4 + len(new_instances) + len(metadata) * 4 + len(records) * 512
    transient = reserved + geometry * 2 + len(metadata) * 3 + len(new_instances) * 2
    chunk.update(detailZoom=LEAF_ZOOM, instanceCount=len(records), vertexCount=len(new_mesh) // VERTEX_SIZE,
                 indexCount=len(new_indices) // 4, work=len(new_indices) // 4, cpuBytes=reserved,
                 gpuBytes=geometry, transientBytes=transient + 2 * sum(chunk[role]["compressedByteLength"] for role in data))
    return chunk


def build_datasets(source, destination, matches, source_hash):
    template = read_json(source / "manifest.json")
    provenance = read_json(source / "sources.json")
    if not any(row["sha256"] == source_hash for row in provenance["files"] if row["file"].endswith(".osm.pbf")):
        raise ValueError("The SQLite index and footprint dataset must use the same OSM snapshot")
    wanted_tiles = {match["tile"] for match in matches.values()}
    grouped = {case: defaultdict(list) for case in CASES}
    found = set()
    for path in sorted((source / "nodes").rglob("*.json")):
        page = read_json(path)
        for resource in page["overview"]:
            if resource.get("detailZoom", page["z"]) != LEAF_ZOOM:
                continue
            _, tile, _ = resource["key"].split(":")
            if tile not in wanted_tiles:
                continue
            document = json.loads(load_payload(source, resource["metadata"]))
            ids = {b["globalId"] for b in document["buildings"]} & matches.keys()
            if not ids:
                continue
            if found & ids:
                raise ValueError("A detailed footprint occurs more than once in the sample")
            found.update(ids)
            _, x, y = map(int, tile.split("/"))
            root = f"{ROOT_ZOOM}/{x >> (LEAF_ZOOM - ROOT_ZOOM)}/{y >> (LEAF_ZOOM - ROOT_ZOOM)}"
            data = tuple(load_payload(source, resource[role]) for role in ("mesh", "indices", "instances"))
            for case in CASES:
                grouped[case][root].append(write_subset(destination / case, resource, document, data, matches, case == "height-kogl"))
    if found != matches.keys():
        raise ValueError(f"{len(matches.keys() - found)} matched OSM IDs are missing from the detailed release")
    original_roots = {item["key"]: item for item in template["roots"]}
    for case in CASES:
        dataset = destination / case
        roots = []
        for key, chunks in grouped[case].items():
            stub = original_roots[key].copy()
            z, x, y = map(int, key.split("/"))
            page = dict(formatVersion=2, datasetId=case, buildingRepresentation="footprint-v3",
                        key=key, z=z, x=x, y=y, origin=stub["origin"], bounds=stub["bounds"],
                        overview=chunks, details=[], children=[])
            raw = json_bytes(page)
            write(dataset / stub["url"], raw)
            stub.update(pageBytes=len(raw), pageSha256=sha(raw),
                        estimatedCpuBytes=sum(c["cpuBytes"] for c in chunks),
                        estimatedGpuBytes=sum(c["gpuBytes"] for c in chunks),
                        work=sum(c["work"] for c in chunks),
                        transientBytes=max(c["transientBytes"] for c in chunks))
            roots.append(stub)
        manifest = {key: template[key] for key in ("formatVersion", "buildingRepresentation",
                    "footprintWorkspaceBytes", "bounds", "snapshot", "rootZoom", "leafZoom")}
        manifest.update(datasetId=case, roots=roots, canonicalBuildings=len(matches), detailMinZoom=0,
                        subway=[], sourcesUrl="sources.json", licenseUrl="DATA-LICENSE.txt")
        write(dataset / "manifest.json", json_bytes(manifest))
        write(dataset / "quality.json", json_bytes({"detailedCanonicalBuildings": len(matches), "skipReasons": {}}))
        write(dataset / "sources.json", json_bytes({"footprints": provenance["osm"],
              "height": {"source": "국토교통부 GIS건물통합정보", "url": REGISTER_URL, "license": KOGL_URL,
                         "field": "hg", "mapping": TABLE_URL, "mappingSha256": TABLE_SHA256}
              if case == "height-kogl" else provenance["osm"]}))
        (dataset / "DATA-LICENSE.txt").write_text(
            f"테스트용 외곽선 · © OpenStreetMap contributors · ODbL 1.0\n{OSM_URL}\n"
            "https://opendatacommons.org/licenses/odbl/1-0/\n"
            + (f"높이 · 국토교통부 GIS건물통합정보 · 공공누리 제1유형\n{REGISTER_URL}\n{KOGL_URL}\n"
               f"공개 높이 대조표 · Bumpinto World\n{TABLE_URL}\n"
               if case == "height-kogl" else "높이 · 기존 OpenStreetMap 및 화면 추정 규칙\n"),
            encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--heights", type=Path, required=True, help=f"Pinned public height table ({TABLE_URL})")
    parser.add_argument("--index", type=Path, required=True, help="OSM SQLite index used to build the release")
    parser.add_argument("--site", type=Path, default=ROOT / "out", help="Existing lightweight release")
    parser.add_argument("--output", type=Path, required=True, help="New localhost-only preview folder")
    args = parser.parse_args()
    heights, counts = read_height_table(args.heights)
    matches, source_hash = find_matches(args.index, heights, counts)
    datasets = list((args.site / "data/korea").iterdir())
    if len(datasets) != 1:
        raise ValueError("Expected a single versioned source dataset in the release")
    args.output.mkdir(parents=True, exist_ok=False)
    build_datasets(datasets[0].resolve(), args.output / "data/korea", matches, source_hash)
    for folder in ("beta_3", "pkg", "vendor"):
        shutil.copytree(args.site / folder, args.output / folder)
    for asset in args.site.glob("*.js"):
        shutil.copyfile(asset, args.output / asset.name)
    for filename in ("main.js", "feature-details.js"):
        shutil.copyfile(ROOT / "dist/beta_3" / filename, args.output / "beta_3" / filename)
    with (args.output / "beta_3/deployment.js").open("a", encoding="utf-8") as config:
        config.write('\ndeployment.defaultDataset = "height-kogl";\ndeployment.metro = null;\ndeployment.searchBase = null;\n')
    index = args.output / "beta_3/index.html"
    index.write_text(index.read_text(encoding="utf-8").replace(
        "</body>", '<script type="module" src="./height-preview.js"></script></body>'), encoding="utf-8")
    for name in ("index.html", "height-preview.js"):
        into = args.output if name == "index.html" else args.output / "beta_3"
        shutil.copyfile(ROOT / "scripts/kogl-height-preview" / name, into / name)
    stats = dict(counts, matched=len(matches),
                 osmSources=dict(Counter(v["osmSource"] for v in matches.values())),
                 mappingSha256=TABLE_SHA256, bounds=BOUNDS)
    write(args.output / "comparison.json", json_bytes({"stats": stats, "matches": matches}))
    print(json.dumps(stats, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()

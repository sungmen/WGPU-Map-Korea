"""Build a small index of building and terrain descriptors in a national dataset."""

import gzip
import hashlib
import json
import re


COVERAGE_PATH = "coverage.json.gz"
MIN_LEVEL = 7
MAX_LEVEL = 13
MAX_NODE_BYTES = 4 * 1024 * 1024
NODE_KEY = re.compile(r"(7|8|9|10|11|12|13)/([0-9]{1,4})/([0-9]{1,4})")
LOCAL_NODE_PATH = re.compile(r"nodes/[0-9]+/[0-9]+/[0-9]+\.json")


def coverage_coordinates(key):
    match = NODE_KEY.fullmatch(key)
    if match is None:
        raise ValueError(f"Invalid coverage tile key: {key}")
    z, x, y = (int(part) for part in match.groups())
    if x >= 2 ** z or y >= 2 ** z:
        raise ValueError(f"Coverage tile is outside Web Mercator: {key}")
    return z, x, y


def coverage_records(key, page):
    """Yield coverage for the terrain owner and each attached footprint tile."""
    z, x, y = coverage_coordinates(key)
    overview, details, terrain = page.get("overview", []), page.get("details", []), page.get("terrain")
    if not isinstance(overview, list) or not isinstance(details, list):
        raise ValueError(f"Invalid building coverage descriptors: {key}")
    if terrain is not None and not isinstance(terrain, dict):
        raise ValueError(f"Invalid terrain coverage descriptor: {key}")

    mask = 2 * bool(terrain) | bool(details)
    attached = set()
    for chunk in overview:
        if "detailZoom" not in chunk:
            mask |= 1
            continue
        match = re.fullmatch(r"overview:(.+):[0-9]+", chunk["key"])
        if not match:
            raise ValueError(f"Invalid footprint coverage descriptor: {key}")
        detail_z, detail_x, detail_y = coverage_coordinates(match[1])
        shift = detail_z - z
        if (shift <= 0 or detail_z != chunk["detailZoom"]
                or detail_x >> shift != x or detail_y >> shift != y):
            raise ValueError(f"Footprint coverage is outside its terrain owner: {key}")
        attached.add((detail_z, detail_x, detail_y, 1))
    if mask:
        yield z, x, y, mask
    yield from sorted(attached)


def encode_coverage(manifest, records):
    data = {
        "version": 1,
        "datasetId": manifest["datasetId"],
        "rootZoom": manifest.get("rootZoom", MIN_LEVEL),
        "leafZoom": manifest.get("leafZoom", MAX_LEVEL),
        "tiles": sorted(records),
    }
    raw = json.dumps(data, separators=(",", ":")).encode()
    compressed = gzip.compress(raw, mtime=0)
    descriptor = dict(url=COVERAGE_PATH, byteLength=len(raw), compressedByteLength=len(compressed),
                      sha256=hashlib.sha256(compressed).hexdigest(),
                      uncompressedSha256=hashlib.sha256(raw).hexdigest())
    return descriptor, compressed


def local_coverage(dataset, manifest):
    """Read only verified catalog pages in the local preview allowlist."""
    visited = set()
    pending = list(manifest["roots"])
    records = []
    while pending:
        stub = pending.pop()
        path, key = stub["url"], stub["key"]
        if not LOCAL_NODE_PATH.fullmatch(path) or path != f"nodes/{key}.json" or key in visited:
            raise ValueError(f"Invalid preview coverage page: {path}")
        visited.add(key)
        source = (dataset / path).resolve(strict=True)
        if not source.is_relative_to(dataset / "nodes"):
            raise ValueError(f"Preview coverage page outside nodes: {path}")
        maximum = stub["pageBytes"]
        if type(maximum) is not int or not 0 < maximum <= MAX_NODE_BYTES:
            raise ValueError(f"Invalid preview coverage page size: {path}")
        with source.open("rb") as stream:
            raw = stream.read(maximum + 1)
        if len(raw) != maximum or hashlib.sha256(raw).hexdigest() != stub["pageSha256"]:
            raise ValueError(f"Preview coverage page integrity mismatch: {path}")
        page = json.loads(raw)
        if page["datasetId"] != manifest["datasetId"] or page["key"] != key:
            raise ValueError(f"Preview coverage page does not match manifest: {path}")
        records.extend(coverage_records(key, page))
        pending.extend(page["children"])
    return encode_coverage(manifest, records)

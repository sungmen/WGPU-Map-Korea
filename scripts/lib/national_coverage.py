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


def coverage_record(key, page):
    """Return tile coordinates and a mask, independently of renderer readiness."""
    match = NODE_KEY.fullmatch(key)
    if match is None:
        raise ValueError(f"Invalid coverage tile key: {key}")
    z, x, y = (int(part) for part in match.groups())
    if x >= 2 ** z or y >= 2 ** z:
        raise ValueError(f"Coverage tile is outside Web Mercator: {key}")
    if not isinstance(page.get("overview", []), list) or not isinstance(page.get("details", []), list):
        raise ValueError(f"Invalid building coverage descriptors: {key}")
    if page.get("terrain") is not None and not isinstance(page["terrain"], dict):
        raise ValueError(f"Invalid terrain coverage descriptor: {key}")
    mask = bool(page.get("overview") or page.get("details")) + 2 * bool(page.get("terrain"))
    return (z, x, y, mask) if mask else None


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
        if (record := coverage_record(key, page)) is not None:
            records.append(record)
        pending.extend(page["children"])
    return encode_coverage(manifest, records)

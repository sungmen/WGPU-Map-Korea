"""Search index wire format and validation shared by export and packaging."""

import hashlib
import json
import re
import zlib


SEARCH_INDEX = "search/index.json"
CATALOG_LIMIT = 256 * 1024
SHARD_LIMIT = 4 * 1024 * 1024
COMPRESSED_LIMIT = SHARD_LIMIT + 65536
BUILDING_TYPES = ("building", "address")
PUBLIC_TYPES = (*BUILDING_TYPES, "poi")
SHARED_SEARCH_PATH = "data/search/korea-261009-poi-search-v1"


def read_search_file(root, relative, limit):
    path = (root / relative).resolve(strict=True)
    if not path.is_relative_to(root) or not path.is_file():
        raise ValueError(f"Invalid search file path: {relative}")
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    if len(raw) > limit:
        raise ValueError(f"Search file exceeds its size limit: {relative}")
    return raw


def validate_catalog(raw, source_sha256):
    catalog = json.loads(raw.decode("utf-8"))
    if (not isinstance(catalog, dict) or catalog.keys() != {"version", "sourceSha256", "shards"}
            or catalog["version"] != 1 or catalog["sourceSha256"] != source_sha256
            or not isinstance(source_sha256, str) or not re.fullmatch(r"[0-9a-f]{64}", source_sha256)
            or not isinstance(catalog["shards"], dict) or len(catalog["shards"]) > 512):
        raise ValueError("Invalid search index or OSM snapshot")
    for key, entry in catalog["shards"].items():
        if (not isinstance(entry, dict)
                or entry.keys() != {"url", "byteLength", "compressedByteLength", "sha256", "uncompressedSha256"}
                or not re.fullmatch(r"[01][0-9a-f]{2}", key)
                or not all(isinstance(entry[name], str) and re.fullmatch(r"[0-9a-f]{64}", entry[name])
                           for name in ("sha256", "uncompressedSha256"))
                or entry["url"] != f"search/{key}-{entry['sha256'][:16]}.json.gz"
                or type(entry["byteLength"]) is not int or not 0 < entry["byteLength"] <= SHARD_LIMIT
                or type(entry["compressedByteLength"]) is not int
                or not 0 < entry["compressedByteLength"] <= COMPRESSED_LIMIT):
            raise ValueError("Invalid search shard descriptor")
    return catalog


def validate_records(records, types):
    if not isinstance(records, list):
        raise ValueError("Invalid search shard records")
    for record in records:
        if not isinstance(record, list) or len(record) != 6:
            raise ValueError("Invalid public search record")
        kind, osm_id, name, lng, lat, detail = record
        ids = r"(?:node|way|relation)/[1-9][0-9]*" if kind == "poi" else r"(?:way|relation)/[0-9]+"
        if (kind not in types or not isinstance(osm_id, str) or not re.fullmatch(ids, osm_id)
                or not isinstance(name, str) or not name or not isinstance(detail, str)
                or type(lng) not in (int, float) or not -180 <= lng <= 180
                or type(lat) not in (int, float) or not -90 <= lat <= 90):
            raise ValueError("Invalid public search record")
    return records


def decode_shard(packed, entry, types):
    if len(packed) != entry["compressedByteLength"] or hashlib.sha256(packed).hexdigest() != entry["sha256"]:
        raise ValueError("Search shard integrity mismatch")
    decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
    try:
        raw = decoder.decompress(packed, entry["byteLength"] + 1)
    except zlib.error as error:
        raise ValueError("Search shard gzip integrity mismatch") from error
    if (len(raw) != entry["byteLength"] or not decoder.eof or decoder.unused_data or decoder.unconsumed_tail
            or hashlib.sha256(raw).hexdigest() != entry["uncompressedSha256"]):
        raise ValueError("Search shard uncompressed integrity mismatch")
    return validate_records(json.loads(raw.decode("utf-8")), types)

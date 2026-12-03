"""Build static OSM search shards and merge named POIs into a shared search index."""

import argparse
import gzip
import json
import math
import re
import sqlite3
import tempfile
import unicodedata
from hashlib import sha256
from io import BytesIO
from pathlib import Path

from lib.public_metro import OSM_SHA256
from lib.public_search import (BUILDING_TYPES, CATALOG_LIMIT, SEARCH_INDEX, SHARD_LIMIT, decode_shard,
                               read_search_file, validate_catalog, validate_records)

SEARCH_DIR = "search"
POI_LIMIT = 32 * 1024 * 1024


def json_bytes(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def tokens(value):
    value = unicodedata.normalize("NFKC", value).lower()
    return "".join(character if character.isalnum() else " " for character in value).split()


def bucket(word):
    return f"{(ord(word[0]) * 31 + ord(word[1])) & 511:03x}"


def text(value):
    return " ".join(value.split())[:180] if isinstance(value, str) else ""


def write_atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}-", delete=False) as stream:
        temporary = Path(stream.name)
        try:
            stream.write(data)
            stream.close()
            temporary.chmod(0o644)
            temporary.replace(path)
        finally:
            temporary.unlink(missing_ok=True)


def record_keys(name):
    words = tokens(name)
    whole = "".join(words)
    return {bucket(word) for word in [*words, whole]
            if len(word) >= 2 and (not word.isdecimal() or word == whole)}


def pack_records(key, raw):
    if len(raw) > SHARD_LIMIT:
        raise ValueError(f"Search shard {key} exceeds {SHARD_LIMIT} bytes")
    output = BytesIO()
    with gzip.GzipFile(filename="", fileobj=output, mode="wb", mtime=0) as compressed:
        compressed.write(raw)
    packed = output.getvalue()
    digest = sha256(packed).hexdigest()
    entry = dict(url=f"{SEARCH_DIR}/{key}-{digest[:16]}.json.gz", byteLength=len(raw),
                 compressedByteLength=len(packed), sha256=digest, uncompressedSha256=sha256(raw).hexdigest())
    return entry, packed


def read_records(db):
    rows = db.execute("""
        SELECT b.gid, b.west, b.north, b.east, b.south,
               json_extract(CAST(b.properties AS TEXT), '$.name'),
               json_extract(CAST(o.data AS TEXT), CASE o.kind WHEN 1 THEN '$.Way.tags' ELSE '$.Relation.tags' END)
        FROM buildings b
        JOIN objects o ON o.kind = CASE WHEN substr(b.gid, 1, 4) = 'way/' THEN 1 ELSE 2 END
                      AND o.id = CAST(substr(b.gid, instr(b.gid, '/') + 1) AS INTEGER)
        ORDER BY b.gid
    """)
    for osm_id, west, north, east, south, raw_name, raw_tags in rows:
        tags = json.loads(raw_tags or "{}")
        name = text(raw_name)
        street, number = text(tags.get("addr:street")), text(tags.get("addr:housenumber"))
        address = f"{street} {number}" if street and number else text(tags.get("addr:full"))
        if not name and not address:
            continue
        # V2 stores normalized Web Mercator footprint bounds. Use the same
        # center as the packed footprint metadata to locate the result.
        lng = round((west + east) * 180 - 180, 6)
        lat = round(math.degrees(math.atan(math.sinh(math.pi * (1 - north - south)))), 6)
        if not -180 <= lng <= 180 or not -90 <= lat <= 90:
            raise ValueError(f"Invalid OSM building coordinates: {osm_id}")
        area = " ".join(dict.fromkeys(filter(None, (text(tags.get(f"addr:{key}")) for key in
                                                   ("province", "city", "district", "county", "suburb")))))
        if name:
            yield ["building", osm_id, name, lng, lat, text(" ".join(filter(None, (area, address))))]
        if address:
            yield ["address", osm_id, address, lng, lat, text(area)]


def export_search(index, datasets):
    roots = [root.resolve(strict=True) for root in datasets]
    shards = {}
    count = {"building": 0, "address": 0}
    with sqlite3.connect(index.resolve(strict=True).as_uri() + "?mode=ro", uri=True) as db:
        row = db.execute("SELECT value FROM meta WHERE key = 'source'").fetchone()
        if not row or not re.fullmatch(r"[0-9a-f]{64}", row[0]):
            raise ValueError("The extraction index is missing its OSM snapshot hash")
        source = row[0]
        for root in roots:
            provenance = json.loads((root / "sources.json").read_bytes())
            hashes = [entry["sha256"] for entry in provenance["files"] if entry["file"].endswith(".osm.pbf")]
            if hashes != [source] or not (root / "manifest.json").is_file():
                raise ValueError(f"Dataset does not match the extraction index: {root}")
        for record in read_records(db):
            keys = record_keys(record[2])
            if not keys:
                continue
            count[record[0]] += 1
            encoded = json_bytes(record)
            for key in keys:
                raw = shards.setdefault(key, bytearray(b"["))
                if len(raw) > 1:
                    raw.append(ord(","))
                raw.extend(encoded)
                if len(raw) + 1 > SHARD_LIMIT:
                    raise ValueError(f"Search shard {key} exceeds {SHARD_LIMIT} bytes")

    catalog = {"version": 1, "sourceSha256": source, "shards": {}}
    directories = [root / SEARCH_DIR for root in roots]
    for directory in directories:
        directory.mkdir(exist_ok=True)
    for key, data in sorted(shards.items()):
        data.append(ord("]"))
        entry, packed = pack_records(key, data)
        catalog["shards"][key] = entry
        for directory in directories:
            write_atomic(directory / Path(entry["url"]).name, packed)
    for directory in directories:
        write_atomic(directory / "index.json", json_bytes(catalog) + b"\n")
        print(f"{directory}: {count['building']:,} named buildings, {count['address']:,} addresses, {len(shards)} shards")


def merge_poi_search(base_search, poi_path, output):
    source, output = base_search.resolve(strict=True), output.resolve()
    if output == source or output.is_relative_to(source):
        raise ValueError("Choose a separate output directory for the shared search index")
    catalog = validate_catalog(read_search_file(source, SEARCH_INDEX, CATALOG_LIMIT), OSM_SHA256)
    with poi_path.open("rb") as stream:
        raw = stream.read(POI_LIMIT + 1)
    if len(raw) > POI_LIMIT:
        raise ValueError("POI export exceeds its size limit")
    poi = json.loads(raw.decode("utf-8"))
    if (not isinstance(poi, dict) or poi.keys() != {"version", "sourceSha256", "records"}
            or poi["version"] != 1 or poi["sourceSha256"] != OSM_SHA256):
        raise ValueError("Invalid POI export or OSM snapshot")
    records = validate_records(poi["records"], ("poi",))
    if not records or len({record[1] for record in records}) != len(records):
        raise ValueError("POI export is empty or has duplicate OSM objects")
    additions = {}
    for record in records:
        category = record[5].split(" · ", 1)[0]
        for key in record_keys(record[2]) | record_keys(category):
            additions.setdefault(key, []).append(record)

    (output / SEARCH_DIR).mkdir(parents=True, exist_ok=True)
    shards = catalog["shards"]
    for key in sorted(shards.keys() | additions.keys()):
        existing = []
        if key in shards:
            entry = shards[key]
            packed = read_search_file(source, entry["url"], entry["compressedByteLength"])
            existing = decode_shard(packed, entry, BUILDING_TYPES)
        if key in additions:
            entry, packed = pack_records(key, json_bytes([*existing, *additions[key]]))
        shards[key] = entry
        write_atomic(output / entry["url"], packed)
    write_atomic(output / SEARCH_INDEX, json_bytes(catalog) + b"\n")
    print(f"{output / SEARCH_DIR}: {len(records):,} OSM POIs merged into {len(shards)} search shards")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--index", type=Path, help="V2 extraction index.sqlite")
    mode.add_argument("--base-search", type=Path, help="Dataset root containing an existing search index")
    parser.add_argument("--dataset", type=Path, action="append", help="Matching dataset root for --index")
    parser.add_argument("--poi", type=Path, help="POI JSON from the korea-poi command")
    parser.add_argument("--out", type=Path, help="Separate output directory for --base-search")
    args = parser.parse_args()
    if args.index:
        if not args.dataset or args.poi or args.out:
            parser.error("--index requires --dataset")
        export_search(args.index, args.dataset)
    else:
        if not args.poi or not args.out or args.dataset:
            parser.error("--base-search requires --poi and --out")
        merge_poi_search(args.base_search, args.poi, args.out)


if __name__ == "__main__":
    main()

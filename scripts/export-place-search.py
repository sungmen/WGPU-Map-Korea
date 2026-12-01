"""Build static place search shards from a matching national OSM extraction index."""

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


SEARCH_DIR = "search"
SHARD_LIMIT = 4 * 1024 * 1024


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
            words = tokens(record[2])
            whole = "".join(words)
            keys = {bucket(word) for word in [*words, whole]
                    if len(word) >= 2 and (not word.isdecimal() or word == whole)}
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
        output = BytesIO()
        with gzip.GzipFile(filename="", fileobj=output, mode="wb", mtime=0) as compressed:
            compressed.write(data)
        packed = output.getvalue()
        digest = sha256(packed).hexdigest()
        filename = f"{key}-{digest[:16]}.json.gz"
        catalog["shards"][key] = dict(url=f"{SEARCH_DIR}/{filename}", byteLength=len(data),
                                       compressedByteLength=len(packed), sha256=digest,
                                       uncompressedSha256=sha256(data).hexdigest())
        for directory in directories:
            write_atomic(directory / filename, packed)
    for directory in directories:
        write_atomic(directory / "index.json", json_bytes(catalog) + b"\n")
        print(f"{directory}: {count['building']:,} named buildings, {count['address']:,} addresses, {len(shards)} shards")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--index", type=Path, required=True, help="V2 extraction index.sqlite")
    parser.add_argument("--dataset", type=Path, action="append", required=True, help="Matching dataset root")
    args = parser.parse_args()
    export_search(args.index, args.dataset)


if __name__ == "__main__":
    main()

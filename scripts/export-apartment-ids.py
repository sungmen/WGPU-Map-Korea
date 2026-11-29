"""Export unknown-height apartment IDs from the matching OSM extraction index."""
import argparse
import gzip
import json
import re
import sqlite3
import tempfile
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from stat import S_IMODE


APARTMENT_IDS = "apartment-ids.json.gz"
MAX_APARTMENT_IDS_BYTES = 4 * 1024 * 1024
MAX_SAFE_ID = 2**53 - 1


def verify_dataset(dataset, source):
    provenance = json.loads((dataset / "sources.json").read_bytes())
    pbf_hashes = [record["sha256"] for record in provenance["files"] if record["file"].endswith(".osm.pbf")]
    if pbf_hashes != [source]:
        raise ValueError(f"OSM snapshot differs from the extraction index: {dataset}")
    manifest_bytes = (dataset / "manifest.json").read_bytes()
    manifest = json.loads(manifest_bytes)
    if not isinstance(manifest, dict):
        raise ValueError(f"Invalid national data manifest: {dataset}")
    return manifest, manifest_bytes.startswith(b"{\n")


def read_ids(db):
    ids = {"way": [], "relation": []}
    for kind, osm_id in db.execute("""
        SELECT objects.kind, objects.id
        FROM objects
        JOIN buildings ON buildings.gid =
            (CASE objects.kind WHEN 1 THEN 'way/' ELSE 'relation/' END) || objects.id
        WHERE objects.kind IN (1, 2) AND objects.building = 1
          AND coalesce(json_extract(CAST(objects.data AS TEXT), '$.Way.tags.building'),
                       json_extract(CAST(objects.data AS TEXT), '$.Relation.tags.building')) = 'apartments'
          AND json_extract(CAST(buildings.properties AS TEXT), '$.source') = 'unknown'
        ORDER BY objects.kind, objects.id
    """):
        if not 0 < osm_id <= MAX_SAFE_ID:
            raise ValueError(f"Invalid apartment OSM ID: {osm_id}")
        ids["way" if kind == 1 else "relation"].append(osm_id)
    return ids


def write_atomic(path, data):
    try:
        existing = path.stat()
        if existing.st_size == len(data) and path.read_bytes() == data:
            return
        mode = S_IMODE(existing.st_mode)
    except FileNotFoundError:
        mode = None
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}-", delete=False) as file:
        temporary = Path(file.name)
        try:
            file.write(data)
            file.close()
            if mode is not None:
                temporary.chmod(mode)
            temporary.replace(path)
        finally:
            temporary.unlink(missing_ok=True)


def export_apartment_ids(index, datasets):
    destinations = [path.resolve(strict=True) for path in datasets]
    with sqlite3.connect(index.resolve(strict=True).as_uri() + "?mode=ro", uri=True) as db:
        row = db.execute("SELECT value FROM meta WHERE key = 'source'").fetchone()
        if not row or not re.fullmatch(r"[0-9a-f]{64}", row[0]):
            raise ValueError("The extraction index is missing its OSM snapshot hash")
        manifests = [verify_dataset(dataset, row[0]) for dataset in destinations]
        ids = read_ids(db)
    data = (json.dumps(ids, separators=(",", ":")) + "\n").encode()
    if len(data) > MAX_APARTMENT_IDS_BYTES:
        raise ValueError("Apartment ID list exceeds the uncompressed size limit")
    buffer = BytesIO()
    with gzip.GzipFile(filename="", fileobj=buffer, mode="wb", mtime=0) as stream:
        stream.write(data)
    compressed = buffer.getvalue()
    descriptor = dict(url=APARTMENT_IDS, byteLength=len(data), compressedByteLength=len(compressed),
                      sha256=sha256(compressed).hexdigest(), uncompressedSha256=sha256(data).hexdigest())
    total = sum(len(group) for group in ids.values())
    for dataset, (manifest, indented) in zip(destinations, manifests):
        manifest["apartmentIds"] = descriptor
        settings = {"indent": 2} if indented else {"separators": (",", ":")}
        manifest_bytes = (json.dumps(manifest, ensure_ascii=False, **settings) + "\n").encode()
        write_atomic(dataset / APARTMENT_IDS, compressed)
        write_atomic(dataset / "manifest.json", manifest_bytes)
        print(f"{dataset}: {total:,} apartment IDs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--index", type=Path, required=True, help="V2 extraction index.sqlite")
    parser.add_argument("--dataset", type=Path, action="append", required=True,
                        help="Dataset root with matching sources.json and manifest.json")
    args = parser.parse_args()
    export_apartment_ids(args.index, args.dataset)


if __name__ == "__main__":
    main()

"""Prepare the deployable site and the data actually reachable from its manifest."""
import argparse
import fcntl
import hashlib
import json
import re
import shutil
import subprocess
import tempfile
import zlib
from pathlib import Path
from urllib.parse import urlsplit

from lib.lightweight_refinement import refine_gunpo
from lib.national_coverage import COVERAGE_PATH, MAX_NODE_BYTES, coverage_record, encode_coverage
from lib.public_metro import (GEOFABRIK_URL, ODBL_URL, OSM_COPYRIGHT, OSM_FILE, OSM_SHA256, OSM_SNAPSHOT,
                              MetroPackageError, check_building_osm_snapshot, read_public_metro, stage_public_metro)
from lib.public_search import (BUILDING_TYPES, CATALOG_LIMIT, COMPRESSED_LIMIT, PUBLIC_TYPES, SEARCH_INDEX,
                               SHARED_SEARCH_PATH, decode_shard, read_search_file, validate_catalog)

ROOT = Path(__file__).resolve().parents[1]
LITE_DATASET = "korea-261009-pages-shared-v1"
REFINED_LITE_DATASET = "korea-261009-pages-shared-v2"
FULL_DATASET = "korea-261009-footprint-v3"
MANIFEST_PATH = "manifest.json"
DATA_LICENSE_PATH = "DATA-LICENSE.txt"
FILE_INDEX_PATH = "files.json"
GENERATED_DATA_PATHS = {path.casefold() for path in (COVERAGE_PATH, MANIFEST_PATH, DATA_LICENSE_PATH, FILE_INDEX_PATH)}
APARTMENT_IDS = "apartment-ids.json.gz"
MAX_APARTMENT_IDS_BYTES = 4 * 1024 * 1024
MAX_MANIFEST_BYTES = 256 * 1024
MAX_PAYLOAD_BYTES = 4 * 1024 * 1024
MAX_COMPRESSED_PAYLOAD_BYTES = MAX_PAYLOAD_BYTES + 65536
UNSPECIFIED_SIZE = object()


def default_source(dataset):
    if dataset == FULL_DATASET:
        return ROOT.parent / "data/south-korea/derived/beta_3" / dataset
    return ROOT / ".local-data/pages-size-2026-11-25/site/data/korea" / dataset


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n",
                    encoding="utf-8")


def read_gzip_payload(path, max_bytes):
    # DecompressionStream accepts one gzip member with no trailing bytes.
    decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
    try:
        raw = decoder.decompress(path.read_bytes(), max_bytes + 1)
    except zlib.error as error:
        raise ValueError(f"Dataset gzip integrity mismatch: {path.name}") from error
    if len(raw) > max_bytes:
        raise ValueError(f"Dataset uncompressed integrity mismatch or size limit exceeded: {path.name}")
    if not decoder.eof or decoder.unused_data or decoder.unconsumed_tail:
        raise ValueError(f"Dataset gzip integrity mismatch: {path.name}")
    return raw


def package_search(source, destination, sources_url, save):
    if not (source / SEARCH_INDEX).exists():
        return False
    save(SEARCH_INDEX, max_bytes=CATALOG_LIMIT)
    provenance = json.loads((destination / sources_url).read_bytes())
    hashes = [entry["sha256"] for entry in provenance["files"] if entry["file"].endswith(".osm.pbf")]
    catalog = validate_catalog((destination / SEARCH_INDEX).read_bytes(), hashes[0] if len(hashes) == 1 else None)
    for entry in catalog["shards"].values():
        save(entry["url"], entry["compressedByteLength"], entry["sha256"], COMPRESSED_LIMIT)
        decode_shard((destination / entry["url"]).read_bytes(), entry, BUILDING_TYPES)
    return True


def stage_shared_search(source, site):
    source = source.resolve(strict=True)
    raw = read_search_file(source, SEARCH_INDEX, CATALOG_LIMIT)
    catalog = validate_catalog(raw, OSM_SHA256)
    destination = site / SHARED_SEARCH_PATH
    index = destination / SEARCH_INDEX
    index.parent.mkdir(parents=True)
    types = set()
    for entry in catalog["shards"].values():
        packed = read_search_file(source, entry["url"], entry["compressedByteLength"])
        types.update(record[0] for record in decode_shard(packed, entry, PUBLIC_TYPES))
        (destination / entry["url"]).write_bytes(packed)
    if types != set(PUBLIC_TYPES):
        raise ValueError("Shared search must include building names, addresses and OSM points of interest")
    index.write_bytes(raw)
    (destination / DATA_LICENSE_PATH).write_text(
        "대한민국 OSM 장소 검색 데이터\n\n"
        "© OpenStreetMap contributors. 원자료 제공 Geofabrik. 가공 검색 데이터는 ODbL 1.0으로 제공합니다.\n"
        f"{OSM_COPYRIGHT}\n{ODBL_URL}\n{GEOFABRIK_URL}\n\n"
        f"원본 추출본: {OSM_FILE} ({OSM_SNAPSHOT})\n"
        f"원본 SHA-256: {OSM_SHA256}\n\n"
        f"{SEARCH_INDEX}에 전체 검색 파일의 상대 경로, 크기, SHA-256이 있습니다.\n"
        "건물명, 주소, 관심 장소와 좌표는 해당 OSM 스냅샷에 등록된 범위에서 제공합니다.\n",
        encoding="utf-8",
    )
    return f"../{SHARED_SEARCH_PATH}/"


def package_data(source, data_root, expected_dataset, *, with_public_metro=False, with_shared_search=False,
                 refinement_source=None):
    source = source.resolve(strict=True)
    with (source / MANIFEST_PATH).open("rb") as stream:
        raw_manifest = stream.read(MAX_MANIFEST_BYTES + 1)
    if len(raw_manifest) > MAX_MANIFEST_BYTES:
        raise ValueError("Dataset manifest exceeds its size limit")
    manifest = json.loads(raw_manifest)
    dataset = manifest["datasetId"]
    if dataset not in (LITE_DATASET, REFINED_LITE_DATASET, FULL_DATASET) or not manifest["roots"]:
        raise ValueError("Expected a supported national footprint manifest with roots")
    if expected_dataset is not None and dataset != expected_dataset:
        raise ValueError(f"Expected dataset {expected_dataset}, found {dataset}")
    refined_pages, refined_assets = {}, {}
    building_ids = None
    if refinement_source is not None:
        if dataset != LITE_DATASET:
            raise ValueError(f"Gunpo refinement expects the lightweight base dataset {LITE_DATASET}")
        refinement_source = refinement_source.resolve(strict=True)
        refined_pages, refined_assets = refine_gunpo(source, refinement_source, manifest, FULL_DATASET, REFINED_LITE_DATASET)
        dataset = manifest["datasetId"]
        building_ids = set()
    destination = data_root / dataset
    destination.mkdir(parents=True)
    files = {}
    verified_payloads = {}

    def descriptors(obj):
        if isinstance(obj, list):
            for item in obj:
                yield from descriptors(item)
        elif isinstance(obj, dict):
            if "url" in obj:
                yield obj
            else:
                for value in obj.values():
                    yield from descriptors(value)

    # A public node may not alias a subway file, including old catalogs outside subway/.
    subway_paths = {entry["url"].lower() for entry in descriptors(manifest.get("subway", []))}
    stations = manifest.pop("subwayStationsUrl", None)
    if stations:
        subway_paths.add(stations.lower())
    manifest["subway"] = []

    def is_subway_path(path):
        path = path.lower()
        return path in subway_paths or "subway" in path.split("/")

    def save(path, size=UNSPECIFIED_SIZE, digest=None, max_bytes=None):
        parts = path.split("/")
        if not re.fullmatch(r"[A-Za-z0-9_./-]+", path) or any(part in ("", ".", "..") for part in parts):
            raise ValueError(f"Invalid dataset path: {path}")
        if parts[0].casefold() in GENERATED_DATA_PATHS:
            raise ValueError(f"Dataset path conflicts with generated metadata: {path}")
        if is_subway_path(path):
            raise ValueError(f"Subway data cannot be packaged: {path}")
        has_size = size is not UNSPECIFIED_SIZE
        if has_size and (type(size) is not int or size < 1 or (max_bytes is not None and size > max_bytes)):
            raise ValueError(f"Invalid dataset file size: {path}")
        if has_size and (not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest)):
            raise ValueError(f"Invalid dataset file hash: {path}")
        limit = size if has_size else max_bytes
        if path not in files:
            raw = refined_pages.get(path)
            if raw is None:
                source_root, source_path = source, path
                if path in refined_assets:
                    source_root, source_path = refinement_source, refined_assets[path]
                    if (source / path).exists():
                        raise ValueError(f"Refinement asset conflicts with the base dataset: {path}")
                src = (source_root / source_path).resolve(strict=True)
                if not src.is_relative_to(source_root):
                    raise ValueError(f"File outside dataset: {path}")
                if is_subway_path(src.relative_to(source_root).as_posix()):
                    raise ValueError(f"Subway data cannot be packaged: {path}")
                if limit is not None and src.stat().st_size > limit:
                    raise ValueError(f"Dataset integrity mismatch or size limit exceeded: {path}")
                with src.open("rb") as stream:
                    raw = stream.read() if limit is None else stream.read(limit + 1)
            if limit is not None and len(raw) > limit:
                raise ValueError(f"Dataset integrity mismatch or size limit exceeded: {path}")
            files[path] = dict(url=path, byteLength=len(raw), sha256=hashlib.sha256(raw).hexdigest())
            target = destination / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(raw)
        record = files[path]
        if ((max_bytes is not None and record["byteLength"] > max_bytes) or
                (has_size and (record["byteLength"] != size or record["sha256"] != digest))):
            raise ValueError(f"Dataset integrity mismatch: {path}")

    def save_payload(entry, count_buildings=False):
        path, raw_size, raw_digest = entry["url"], entry["byteLength"], entry["uncompressedSha256"]
        if (type(raw_size) is not int or not 0 < raw_size <= MAX_PAYLOAD_BYTES or
                not isinstance(raw_digest, str) or not re.fullmatch(r"[0-9a-f]{64}", raw_digest)):
            raise ValueError(f"Invalid uncompressed payload descriptor: {path}")
        save(path, entry["compressedByteLength"], entry["sha256"], MAX_COMPRESSED_PAYLOAD_BYTES)
        signature = (raw_size, raw_digest)
        if path in verified_payloads:
            if verified_payloads[path] != signature:
                raise ValueError(f"Dataset uncompressed integrity mismatch: {path}")
            return
        raw = read_gzip_payload(destination / path, raw_size)
        if len(raw) != raw_size or hashlib.sha256(raw).hexdigest() != raw_digest:
            raise ValueError(f"Dataset uncompressed integrity mismatch: {path}")
        if count_buildings:
            building_ids.update(building["globalId"] for building in json.loads(raw)["buildings"])
        verified_payloads[path] = signature

    sources_url = manifest["sourcesUrl"]
    verify_sources = with_public_metro or with_shared_search
    save(sources_url, max_bytes=MAX_MANIFEST_BYTES if verify_sources else None)
    if verify_sources:
        check_building_osm_snapshot(destination / sources_url, "public search" if with_shared_search else "public metro")

    nodes = list(manifest["roots"])
    visited = set()
    coverage = []
    while nodes:
        node = nodes.pop()
        key = node["key"]
        if key in visited:
            raise ValueError(f"Duplicate node key: {key}")
        visited.add(key)
        path = node["url"]
        save(path, node["pageBytes"], node["pageSha256"], MAX_NODE_BYTES)
        page = json.loads((destination / path).read_bytes())
        if page["datasetId"] != dataset or page["key"] != key:
            raise ValueError(f"Node {key} does not match manifest: {path}")
        nodes.extend(page.pop("children"))
        metadata = {chunk["metadata"]["url"] for chunk in page.get("overview", [])} if building_ids is not None else ()
        for entry in descriptors(page):
            save_payload(entry, count_buildings=entry["url"] in metadata)
        if (record := coverage_record(key, page)) is not None:
            coverage.append(record)

    manifest["coverage"], coverage_bytes = encode_coverage(manifest, coverage)
    (destination / COVERAGE_PATH).write_bytes(coverage_bytes)
    files[COVERAGE_PATH] = dict(url=COVERAGE_PATH, byteLength=len(coverage_bytes),
                                sha256=manifest["coverage"]["sha256"])

    if dataset == FULL_DATASET or "qualityUrl" in manifest:
        save(manifest["qualityUrl"])
    manifest.pop("searchIndexUrl", None)
    if not with_shared_search and package_search(source, destination, sources_url, save):
        manifest["searchIndexUrl"] = SEARCH_INDEX

    manifest.pop("apartmentIds", None)
    if (source / APARTMENT_IDS).exists():
        save(APARTMENT_IDS, max_bytes=MAX_APARTMENT_IDS_BYTES + 65536)
        apartment_ids = read_gzip_payload(destination / APARTMENT_IDS, MAX_APARTMENT_IDS_BYTES)
        if not 0 < len(apartment_ids) <= MAX_APARTMENT_IDS_BYTES:
            raise ValueError("Apartment ID data exceeds its size limit or is empty")
        groups = json.loads(apartment_ids)
        if not isinstance(groups, dict) or groups.keys() != {"way", "relation"}:
            raise ValueError("Invalid apartment ID groups")
        for ids in groups.values():
            if (not isinstance(ids, list) or any(type(i) is not int or not 0 < i < 2**53 for i in ids)
                    or any(a >= b for a, b in zip(ids, ids[1:]))):
                raise ValueError("Apartment IDs must be sorted unique positive integers")
        entry = files[APARTMENT_IDS]
        manifest["apartmentIds"] = dict(url=APARTMENT_IDS, byteLength=len(apartment_ids),
                                        compressedByteLength=entry["byteLength"], sha256=entry["sha256"],
                                        uncompressedSha256=hashlib.sha256(apartment_ids).hexdigest())

    manifest.update(licenseUrl=DATA_LICENSE_PATH, filesUrl=FILE_INDEX_PATH)
    if building_ids is not None:
        manifest["canonicalBuildings"] = len(building_ids)
        extra_bytes = sum(files[path]["byteLength"] for path in refined_assets)
        print(f"Gunpo refinement: {len(refined_assets):,} payloads, {extra_bytes:,} indexed bytes")
    write_json(destination / MANIFEST_PATH, manifest)
    shutil.copyfile(ROOT / "dist/beta_3" / DATA_LICENSE_PATH, destination / DATA_LICENSE_PATH)
    for path in (MANIFEST_PATH, DATA_LICENSE_PATH):
        raw = (destination / path).read_bytes()
        if path == MANIFEST_PATH and len(raw) > MAX_MANIFEST_BYTES:
            raise ValueError("Packaged dataset manifest exceeds its size limit")
        files[path] = dict(url=path, byteLength=len(raw), sha256=hashlib.sha256(raw).hexdigest())
    write_json(destination / FILE_INDEX_PATH, dict(datasetId=dataset, licenseUrl=DATA_LICENSE_PATH,
                                                    files=[files[k] for k in sorted(files)]))
    print(f"{len(visited):,} nodes, {len(files):,} indexed files, "
          f"{sum(f['byteLength'] for f in files.values()):,} indexed bytes")
    return dataset


def https_directory(value):
    if any(char.isspace() or char in "\\?#" for char in value):
        return False
    try:
        url = urlsplit(value)
        return (url.scheme == "https" and url.hostname and url.username is None and url.password is None
                and (url.port is None or url.port > 0) and url.path.endswith("/"))
    except ValueError:
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__, fromfile_prefix_chars="@",
                                     epilog="Reuse release options with @OPTIONS_FILE (one argument per line).")
    parser.add_argument("--source", type=Path, help="Directory containing a supported dataset manifest")
    parser.add_argument("--full", action="store_true", help="Use the nationwide detailed dataset")
    parser.add_argument("--refinement-source", type=Path,
                        help="Same-snapshot footprint dataset supplying Gunpo detail for the lightweight release")
    parser.add_argument("--data-base", help="HTTPS parent directory for versioned datasets on a separate host")
    parser.add_argument("--site-only", action="store_true",
                        help="Package only the web app for an already hosted dataset")
    parser.add_argument("--dataset", choices=(LITE_DATASET, REFINED_LITE_DATASET, FULL_DATASET),
                        help="Select an existing hosted dataset version for --site-only")
    parser.add_argument("--metro", type=Path, help="Verified 2026-10-09 OSM metro GeoJSON to include in the site")
    parser.add_argument("--search-source", type=Path, help="Directory containing the merged OSM search index")
    parser.add_argument("--routing-url", help="HTTPS directory URL for the routing API")
    args = parser.parse_args()
    if args.site_only and not args.data_base:
        parser.error("--site-only requires --data-base")
    if args.dataset and (not args.site_only or args.full):
        parser.error("--dataset can only be used with --site-only, without --full")
    if args.refinement_source and (args.site_only or args.full):
        parser.error("--refinement-source is for lightweight data packaging")
    for option, value in (("--data-base", args.data_base), ("--routing-url", args.routing_url)):
        if value is not None and not https_directory(value):
            parser.error(f"{option} requires an HTTPS directory URL ending in / without credentials, query or fragment")
    dataset = FULL_DATASET if args.full else LITE_DATASET
    source = args.source or default_source(dataset)
    refinement_source = args.refinement_source
    if args.site_only:
        dataset = args.dataset or (FULL_DATASET if args.full else REFINED_LITE_DATASET)
    elif not args.full and args.source is None:
        refinement_source = refinement_source or default_source(FULL_DATASET)
    if not args.site_only and not (source / MANIFEST_PATH).is_file():
        parser.error(f"Dataset manifest missing: {source / MANIFEST_PATH}. Use --source to select the data directory.")
    try:
        metro = read_public_metro(args.metro) if args.metro is not None else None
    except MetroPackageError as error:
        parser.error(str(error))
    with tempfile.TemporaryDirectory(prefix=".national-package-", dir=ROOT) as tmp:
        staged = Path(tmp) / "next"
        site = staged / "site"
        dist = ROOT.resolve() / "dist"
        tracked = subprocess.check_output(["git", "ls-files", "-z", "--", "dist"], cwd=ROOT)
        for name in tracked.decode().split("\0"):
            if name:
                asset = ROOT / name
                if asset.is_symlink() or not asset.resolve(strict=True).is_relative_to(dist):
                    raise ValueError(f"Invalid site asset: {name}")
                target = site / Path(name).relative_to("dist")
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(asset, target)
        outputs = [(site, ROOT / "out")]
        search_base = None
        if args.search_source is not None:
            try:
                search_base = stage_shared_search(args.search_source, site)
            except (OSError, ValueError) as error:
                parser.error(str(error))
        if not args.site_only:
            data_root = (staged if args.data_base else site) / "data/korea"
            expected_dataset = dataset if args.full or args.source is None else None
            try:
                dataset = package_data(source, data_root, expected_dataset, with_public_metro=metro is not None,
                                       with_shared_search=search_base is not None, refinement_source=refinement_source)
            except MetroPackageError as error:
                parser.error(str(error))
            if args.data_base:
                outputs.insert(0, (data_root, ROOT / "release-data"))
        metro_config = stage_public_metro(site, metro) if metro is not None else None
        with (site / "beta_3/deployment.js").open("a", encoding="utf-8") as config:
            config.write(f"\ndeployment.defaultDataset = {json.dumps(dataset)};\n")
            config.write("deployment.subway = false;\n")
            config.write(f"deployment.metro = {json.dumps(metro_config)};\n")
            config.write(f"deployment.searchBase = {json.dumps(search_base)};\n")
            config.write(f"deployment.routingUrl = {json.dumps(args.routing_url)};\n")
            if args.data_base:
                config.write(f"deployment.dataBase = {json.dumps(args.data_base)};\n")
        (site / ".nojekyll").touch()
        installed, backups = [], []
        # Serialize the short rename sequence. Readers only see validated directories.
        with (ROOT / ".national-package.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            try:
                for prepared, target in outputs:
                    if target.exists():
                        backup = Path(tmp) / ("previous-" + target.name)
                        # Keep rollback information even if interrupted just after rename.
                        backups.append((backup, target))
                        target.rename(backup)
                    installed.append((target, prepared))
                    prepared.rename(target)
            except (OSError, KeyboardInterrupt):
                for current, original in reversed(installed):
                    if not original.exists():
                        current.rename(original)
                for backup, target in reversed(backups):
                    if backup.exists():
                        backup.rename(target)
                raise
    print(f"Site ready in out/ ({dataset})")
    if args.data_base and not args.site_only:
        print(f"Upload release-data/{dataset}/ to {args.data_base}{dataset}/")


if __name__ == "__main__":
    main()

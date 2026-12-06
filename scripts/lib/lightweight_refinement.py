"""Refine Gunpo in the lightweight release using the same OSM footprint snapshot."""

import hashlib
import json
import math
import re

from lib.national_coverage import MAX_NODE_BYTES, NODE_KEY
from lib.public_metro import check_building_osm_snapshot


GUNPO_PARENT = "12/3492/1589"
ASSET_PREFIX = "refinement/gunpo/"
MANIFEST_LIMIT = 256 * 1024


def read_local(root, path, limit):
    full = (root / path).resolve(strict=True)
    if not full.is_relative_to(root):
        raise ValueError(f"Refinement source file is outside its dataset: {path}")
    with full.open("rb") as stream:
        raw = stream.read(limit + 1)
    if not raw or len(raw) > limit:
        raise ValueError(f"Invalid refinement source file size: {path}")
    return raw


def page_data(root, stub, dataset):
    key, path, size = stub["key"], stub["url"], stub["pageBytes"]
    if not NODE_KEY.fullmatch(key) or path != f"nodes/{key}.json" or type(size) is not int or not 0 < size <= MAX_NODE_BYTES:
        raise ValueError(f"Invalid refinement page descriptor: {path}")
    raw = read_local(root, path, size)
    if len(raw) != size or hashlib.sha256(raw).hexdigest() != stub["pageSha256"]:
        raise ValueError(f"Refinement page integrity mismatch: {path}")
    page = json.loads(raw)
    if page["datasetId"] != dataset or page["key"] != key or page.get("buildingRepresentation") != "footprint-v3":
        raise ValueError(f"Refinement page does not match its dataset: {path}")
    return page


def parent_page(root, manifest):
    z, x, y = map(int, GUNPO_PARENT.split("/"))
    stubs = manifest["roots"]
    for level in range(manifest["rootZoom"], z + 1):
        shift = z - level
        key = f"{level}/{x >> shift}/{y >> shift}"
        stub = next((entry for entry in stubs if entry["key"] == key), None)
        if stub is None:
            raise ValueError(f"Refinement input is missing {key}")
        page = page_data(root, stub, manifest["datasetId"])
        stubs = page["children"]
    return page


def replace_asset_paths(value, assets):
    if isinstance(value, list):
        for item in value:
            replace_asset_paths(item, assets)
    elif isinstance(value, dict):
        if "url" in value:
            old = value["url"]
            if not re.fullmatch(r"(?:terrain|overview)/[0-9]+/[0-9]+/[0-9]+[A-Za-z0-9_.-]*\.gz", old):
                raise ValueError(f"Invalid refinement payload path: {old}")
            value["url"] = ASSET_PREFIX + old
            assets[value["url"]] = old
        else:
            for item in value.values():
                replace_asset_paths(item, assets)


def refine_gunpo(source, donor, manifest, donor_id, output_id):
    donor_manifest = json.loads(read_local(donor, "manifest.json", MANIFEST_LIMIT))
    if (manifest.get("buildingRepresentation") != "footprint-v3" or donor_manifest.get("datasetId") != donor_id
            or donor_manifest.get("buildingRepresentation") != "footprint-v3"
            or any(dataset.get("rootZoom") != 7 or dataset.get("leafZoom") != 13 for dataset in (manifest, donor_manifest))):
        raise ValueError("Expected matching lightweight and detailed footprint datasets for Gunpo")

    provenance = [read_local(root, dataset["sourcesUrl"], MANIFEST_LIMIT)
                  for root, dataset in ((source, manifest), (donor, donor_manifest))]
    if provenance[0] != provenance[1]:
        raise ValueError("Gunpo refinement inputs must have matching source snapshots")
    check_building_osm_snapshot(source / manifest["sourcesUrl"], "Gunpo refinement")
    detail = parent_page(donor, donor_manifest)
    required = {f"13/{x}/{y}" for x in (6984, 6985) for y in (3178, 3179)}
    if {stub["key"] for stub in detail["children"]} != required or len(detail["children"]) != len(required):
        raise ValueError("Gunpo refinement must contain all four sibling tiles")

    pages = {}
    assets = {}
    refined = False

    def rebuild(stub, detail_leaf=False):
        nonlocal refined
        root, dataset = (donor, donor_id) if detail_leaf else (source, manifest["datasetId"])
        page = page_data(root, stub, dataset)
        path = stub["url"]
        if path in pages:
            raise ValueError(f"Duplicate refinement page: {path}")
        pages[path] = None
        if detail_leaf:
            if page["children"]:
                raise ValueError(f"Expected a leaf refinement tile: {path}")
            for field in ("terrain", "overview", "details"):
                replace_asset_paths(page[field], assets)
        elif page["key"] == GUNPO_PARENT:
            if page["children"] or any(page[field] != detail[field] for field in ("origin", "bounds")):
                raise ValueError("Gunpo refinement does not match the lightweight parent tile")
            page["children"] = [rebuild(child, detail_leaf=True) for child in detail["children"]]
            refined = True
        else:
            page["children"] = [rebuild(child) for child in page["children"]]
        page["datasetId"] = output_id
        raw = json.dumps(page, ensure_ascii=False, separators=(",", ":")).encode()
        pages[path] = raw
        return dict(stub, pageBytes=len(raw), pageSha256=hashlib.sha256(raw).hexdigest())

    manifest["roots"] = [rebuild(stub) for stub in manifest["roots"]]
    if not refined:
        raise ValueError("Gunpo is missing from the lightweight dataset")
    manifest["derivedFromDatasetId"] = manifest["datasetId"]
    manifest["datasetId"] = output_id
    west, north, east, south = detail["bounds"]

    def latitude(y):
        return math.degrees(math.atan(math.sinh(math.pi * (1 - 2 * y))))

    coverage = manifest.setdefault("previewCoverage", {})
    coverage.setdefault("regions", {})["군포 금정"] = [west * 360 - 180, latitude(south), east * 360 - 180, latitude(north)]
    return pages, assets

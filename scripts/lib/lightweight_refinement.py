"""Add same-snapshot footprint detail to the lightweight quadtree."""

import hashlib
import json
import math
import re

from lib.national_coverage import MAX_NODE_BYTES, NODE_KEY
from lib.public_metro import check_building_osm_snapshot


GUNPO_PARENT = "12/3492/1589"
GUNPO_PREFIX = "refinement/gunpo/"
FOOTPRINT_PREFIX = "refinement/nationwide/"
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
    position = NODE_KEY.fullmatch(key)
    if (not position or path != f"nodes/{key}.json" or type(size) is not int
            or not 0 < size <= MAX_NODE_BYTES):
        raise ValueError(f"Invalid refinement page descriptor: {path}")
    z, x, y = map(int, position.groups())
    scale = 2 ** z
    if max(x, y) >= scale:
        raise ValueError(f"Invalid refinement tile: {key}")
    raw = read_local(root, path, size)
    if len(raw) != size or hashlib.sha256(raw).hexdigest() != stub["pageSha256"]:
        raise ValueError(f"Refinement page integrity mismatch: {path}")
    page = json.loads(raw)
    bounds = [x / scale, y / scale, (x + 1) / scale, (y + 1) / scale]
    origin = [bounds[0], 0, bounds[1]]
    if (page["datasetId"] != dataset or page["key"] != key or page.get("buildingRepresentation") != "footprint-v3"
            or any(record["origin"] != origin or record["bounds"] != bounds for record in (page, stub))):
        raise ValueError(f"Refinement page does not match its dataset: {path}")
    return page


def child_stubs(page):
    children = page["children"]
    if not children:
        return {}
    z, x, y = map(int, page["key"].split("/"))
    expected = {f"{z+1}/{2*x+dx}/{2*y+dy}" for dx in range(2) for dy in range(2)}
    by_key = {child["key"]: child for child in children}
    if len(children) != len(by_key) or not by_key.keys() <= expected:
        raise ValueError(f"Invalid refinement children for {page['key']}")
    return by_key


def replace_asset_paths(value, assets, prefix):
    if isinstance(value, list):
        for item in value:
            replace_asset_paths(item, assets, prefix)
    elif isinstance(value, dict):
        if "url" in value:
            old = value["url"]
            if not re.fullmatch(r"(?:terrain|overview)/[0-9]+/[0-9]+/[0-9]+[A-Za-z0-9_.-]*\.gz", old):
                raise ValueError(f"Invalid refinement payload path: {old}")
            value["url"] = prefix + old
            assets[value["url"]] = old
        else:
            for item in value.values():
                replace_asset_paths(item, assets, prefix)


def attach_footprints(page, detail, leaves, assets, compact_metadata):
    """Keep the terrain owner and use each detailed chunk's own origin and bounds."""
    for leaf in leaves(detail):
        for chunk in leaf["overview"]:
            if not re.fullmatch(r"overview:" + leaf["key"] + r":[0-9]+", chunk["key"]):
                raise ValueError(f"Invalid refinement footprint key: {chunk['key']}")
            replace_asset_paths(chunk, assets, FOOTPRINT_PREFIX)
            chunk["detailZoom"] = 13
            metadata = chunk["metadata"]
            path = metadata["url"]
            chunk["metadata"] = compact_metadata(assets[path], metadata, chunk["instanceCount"])
            # The rewritten gzip is in the package's staging directory.
            assets[path] = None
            page["overview"].append(chunk)


def refine_lightweight(source, donor, manifest, donor_id, output_id, compact_metadata, *, restore_gunpo):
    donor_manifest = json.loads(read_local(donor, "manifest.json", MANIFEST_LIMIT))
    if (manifest.get("buildingRepresentation") != "footprint-v3" or donor_manifest.get("datasetId") != donor_id
            or donor_manifest.get("buildingRepresentation") != "footprint-v3"
            or any(dataset.get("rootZoom") != 7 or dataset.get("leafZoom") != 13 for dataset in (manifest, donor_manifest))):
        raise ValueError("Expected matching lightweight and detailed footprint datasets")

    provenance = [read_local(root, dataset["sourcesUrl"], MANIFEST_LIMIT)
                  for root, dataset in ((source, manifest), (donor, donor_manifest))]
    if provenance[0] != provenance[1]:
        raise ValueError("Refinement inputs must have matching source snapshots")
    check_building_osm_snapshot(source / manifest["sourcesUrl"], "lightweight refinement")

    pages = {}
    assets = {}
    source_id = manifest["datasetId"]
    donor_roots = {stub["key"]: stub for stub in donor_manifest["roots"]}
    if (len(donor_roots) != len(donor_manifest["roots"])
            or set(donor_roots) != {stub["key"] for stub in manifest["roots"]}):
        raise ValueError("Refinement inputs must cover the same dataset roots")

    def leaves(page):
        if page["key"].startswith("13/"):
            if page["children"]:
                raise ValueError(f"Unexpected children at detailed leaf {page['key']}")
            yield page
        else:
            for child in child_stubs(page).values():
                yield from leaves(page_data(donor, child, donor_id))

    def rebuild(stub, detail_stub, use_donor=False):
        detail = page_data(donor, detail_stub, donor_id)
        page = detail if use_donor else page_data(source, stub, source_id)
        path = stub["url"]
        if path in pages:
            raise ValueError(f"Duplicate refinement page: {path}")
        pages[path] = None
        if use_donor:
            if page["children"]:
                raise ValueError(f"Expected a leaf refinement tile: {path}")
            for field in ("terrain", "overview", "details"):
                replace_asset_paths(page[field], assets, GUNPO_PREFIX)
        elif page["children"]:
            donor_children = child_stubs(detail)
            children = child_stubs(page)
            if not children.keys() <= donor_children.keys():
                raise ValueError(f"Refinement input is missing a detailed branch for {page['key']}")
            page["children"] = [rebuild(child, donor_children[key]) for key, child in children.items()]
        elif restore_gunpo and page["key"] == GUNPO_PARENT:
            # Keep the higher-resolution terrain used in the previous release.
            if len(child_stubs(detail)) != 4:
                raise ValueError("Gunpo terrain refinement must contain all four sibling tiles")
            page["children"] = [rebuild(child, child, use_donor=True) for child in detail["children"]]
            west, north, east, south = detail["bounds"]

            def latitude(y):
                return math.degrees(math.atan(math.sinh(math.pi * (1 - 2 * y))))

            manifest.setdefault("previewCoverage", {}).setdefault("regions", {})["군포 금정"] = [
                west * 360 - 180, latitude(south), east * 360 - 180, latitude(north)]
        elif not page["key"].startswith("13/"):
            attach_footprints(page, detail, leaves, assets, compact_metadata)
        page["datasetId"] = output_id
        raw = json.dumps(page, ensure_ascii=False, separators=(",", ":")).encode()
        if len(raw) > MAX_NODE_BYTES:
            raise ValueError(f"Refinement output exceeds the node size limit: {path}")
        pages[path] = raw
        return dict(stub, pageBytes=len(raw), pageSha256=hashlib.sha256(raw).hexdigest())

    manifest["roots"] = [rebuild(stub, donor_roots[stub["key"]]) for stub in manifest["roots"]]
    manifest["derivedFromDatasetId"] = source_id
    manifest["datasetId"] = output_id
    return pages, assets, donor_manifest["canonicalBuildings"]

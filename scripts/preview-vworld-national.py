"""Build an isolated lightweight release with matched VWorld building heights."""

import argparse
from collections import Counter
import json
import math
from pathlib import Path
import shutil
import tempfile

from lib.building_height_payloads import (INSTANCE_SIZE, VERTEX_SIZE, json_bytes, load_payload,
                                         read_json, save_payload, set_registered_height, sha, write)

MAX_SITE_BYTES = 950_000_000
KOGL_URL = "https://www.data.go.kr/data/15083092/fileData.do"
ROOT = Path(__file__).resolve().parents[1]


def update_chunk(dataset, chunk, heights, counts):
    metadata = json.loads(load_payload(dataset, chunk["metadata"]))
    matches = [(i, building) for i, building in enumerate(metadata["buildings"])
               if building["globalId"] in heights]
    if not matches:
        return ()
    mesh = bytearray(load_payload(dataset, chunk["mesh"]))
    instances = bytearray(load_payload(dataset, chunk["instances"]))
    for i, building in matches:
        gid = building["globalId"]
        start, count = building["vertexRange"]
        start *= VERTEX_SIZE
        end = start + count * VERTEX_SIZE
        pos = i * INSTANCE_SIZE
        vertices = mesh[start:end]
        instance = instances[pos:pos + INSTANCE_SIZE]
        set_registered_height(building, vertices, instance, chunk["origin"][2], heights[gid])
        mesh[start:end] = vertices
        instances[pos:pos + INSTANCE_SIZE] = instance
        counts[gid] += 1
    old_metadata = chunk["metadata"]["byteLength"]
    old_compressed = sum(chunk[key]["compressedByteLength"] for key in ("mesh", "instances", "metadata"))
    for key, data in (("mesh", mesh), ("instances", instances), ("metadata", json_bytes(metadata))):
        chunk[key] = save_payload(dataset, chunk[key]["url"], data)
    added_metadata = max(0, chunk["metadata"]["byteLength"] - old_metadata)
    compressed = sum(chunk[key]["compressedByteLength"] for key in ("mesh", "instances", "metadata"))
    chunk["cpuBytes"] += 4 * added_metadata
    chunk["transientBytes"] += 7 * added_metadata + 2 * max(0, compressed - old_compressed)
    if chunk["transientBytes"] > 32 * 1024**2:
        raise ValueError(f"Height substitution exceeds the chunk decode budget: {chunk['key']}")
    return [chunk[key] for key in ("mesh", "instances", "metadata")]


def build(site, match_document):
    dataset, = (site / "data/korea").iterdir()
    manifest = read_json(dataset / "manifest.json")
    provenance = read_json(dataset / "sources.json")
    if manifest["buildingRepresentation"] != "footprint-v3":
        raise ValueError("Expected a packaged footprint-v3 site")
    if not any(record["file"].endswith(".osm.pbf") and record["sha256"] == match_document["osmSourceSha256"]
               for record in provenance["files"]):
        raise ValueError("Match report and published footprint source differ")
    heights = match_document["matches"]
    if not heights or any(type(row["height"]) not in (float, int) or not math.isfinite(row["height"])
                          or not row["height"] > 0 for row in heights.values()):
        raise ValueError("Expected positive registered heights")

    # Node pages include their children's hashes. Rewrite from leaves to roots.
    paths = sorted((dataset / "nodes").rglob("*.json"),
                   key=lambda path: int(path.relative_to(dataset).parts[1]), reverse=True)
    snapshots, changes, counts = {}, {}, Counter()
    for path in paths:
        page = read_json(path)
        dirty = False
        for chunk in page["overview"]:
            for entry in update_chunk(dataset, chunk, heights, counts):
                changes[entry["url"]] = entry["compressedByteLength"], entry["sha256"]
                dirty = True
        for child in page["children"]:
            updated = snapshots.get(child["key"])
            if updated is not None:
                child.update(updated)
                dirty = True
        if dirty:
            raw = json_bytes(page)
            if len(raw) > 4 * 1024**2:
                raise ValueError(f"Updated node page exceeds its size limit: {page['key']}")
            write(path, raw)
            digest = sha(raw)
            changes[path.relative_to(dataset).as_posix()] = len(raw), digest
            resources = [*page["overview"], *([page["terrain"]] if page.get("terrain") else [])]
            snapshots[page["key"]] = {
                "pageBytes": len(raw), "pageSha256": digest,
                "estimatedCpuBytes": sum(row["cpuBytes"] for row in resources),
                "estimatedGpuBytes": sum(row["gpuBytes"] for row in resources),
                "transientBytes": max((row["transientBytes"] for row in resources), default=0),
                "work": sum(row["work"] for row in resources),
            }
    if counts.keys() != heights.keys():
        raise ValueError(f"{len(heights.keys() - counts.keys())} matched buildings are missing from the site")
    summary = {"canonicalHeightOverrides": len(counts), "footprintAppearances": sum(counts.values()),
               "scope": "supplied-shp" if "officialLayers" in match_document else "gangnam-pilot",
               "url": KOGL_URL}
    for root in manifest["roots"]:
        root.update(snapshots.get(root["key"], {}))
    manifest["vworldHeightTest"] = summary
    for name, document in (("manifest.json", manifest),
                           ("sources.json", dict(provenance, vworldHeightTest=summary))):
        raw = json_bytes(document)
        write(dataset / name, raw)
        changes[name] = len(raw), sha(raw)
    license_path = dataset / "DATA-LICENSE.txt"
    with license_path.open("a", encoding="utf-8") as license_file:
        license_file.write(f"\n보강 높이 · 국토교통부 GIS건물통합정보 · 공공누리 제1유형\n{KOGL_URL}\n"
                           "https://www.kogl.or.kr/info/licenseType1.do\n")
    raw = license_path.read_bytes()
    changes["DATA-LICENSE.txt"] = len(raw), sha(raw)
    file_index = read_json(dataset / "files.json")
    for entry in file_index["files"]:
        if entry["url"] in changes:
            entry["byteLength"], entry["sha256"] = changes[entry["url"]]
    write(dataset / "files.json", json_bytes(file_index))
    index = site / "beta_3/index.html"
    shutil.copyfile(ROOT / "dist/beta_3/feature-details.js", site / "beta_3/feature-details.js")
    source_note = '<p class="source-copy">일대일로 매칭된 건물에 국토교통부 GIS건물통합정보 높이를 적용합니다. 기타 건물은 기존 높이 규칙을 따릅니다.</p>'
    title = '강남 표본 보강 테스트' if summary["scope"] == "gangnam-pilot" else '브이월드 높이 테스트'
    text = index.read_text(encoding="utf-8").replace("<h1>대한민국 입체지도</h1>", f"<h1>{title}</h1>")
    index.write_text(text.replace('<div class="source-links">', source_note + '<div class="source-links">', 1),
                     encoding="utf-8")
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", required=True, type=Path)
    parser.add_argument("--matches", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    site, output = args.site.resolve(), args.output.resolve()
    if output.exists() or output.is_relative_to(site):
        parser.error("Expected a new output directory outside the source site")
    with tempfile.TemporaryDirectory(prefix=".vworld-preview-", dir=output.parent) as temp:
        staging = Path(temp) / "site"
        shutil.copytree(site, staging)
        summary = build(staging, read_json(args.matches))
        total = sum(path.stat().st_size for path in staging.rglob("*") if path.is_file())
        if total > MAX_SITE_BYTES:
            raise ValueError(f"Preview exceeds the {MAX_SITE_BYTES:,}-byte limit: {total:,}")
        staging.rename(output)
    print(dict(summary, bytes=total))


if __name__ == "__main__":
    main()

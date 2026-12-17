"""Build a local GIS + OSM supplement preview: GIS footprints unchanged, plus OSM
footprints that the GIS archive has no shape for, inside one administrative boundary.

Inputs are files already on disk: a VWorld AL_D010 region archive, the pinned OSM
building index (built by `wgpu-map-data korea-index`) and the OSM extract it was
built from, which also supplies the boundary relation. Nothing is downloaded.

An OSM building is added only when every check passes; otherwise it is counted
under the first reason that applies (see `REASONS`):
- its point on surface and its whole outline are inside the boundary (the
  boundary's bounding box is only an SQL prefilter);
- it is not underground, a roof/carport/canopy, a floating part, or not a
  standing building (construction, ruins, demolished ...), judged from its tags,
  and its name does not mark an underground arcade or car park;
- it is at least MIN_AREA_M2;
- it overlaps no GIS footprint by SAME_SHARE or more (same building) and by no
  more than OVERLAP_SHARE / OVERLAP_M2 at all (partial overlap);
- no other added OSM building overlaps it (one-to-one).
Heights keep their OSM provenance: the height tag, else building:levels x 3 m
(shown as estimated), else unknown (drawn as the usual 50 m apartment / 12 m
estimate and shown as no data).

The result mixes KOGL/CC BY GIS data with ODbL OSM data. Until the terms of that
combination are confirmed it is labelled a local test build that must not be
published. Run with the VWorld venv (shapely, pyproj, pyshp, osmium).
"""

import argparse
from collections import Counter
from datetime import datetime
import hashlib
import html
import json
import math
from pathlib import Path
import re
import runpy
import shutil
import sqlite3
import subprocess
import tempfile

import numpy as np
import shapely

ROOT = Path(__file__).resolve().parents[1]
gis = runpy.run_path(str(ROOT / "scripts/preview-vworld-gis.py"))
json_bytes, read_json, write = gis["json_bytes"], gis["read_json"], gis["write"]

EARTH_CIRCUMFERENCE = 40_075_016.686
MIN_AREA_M2 = 10.0
SAME_SHARE = 0.5
OVERLAP_SHARE = 0.01
OVERLAP_M2 = 2.0
OSM_OVERLAP_SHARE = 0.01
UNDERGROUND_LOCATIONS = {"underground", "underwater", "subsurface"}
ACCESSORY = {"roof", "carport", "canopy"}
NOT_STANDING = {"construction", "ruins", "demolished", "collapsed", "destroyed", "no", "proposed",
                "abandoned", "disused", "underground"}
LIFECYCLE_PREFIXES = ("construction", "demolished", "disused", "abandoned", "razed", "destroyed", "removed",
                      "proposed")
UNDERGROUND_NAME = re.compile(r"지하\s*(?:상가|쇼핑|도상가|보도|주차장|광장|차도|[0-9]+\s*층)")
REASONS = ("outside-boundary", "crosses-boundary", "underground-tag", "underground-name", "accessory-roof",
           "floating-part", "not-standing", "tiny", "invalid-geometry", "same-as-gis", "partial-gis-overlap",
           "osm-overlap")
# ISO 3166-2 subdivision of an OSM boundary and the VWorld AL_D010 region code
# of the archive that covers it (the province codes differ in five places).
VWORLD_REGION = {"KR-11": "11", "KR-26": "26", "KR-27": "27", "KR-28": "28", "KR-29": "29", "KR-30": "30",
                 "KR-31": "31", "KR-50": "36", "KR-41": "41", "KR-42": "51", "KR-43": "43", "KR-44": "44",
                 "KR-45": "52", "KR-46": "46", "KR-47": "47", "KR-48": "48", "KR-49": "50"}
# Data check against a mismatched archive or boundary: most GIS buildings lie
# inside the boundary. How many OSM buildings GIS already has is only reported:
# a sparse GIS layer is exactly where the supplement is needed.
MIN_GIS_INSIDE = 0.9
SLUG = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*")
OSM_LICENSE = "https://opendatacommons.org/licenses/odbl/1-0/"
OSM_COPYRIGHT = "https://www.openstreetmap.org/copyright"


def normalized(lon, lat):
    """WGS84 degrees to the index's normalized Web Mercator (x east, y south)."""
    lat = np.clip(lat, -85.05112878, 85.05112878)
    return (np.asarray(lon) + 180) / 360, (1 - np.arcsinh(np.tan(np.radians(lat))) / np.pi) / 2


def meters_per_unit(y):
    return EARTH_CIRCUMFERENCE * math.cos(math.atan(math.sinh(math.pi * (1 - 2 * y))))


def number(value):
    try:
        return float(str(value).split(";")[0])
    except (TypeError, ValueError):
        return None


def tag_reason(tags, properties):
    """Why an OSM building is not a standing building of its own, from tags and name."""
    building = tags.get("building", "")
    layer = number(tags.get("layer"))
    if (tags.get("location") in UNDERGROUND_LOCATIONS or (layer is not None and layer < 0)
            or tags.get("tunnel", "no") != "no" or tags.get("parking") == "underground"
            or building == "underground"):
        return "underground-tag"
    if UNDERGROUND_NAME.search(tags.get("name", "") or ""):
        return "underground-name"
    if building in ACCESSORY:
        return "accessory-roof"
    min_height = number(properties.get("minHeight")) or number(tags.get("min_height"))
    if (min_height or 0) > 0 or (number(tags.get("building:min_level")) or 0) > 0:
        return "floating-part"
    if building in NOT_STANDING or any(f"{p}:building" in tags for p in LIFECYCLE_PREFIXES) \
            or "construction" in tags and tags["construction"] not in ("no", "minor"):
        return "not-standing"
    return None


def select(candidates, gis_geometries, region):
    """Split OSM candidates into added ones and a reason per skipped one.

    candidates: dicts with gid, geometry (normalized mercator), area (m²), tags,
    properties. gis_geometries: GIS outlines in the same coordinates. region:
    the boundary in the same coordinates. Returns (added gids, {gid: reason},
    {gid: GIS overlap share})."""
    tree = shapely.STRtree(gis_geometries)
    shapely.prepare(region)

    def shared_area(a, b):
        try:
            return shapely.area(shapely.intersection(a, b))
        except shapely.errors.GEOSException:
            return None

    reasons, shares, kept = {}, {}, []
    for c in candidates:
        # A self-intersecting outline (e.g. way/788727981) is repaired for the
        # tests below; it never skips them.
        geometry = c["geometry"] = valid(c["geometry"])
        if not shapely.covers(region, shapely.point_on_surface(geometry)):
            reasons[c["gid"]] = "outside-boundary"
            continue
        if not shapely.covers(region, geometry):
            reasons[c["gid"]] = "crosses-boundary"
            continue
        reason = tag_reason(c["tags"], c["properties"])
        if reason:
            reasons[c["gid"]] = reason
            continue
        if not c["area"] >= MIN_AREA_M2:
            reasons[c["gid"]] = "tiny"
            continue
        near = tree.query(geometry, predicate="intersects")
        overlap, same, broken = 0.0, False, False
        for index in near:
            other = gis_geometries[index]
            shared = shared_area(geometry, other)
            if shared is None:
                broken = True
                break
            overlap += shared
            if other.area > 0 and shared / other.area >= SAME_SHARE:
                same = True
        if broken:
            reasons[c["gid"]] = "invalid-geometry"
            continue
        share = overlap / geometry.area if geometry.area > 0 else 1.0
        shares[c["gid"]] = share
        scale = meters_per_unit(geometry.centroid.y) ** 2
        if same or share >= SAME_SHARE:
            reasons[c["gid"]] = "same-as-gis"
        elif share >= OVERLAP_SHARE or overlap * scale >= OVERLAP_M2:
            reasons[c["gid"]] = "partial-gis-overlap"
        else:
            kept.append(c)
    # One-to-one: two OSM outlines over the same ground (a building and its
    # duplicate, or nested multipolygons) are both left out.
    geometries = [c["geometry"] for c in kept]
    osm_tree = shapely.STRtree(geometries) if geometries else None
    clash = set()
    for i, c in enumerate(kept):
        for j in osm_tree.query(c["geometry"], predicate="intersects"):
            if j == i:
                continue
            shared = shared_area(c["geometry"], geometries[j])
            if shared is None or shared >= OSM_OVERLAP_SHARE * min(c["geometry"].area, geometries[j].area):
                clash.update((i, int(j)))
    for i in clash:
        reasons[kept[i]["gid"]] = "osm-overlap"
    added = [c["gid"] for i, c in enumerate(kept) if i not in clash]
    return added, reasons, shares


def boundary(pbf, relation_id, iso):
    """The relation's multipolygon from the extract, in normalized mercator, and its version."""
    import osmium
    with tempfile.TemporaryDirectory(prefix="boundary-") as temp:
        extract = Path(temp) / "boundary.osm.pbf"
        version = None
        with osmium.BackReferenceWriter(str(extract), str(pbf)) as writer:
            for obj in osmium.FileProcessor(str(pbf), osmium.osm.RELATION):
                if obj.id != relation_id:
                    continue
                if obj.tags.get("boundary") != "administrative" or (iso and obj.tags.get("ISO3166-2") != iso):
                    raise ValueError(f"Relation {relation_id} is not the {iso} administrative boundary")
                version, name = obj.version, obj.tags.get("name")
                members = [(m.type, m.ref, m.role) for m in obj.members if m.role in {"outer", "inner"}]
                writer.add(obj.replace(members=members))
                break
        if version is None:
            raise ValueError(f"Boundary relation {relation_id} missing from {pbf.name}")
        for obj in osmium.FileProcessor(str(extract)).with_areas():
            if obj.is_area() and not obj.from_way() and obj.orig_id() == relation_id:
                region = shapely.from_wkb(osmium.geom.WKBFactory().create_multipolygon(obj))
                if region.is_empty or not shapely.is_valid(region):
                    raise ValueError("Boundary polygon is invalid")
                region = shapely.transform(region, lambda xy: np.column_stack(normalized(xy[:, 0], xy[:, 1])))
                return region, version, name
    raise ValueError("Could not assemble the boundary polygon")


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def osm_candidates(index, region):
    west, north, east, south = region.bounds
    with sqlite3.connect(f"file:{index}?mode=ro", uri=True) as db:
        rows = db.execute("""SELECT b.gid,b.x,b.y,b.west,b.north,b.east,b.south,b.height,b.area,b.geometry,b.properties,o.data
                             FROM buildings b LEFT JOIN objects o
                               ON o.kind=(CASE WHEN b.gid LIKE 'way/%' THEN 1 ELSE 2 END)
                              AND o.id=CAST(substr(b.gid,instr(b.gid,'/')+1) AS INTEGER)
                             WHERE b.east>=? AND b.west<=? AND b.south>=? AND b.north<=?""",
                          (west, east, north, south)).fetchall()
    out = []
    for gid, x, y, w, n, e, s, height, area, geometry, properties, data in rows:
        tags = next(iter(json.loads(data).values())).get("tags", {}) if data else {}
        out.append({"gid": gid, "row": (gid, x, y, w, n, e, s, height, area, geometry, properties),
                    "geometry": valid(shapely.from_geojson(geometry)), "area": area, "tags": tags,
                    "properties": json.loads(properties)})
    return out


def valid(geometry):
    """A valid copy for overlap tests only; published outlines stay as indexed."""
    return geometry if shapely.is_valid(geometry) else shapely.make_valid(geometry)


def gis_geometries(index):
    with sqlite3.connect(f"file:{index}?mode=ro", uri=True) as db:
        outlines = np.asarray([shapely.from_geojson(g) for (g,) in db.execute("SELECT geometry FROM buildings")],
                              dtype=object)
    broken = ~shapely.is_valid(outlines)
    outlines[broken] = shapely.make_valid(outlines[broken])
    return outlines


def dataset_slug(prefix):
    """A dataset ID prefix safe in paths, URLs and HTML."""
    if not isinstance(prefix, str) or len(prefix) > 32 or not SLUG.fullmatch(prefix):
        raise ValueError(f"--prefix must be a lowercase slug such as seoul, not {prefix!r}")
    return prefix


def check_paths(base, output):
    """Resolved base site and output; the output must be a new folder apart from the base."""
    base, output = base.resolve(strict=True), output.resolve()
    if output.exists():
        raise ValueError("Expected a new output directory")
    if output.is_relative_to(base) or base.is_relative_to(output):
        raise ValueError("The output must not be inside the base site (or contain it)")
    return base, output


def check_region_code(archive_code, iso):
    """The archive's VWorld region must be the boundary's subdivision."""
    expected = VWORLD_REGION.get(iso) if iso else None
    if iso and expected is None:
        raise ValueError(f"No VWorld region code is known for {iso}")
    if expected and expected != archive_code:
        raise ValueError(f"Archive region {archive_code} does not cover boundary {iso} (expects {expected})")


def check_coverage(gis_inside):
    """Reject a boundary/archive pair that clearly does not belong together."""
    if gis_inside < MIN_GIS_INSIDE:
        raise ValueError(f"Only {gis_inside:.1%} of the GIS buildings lie inside the boundary")


def notice(snapshot, options, city, relation, pbf_name, osm_count):
    """GIS notice, then the OSM supplement under ODbL, then the base sections."""
    text = gis["notice"](snapshot, options)
    text = text.replace("서울 GIS 건물 비교판 데이터 이용 안내",
                        f"{city} GIS+OSM 보완 로컬 시험판 데이터 이용 안내\n"
                        "로컬 시험판입니다. 혼합 재배포 조건을 확인하기 전에는 공개하거나 배포하지 않습니다.", 1)
    text = text.replace("이 건물 자료에는 OpenStreetMap 건물 외곽선·높이를 쓰지 않으며 ODbL이 적용되지 않습니다.",
                        "GIS 자료의 외곽선·높이는 바꾸지 않았습니다.", 1)
    supplement = "\n".join([
        "건물 보완(OpenStreetMap)",
        f"GIS 자료에 외곽선이 없는 건물 {osm_count:,}동은 OpenStreetMap 외곽선({pbf_name})으로 보완했습니다. "
        f"대상은 {city} 행정경계(OSM relation {relation}) 안에 외곽선 전체가 있는 지상 건물 중 GIS 외곽선과 "
        f"겹치는 면적이 외곽선의 {OVERLAP_SHARE:.0%} 미만이면서 {OVERLAP_M2:g}m² 미만인 건물입니다. "
        "건물 ID가 way/ 또는 relation/로 시작하면 OpenStreetMap 자료입니다.",
        "높이는 OSM height 태그를, 없으면 building:levels × 3m(추정)를 씁니다. 둘 다 없으면 이름이 아파트인 건물을 "
        "50m, 그 밖의 건물을 12m 모형으로 추정해 표시하고 건물 정보의 높이와 실제 크기는 '데이터 없음'으로 표시합니다.",
        "© OpenStreetMap contributors. 이 보완 자료에는 ODbL 1.0이 적용됩니다.", OSM_COPYRIGHT, OSM_LICENSE])
    head, rest = text.split("\n\n", 2)[:2], text.split("\n\n", 2)[2]
    return "\n\n".join(head + [supplement, rest])


def label_page(page, city, osm_count):
    text = page.read_text()
    city = html.escape(city)
    text = text.replace("<h1>서울 GIS 건물 비교판</h1>", f"<h1>{city} GIS+OSM 보완 로컬 시험판</h1>", 1)
    old = " 건물 자료에는 OpenStreetMap 자료와 ODbL이 적용되지 않습니다."
    if old not in text:
        raise ValueError("The staged page lacks the GIS-only building notice")
    text = text.replace(old, f" GIS에 외곽선이 없는 건물 {osm_count:,}동은 OpenStreetMap 외곽선으로 보완했으며 이 보완 자료는 "
                             "© OpenStreetMap contributors, ODbL 1.0입니다. 로컬 시험판이며 공개하지 않습니다.", 1)
    page.write_text(text)


def build(args):
    archive = args.archive.resolve(strict=True)
    match = re.fullmatch(r"AL_D010_(\d{2})_(\d{8})\.zip", archive.name)
    if not match:
        raise ValueError("Expected a VWorld AL_D010_<region>_<yyyymmdd>.zip archive")
    check_region_code(match[1], args.iso)
    snapshot = datetime.strptime(match[2], "%Y%m%d").date()
    dataset_id = f"{dataset_slug(args.prefix)}-{snapshot:%y%m%d}-vworld-gis-osm"
    base, output = check_paths(args.site, args.output)
    report_path = args.report.resolve()
    digest = sha256(archive)
    osm_index, pbf = args.osm_index.resolve(strict=True), args.osm_pbf.resolve(strict=True)
    with sqlite3.connect(f"file:{osm_index}?mode=ro", uri=True) as db:
        meta = dict(db.execute("SELECT key,value FROM meta"))
    pbf_sha = sha256(pbf)
    if meta.get("source") != pbf_sha or int(meta.get("source_bytes", -1)) != pbf.stat().st_size:
        raise ValueError("The OSM index was not built from this extract")
    region, version, name = boundary(pbf, args.relation, args.iso)
    city = args.city or name
    with tempfile.TemporaryDirectory(prefix=".gis-osm-", dir=output.parent) as tmp:
        work = Path(tmp)
        index, receipt, preview = work / "buildings.sqlite", work / "receipt.json", work / "preview"
        if args.gis_index:
            shutil.copyfile(args.gis_index, index)
            with sqlite3.connect(index) as db:
                if dict(db.execute("SELECT key,value FROM meta")).get("source") != digest:
                    raise ValueError("The GIS index was not built from this archive")
            gis_counts = None
        else:
            gis_counts = gis["index_archive"](archive, index, archive.stem, digest)
            if args.keep_gis_index:
                shutil.copyfile(index, args.keep_gis_index)
        outlines = gis_geometries(index)
        gis_inside = float(np.mean(shapely.covers(region, shapely.point_on_surface(outlines))))
        candidates = osm_candidates(osm_index, region)
        added, reasons, shares = select(candidates, outlines, region)
        inside = [g for g in (c["gid"] for c in candidates)
                  if reasons.get(g) not in ("outside-boundary", "crosses-boundary")]
        matched = sum(reasons.get(g) in ("same-as-gis", "partial-gis-overlap") for g in inside)
        check_coverage(gis_inside)
        by_gid = {c["gid"]: c for c in candidates}
        with sqlite3.connect(index) as db:
            db.executemany("INSERT INTO buildings(gid,x,y,west,north,east,south,height,area,geometry,properties)"
                           " VALUES (?,?,?,?,?,?,?,?,?,?,?)", [by_gid[gid]["row"] for gid in added])
        heights = Counter(by_gid[gid]["properties"].get("source") for gid in added)
        write(receipt, json_bytes({"datasetId": dataset_id, "snapshot": str(snapshot), "sourceKind": "vworld-gis",
                                  "file": {"file": archive.name, "sha256": digest, "bytes": archive.stat().st_size,
                                           "url": gis["PORTAL"]},
                                  "buildings": {"provider": "국토교통부", "source": gis["SOURCE"], "license": gis["LICENSE"]}}))
        options = gis["stage_app"](base, preview, dataset_id)
        dataset = preview / "data/korea" / dataset_id
        subprocess.run([args.tool, "korea-refresh-buildings", "--terrain-source", args.terrain, "--index", index,
                        "--receipt", receipt, "--out", dataset, "--outline-chunks"], check=True)
        subprocess.run([args.tool, "verify-footprints", "--dataset", dataset], check=True)
        gis["finish_dataset"](dataset, snapshot, options)
        text = notice(snapshot, options, city, args.relation, pbf.name, len(added))
        (dataset / "DATA-LICENSE.txt").write_text(text, encoding="utf-8")
        (preview / "beta_3/DATA-LICENSE.txt").write_text(text, encoding="utf-8")
        label_page(preview / "beta_3/index.html", city, len(added))
        supplement = {"provider": "OpenStreetMap contributors", "license": OSM_LICENSE, "copyright": OSM_COPYRIGHT,
                      "extract": {"file": pbf.name, "sha256": pbf_sha, "bytes": pbf.stat().st_size},
                      "index": {"file": osm_index.name, "sha256": sha256(osm_index)},
                      "boundary": {"relation": args.relation, "version": version, "name": name, "iso": args.iso},
                      "rule": (f"whole outline inside the boundary; standing above ground; at least {MIN_AREA_M2:g} m2; "
                               f"GIS overlap under {OVERLAP_SHARE:.0%} of the outline and under {OVERLAP_M2:g} m2; "
                               "no overlap with another added OSM outline"),
                      "maxGisOverlap": {"share": OVERLAP_SHARE, "squareMeters": OVERLAP_M2},
                      "heightPolicy": "OSM height; else building:levels*3m (estimated); else unknown marker",
                      "buildings": len(added), "idsUrl": "osm-supplement-ids.json",
                      "publication": "local test build; do not publish until mixed redistribution terms are confirmed"}
        sources = read_json(dataset / "sources.json")
        sources["buildingSupplement"] = supplement
        write(dataset / "sources.json", json_bytes(sources))
        write(dataset / "osm-supplement-ids.json", json_bytes(sorted(added)))
        manifest = read_json(dataset / "manifest.json")
        manifest["heightPolicy"] += "; OSM supplement (way/, relation/ IDs): " + supplement["heightPolicy"]
        manifest["publication"] = supplement["publication"]
        # Not the GIS-only "seoul-vworld" mode: the app names both sources.
        manifest["buildingCoverage"] = "gis-osm"
        manifest["buildingSources"] = {"region": city, "gis": len(outlines), "osm": len(added)}
        if manifest["canonicalBuildings"] != len(outlines) + len(added):
            raise ValueError("The built dataset does not hold exactly the GIS and added OSM buildings")
        write(dataset / "manifest.json", json_bytes(manifest))
        sizes = {str(p.relative_to(preview)): p.stat().st_size for p in preview.rglob("*") if p.is_file()}
        site_bytes, largest = sum(sizes.values()), max(sizes.values())
        if site_bytes > gis["MAX_SITE_BYTES"] or largest > gis["MAX_FILE_BYTES"]:
            raise ValueError(f"Site {site_bytes:,} bytes or a {largest:,} byte file exceeds the limits")
        data_bytes = sum(v for k, v in sizes.items() if k.startswith(f"data/korea/{dataset_id}/"))
        preview.rename(output)
    counts = Counter(reasons.values())
    report = {"datasetId": dataset_id, "city": city, "archive": archive.name, "archiveSha256": digest,
              "osmExtract": pbf.name, "osmExtractSha256": pbf_sha, "osmIndexMetaSource": meta.get("source"),
              "boundary": {"relation": args.relation, "version": version, "name": name},
              "gisBuildings": len(outlines), "gisIndexCounts": gis_counts, "gisInsideBoundary": gis_inside,
              "osmInsideBoundary": len(inside), "osmInsideAlreadyInGis": matched,
              "osmInsideMatchShare": matched / len(inside) if inside else None,
              "osmBboxCandidates": len(candidates), "osmAdded": len(added),
              "skipped": {reason: counts.get(reason, 0) for reason in REASONS},
              "addedHeightSources": dict(heights),
              "addedGisOverlapMaxShare": max((shares[g] for g in added), default=0),
              "siteBytes": site_bytes, "datasetBytes": data_bytes, "files": len(sizes), "largestFileBytes": largest,
              "examples": {gid: reasons.get(gid, "added" if gid in set(added) else "not-a-candidate")
                           for gid in args.example}}
    write(report_path, json_bytes(report))
    print(json.dumps(report, ensure_ascii=False, indent=1), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("archive", "osm-index", "osm-pbf", "terrain", "output", "report"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--relation", required=True, type=int, help="OSM administrative boundary relation ID")
    parser.add_argument("--iso", help="expected ISO3166-2 tag of the relation, e.g. KR-11")
    parser.add_argument("--city", help="name shown in the title (default: the relation's name)")
    parser.add_argument("--prefix", required=True, help="dataset ID prefix, e.g. seoul")
    parser.add_argument("--gis-index", type=Path, help="reuse a GIS index built from the same archive")
    parser.add_argument("--keep-gis-index", type=Path, help="save the GIS index built here for reuse")
    parser.add_argument("--example", action="append", default=[], help="report the outcome for this OSM ID")
    parser.add_argument("--site", type=Path, default=ROOT / "out")
    parser.add_argument("--tool", type=Path, default=ROOT / "tools/data-prep/target/release/wgpu-map-data")
    build(parser.parse_args())


if __name__ == "__main__":
    main()

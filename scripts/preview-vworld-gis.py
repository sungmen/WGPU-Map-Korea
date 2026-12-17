"""Build a local Seoul WebGPU preview from the VWorld building shapefile."""

import argparse
from collections import Counter
from datetime import datetime
import hashlib
from itertools import islice
import json
import math
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import tempfile
from zipfile import ZipFile

import numpy as np
from pyproj import CRS, Transformer
import shapefile
import shapely
from shapely.geometry import shape

from lib.building_height_payloads import json_bytes, read_json, write

ROOT = Path(__file__).resolve().parents[1]
SOURCE = "https://www.data.go.kr/data/15083092/fileData.do"
PORTAL = "https://www.vworld.kr/dtmk/dtmk_ntads_s002.do?svcCde=NA&dsId=18"
# The data portal lists KOGL type 1 (source attribution); the VWorld download
# page, where the archive comes from, lists CC BY 2.0 KR. Both ask for the source.
LICENSE = "https://www.kogl.or.kr/info/licenseType1.do"
VWORLD_LICENSE = "https://creativecommons.org/licenses/by/2.0/kr/"
# GitHub Pages: published site under 1 GB, each file under 100 MB.
MAX_SITE_BYTES = 950_000_000
MAX_FILE_BYTES = 99_000_000
WORLD_WIDTH = 2 * math.pi * 6378137
LEAF_TILES = 2**13
MARKER_HEIGHT = 1.5
LEVEL_METERS = 3


def positive(value):
    return value if isinstance(value, (int, float)) and math.isfinite(value) and value > 0 else None


def mercator(transformer, xy):
    east, north = transformer.transform(xy[:, 0], xy[:, 1])
    return np.column_stack((.5 + east / WORLD_WIDTH, .5 - north / WORLD_WIDTH))


def index_archive(archive, index, stem, source_sha):
    counts = Counter()
    with ZipFile(archive) as zipped, sqlite3.connect(index) as db:
        crs = CRS.from_wkt(zipped.read(stem + ".prj").decode("utf-8-sig"))
        transform = Transformer.from_crs(crs, "EPSG:3857", always_xy=True)
        db.executescript("""
            CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
            CREATE TABLE failures(gid TEXT PRIMARY KEY,reason TEXT NOT NULL);
            CREATE TABLE buildings(gid TEXT PRIMARY KEY,x INTEGER,y INTEGER,
                west REAL,north REAL,east REAL,south REAL,height REAL,area REAL,
                geometry BLOB,properties BLOB,detail_keys TEXT,terrain_keys TEXT,source_key TEXT);
            CREATE INDEX buildings_leaf ON buildings(x,y,gid);
        """)
        db.executemany("INSERT INTO meta VALUES (?,?)",
                       [("source", source_sha), ("source_bytes", str(archive.stat().st_size)),
                        ("source_kind", "vworld-gis"), ("normalized", "[]")])
        with shapefile.Reader(shp=zipped.open(stem + ".shp"), dbf=zipped.open(stem + ".dbf"),
                              encoding="cp949", encodingErrors="replace") as reader:
            records = reader.iterShapeRecords(fields=["A16", "A24", "A26"])
            for batch in iter(lambda: list(islice(records, 4096)), []):
                counts["sourceRows"] += len(batch)
                geometries = np.asarray([shape(record.shape.__geo_interface__) for record in batch], dtype=object)
                invalid = ~shapely.is_valid(geometries)
                counts["repairedGeometryRows"] += int(invalid.sum())
                geometries[invalid] = shapely.make_valid(geometries[invalid])
                areas = shapely.area(geometries)
                projected = shapely.orient_polygons(shapely.transform(geometries, lambda xy: mercator(transform, xy)))
                bounds = shapely.bounds(projected)
                for record, geometry, area, extent in zip(batch, projected, areas, bounds):
                    gid = f"gis/{record.record.oid + 1}"
                    if geometry.geom_type not in ("Polygon", "MultiPolygon") or not area > 0:
                        db.execute("INSERT INTO failures VALUES (?,?)", (gid, "no positive polygon area"))
                        counts["skippedGeometryRows"] += 1
                        continue
                    height = positive(record.record["A16"])
                    levels = positive(record.record["A26"])
                    # Same height tiers as the OSM dataset: a registered height, else
                    # floors x 3 m, else the unknown marker the client estimates at runtime.
                    if height:
                        source, shown = "vworld-building-register", height
                    elif levels:
                        source, shown = "building:levels", levels * LEVEL_METERS
                    else:
                        source, shown = "unknown", None
                    counts[source] += 1
                    render_height = shown or MARKER_HEIGHT
                    props = {"height": shown, "renderHeight": render_height, "levels": levels,
                             "minHeight": 0, "name": record.record["A24"] or None, "source": source}
                    w, n, e, s = extent
                    x, y = int((w + e) / 2 * LEAF_TILES), int((n + s) / 2 * LEAF_TILES)
                    db.execute("""INSERT INTO buildings(gid,x,y,west,north,east,south,height,area,geometry,properties)
                                  VALUES (?,?,?,?,?,?,?,?,?,?,?)""",
                               (gid, x, y, w, n, e, s, render_height, area, shapely.to_geojson(geometry).encode(), json_bytes(props)))
    return dict(counts)


def estimated_heights():
    """The heights the browser draws for a building without any height data."""
    text = (ROOT / "dist/beta_3/estimated-buildings.js").read_text()
    value = lambda name: int(re.search(rf"export const {name} = (\d+);", text)[1])
    return value("DEFAULT_APARTMENT_HEIGHT"), value("DEFAULT_BUILDING_HEIGHT")


def height_policy_ko():
    apartment, building = estimated_heights()
    return (f"높이는 등록 높이(A16)를, 없으면 지상층수(A26) × {LEVEL_METERS}m를 씁니다. 둘 다 없는 건물은 자료에 "
            f"높이가 없으며, 지도에는 이름이 아파트인 건물을 {apartment}m, 그 밖의 건물을 {building}m 모형으로 "
            "추정해 표시하고 건물 정보의 높이와 실제 크기는 '데이터 없음'으로 표시합니다.")


def height_policy_en():
    apartment, building = estimated_heights()
    return (f"GIS building register height (A16); else ground floors (A26) * {LEVEL_METERS} m; else no height: "
            f"stored as the {MARKER_HEIGHT} m unknown marker, drawn by the browser as {apartment} m for apartment "
            f"names and {building} m otherwise, and shown as no data in building details")


def tracked_dist():
    """Every app file the national packager publishes, as paths under dist/."""
    listed = subprocess.check_output(["git", "ls-files", "-z", "--", "dist"], cwd=ROOT).decode()
    return [Path(name) for name in listed.split("\0") if name]


def stage_app(base, preview, dataset_id):
    """Copy a packaged site and replace its app with the current dist/ app and WASM.

    The base site supplies what packaging adds: the OSM metro and search data
    and the deployment settings appended to dist/beta_3/deployment.js."""
    def ignore(directory, _names):
        return {"korea"} if Path(directory) == base / "data" else set()

    shutil.copytree(base, preview, ignore=ignore)
    app = preview / "beta_3"
    config = app / "deployment.js"
    packaged, current = config.read_text(), (ROOT / "dist/beta_3/deployment.js").read_text()
    if not packaged.startswith(current):
        raise ValueError("The base site was packaged from another deployment.js; package it again first")
    app_files = {name.relative_to("dist") for name in tracked_dist()}
    for relative in app_files - {Path("beta_3/deployment.js")}:
        (preview / relative).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / "dist" / relative, preview / relative)
    # App files an older package had and dist no longer has.
    for path in [path for path in preview.rglob("*") if path.is_file()]:
        relative = path.relative_to(preview)
        if relative.parts[0] != "data" and relative not in app_files and relative != Path(".nojekyll"):
            path.unlink()
    text, count = re.subn(r'deployment\.defaultDataset = "[^"]+";',
                          f'deployment.defaultDataset = "{dataset_id}";', packaged)
    if count != 1:
        raise ValueError("Expected a packaged local site with one deployment override")
    config.write_text(text)
    search = re.search(r'deployment\.searchBase = "[^"]+";', text) is not None
    metro = re.search(r'deployment\.metro = \{', text) is not None
    page = app / "index.html"
    text = page.read_text().replace("<h1>대한민국 입체지도</h1>", "<h1>서울 GIS 건물 비교판</h1>")
    start = text.index('<p class="source-copy">배경지도와 건물에 OpenStreetMap')
    end = text.index('<span id="metro-source"', start)
    details = ('<p class="source-copy">서울 건물 외곽선과 높이는 국토교통부 GIS건물통합정보'
               '<span id="building-snapshot"></span>를 가공했습니다(출처: 국토교통부, 공공누리 제1유형·브이월드 CC BY). '
               + height_policy_ko() +
               ' 건물 자료에는 OpenStreetMap 자료와 ODbL이 적용되지 않습니다. 배경지도는 OpenStreetMap'
               + (', 장소 검색은 OpenStreetMap 가공 자료(ODbL 1.0)' if search else '') +
               '를 사용합니다. 지형은 Copernicus GLO-30 DSM에서 추정했습니다. 원본 자료가 없는 지형은 표시하지 않습니다. ')
    text = text[:start] + details + text[end:]
    text = text.replace('<div class="source-links">', f'<div class="source-links"><a href="{SOURCE}">국토교통부 GIS건물통합정보</a>'
                        f'<a href="{PORTAL}">브이월드 내려받기</a>', 1)
    page.write_text(text)
    return {"search": search, "metro": metro}


def notice(snapshot, options):
    """The data notice for this site: GIS buildings, and the national notice's
    background tile, terrain and OSM metro/search sections unchanged."""
    blocks = (ROOT / "dist/beta_3/DATA-LICENSE.txt").read_text(encoding="utf-8").strip().split("\n\n")
    kept = {block.split("\n", 1)[0]: block for block in blocks}
    titles = ("배경 지도 타일", "지형") + (("전국 도시철도 평면 자료",) if options["metro"] else ())
    sections = [kept[title] for title in titles]
    search_lines = [line for block in blocks for line in block.split("\n") if line.startswith("검색 목록과 연결된")]
    if len(search_lines) != 1:
        raise ValueError("Expected one search notice line in dist/beta_3/DATA-LICENSE.txt")
    buildings = "\n".join([
        "건물 외곽선·높이",
        f"국토교통부 GIS건물통합정보(AL_D010, {snapshot} 기준)를 가공했습니다. 원자료는 브이월드에서 내려받았습니다.",
        "출처: 국토교통부. 공공데이터포털은 이용허락범위를 공공누리 제1유형(출처표시)으로, 브이월드 내려받기 화면은 "
        "저작자표시(CC BY 2.0 KR)로 안내합니다. 재배포하거나 공개 이용할 때에는 출처를 표시합니다.",
        "브이월드 안내에 따라 이 자료는 정보 제공 목적이며 법적 효력이 없습니다.",
        height_policy_ko(),
        "이 건물 자료에는 OpenStreetMap 건물 외곽선·높이를 쓰지 않으며 ODbL이 적용되지 않습니다.",
        SOURCE, PORTAL, LICENSE, VWORLD_LICENSE])
    parts = ["서울 GIS 건물 비교판 데이터 이용 안내", buildings]
    if options["search"]:
        parts.append("\n".join(["장소 검색", "© OpenStreetMap contributors.", search_lines[0],
                                 "https://www.openstreetmap.org/copyright",
                                 "https://opendatacommons.org/licenses/odbl/1-0/"]))
    return "\n\n".join(parts + sections) + "\n"


def finish_dataset(dataset, snapshot, options):
    """Record the GIS attribution and height rules in the published data."""
    text = notice(snapshot, options)
    (dataset / "DATA-LICENSE.txt").write_text(text, encoding="utf-8")
    manifest = read_json(dataset / "manifest.json")
    manifest["licenseUrl"] = "DATA-LICENSE.txt"
    manifest["heightPolicy"] = height_policy_en()
    write(dataset / "manifest.json", json_bytes(manifest))
    sources = read_json(dataset / "sources.json")
    sources["buildings"] = {"provider": "국토교통부", "dataset": "GIS건물통합정보", "snapshot": str(snapshot),
                            "source": SOURCE, "download": PORTAL, "license": LICENSE, "downloadLicense": VWORLD_LICENSE,
                            "attribution": "출처: 국토교통부 GIS건물통합정보", "heightPolicy": height_policy_en()}
    write(dataset / "sources.json", json_bytes(sources))
    return text


def build(args):
    archive = args.archive.resolve(strict=True)
    snapshot = datetime.strptime(re.fullmatch(r"AL_D010_11_(\d{8})\.zip", archive.name)[1], "%Y%m%d").date()
    dataset_id = f"seoul-{snapshot:%y%m%d}-vworld-gis"
    output = args.output.resolve()
    base = args.site.resolve(strict=True)
    if output.exists() or output.is_relative_to(base):
        raise ValueError("Expected a new preview directory outside the base site")
    with archive.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    with tempfile.TemporaryDirectory(prefix=".gis-seoul-", dir=output.parent) as tmp:
        work = Path(tmp)
        index, receipt, preview = work / "buildings.sqlite", work / "receipt.json", work / "preview"
        counts = None if args.dataset else index_archive(archive, index, archive.stem, digest)
        print(counts, flush=True)
        write(receipt, json_bytes({"datasetId": dataset_id, "snapshot": str(snapshot), "sourceKind": "vworld-gis",
                                  "file": {"file": archive.name, "sha256": digest, "bytes": archive.stat().st_size,
                                           "url": PORTAL},
                                  "buildings": {"provider": "국토교통부", "source": SOURCE, "license": LICENSE}}))
        options = stage_app(base, preview, dataset_id)
        dataset = preview / "data/korea" / dataset_id
        if args.dataset:
            # A dataset already generated from this archive, such as a rebuild
            # kept elsewhere: copy it and check it again.
            source = args.dataset.resolve(strict=True)
            built = read_json(source / "manifest.json")
            files = read_json(source / "sources.json")["files"]
            if built["datasetId"] != dataset_id or not any(f["sha256"] == digest for f in files):
                raise ValueError("The dataset was not generated from this archive")
            shutil.copytree(source, dataset)
        else:
            if args.terrain is None:
                raise ValueError("--terrain is required unless --dataset is given")
            subprocess.run([args.tool, "korea-refresh-buildings", "--terrain-source", args.terrain,
                            "--index", index, "--receipt", receipt, "--out", dataset,
                            *(["--outline-chunks"] if args.outline_chunks else [])], check=True)
        subprocess.run([args.tool, "verify-footprints", "--dataset", dataset], check=True)
        text = finish_dataset(dataset, snapshot, options)
        (preview / "beta_3/DATA-LICENSE.txt").write_text(text, encoding="utf-8")
        sizes = [path.stat().st_size for path in preview.rglob("*") if path.is_file()]
        site_bytes = sum(sizes)
        if site_bytes > MAX_SITE_BYTES:
            raise ValueError(f"Seoul GIS test site exceeds the GitHub Pages budget: {site_bytes:,} bytes")
        if max(sizes) > MAX_FILE_BYTES:
            raise ValueError(f"A file exceeds the GitHub Pages file limit: {max(sizes):,} bytes")
        preview.rename(output)
    report = {"archive": archive.name, "sha256": digest, "datasetId": dataset_id,
              "footprintMarkerMeters": MARKER_HEIGHT, "siteBytes": site_bytes, "files": len(sizes), "largestFileBytes": max(sizes), "counts": counts}
    write(args.report, json_bytes(report))
    print(report, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("archive", "output", "report"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--terrain", type=Path, help="terrain dataset for a new building dataset")
    parser.add_argument("--dataset", type=Path,
                        help="reuse a dataset already generated from the same archive instead of building one")
    parser.add_argument("--site", type=Path, default=ROOT / "out")
    parser.add_argument("--tool", type=Path, default=ROOT / "tools/data-prep/target/release/wgpu-map-data")
    parser.add_argument("--outline-chunks", action="store_true",
                        help="store each building chunk as one compact outline file")
    build(parser.parse_args())


if __name__ == "__main__":
    main()

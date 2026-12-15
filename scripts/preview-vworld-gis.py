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
LICENSE = "https://www.kogl.or.kr/info/licenseType1.do"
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


def stage_app(base, preview, dataset_id):
    def ignore(directory, _names):
        return {"korea"} if Path(directory) == base / "data" else set()

    shutil.copytree(base, preview, ignore=ignore)
    app = preview / "beta_3"
    shutil.copytree(ROOT / "dist/pkg", preview / "pkg", dirs_exist_ok=True)
    for name in ("feature-details.js", "startup.js", "stream.js", "data-cache.js"):
        shutil.copyfile(ROOT / "dist/beta_3" / name, app / name)
    config = app / "deployment.js"
    text, count = re.subn(r'deployment\.defaultDataset = "[^"]+";',
                          f'deployment.defaultDataset = "{dataset_id}";', config.read_text())
    if count != 1:
        raise ValueError("Expected a packaged local site with one deployment override")
    config.write_text(text)
    page = app / "index.html"
    text = page.read_text().replace("<h1>대한민국 입체지도</h1>", "<h1>서울 GIS 건물 비교판</h1>")
    start = text.index('<p class="source-copy">배경지도와 건물에 OpenStreetMap')
    end = text.index('<span id="metro-source"', start)
    details = ('<p class="source-copy">서울 건물 외곽선과 등록 높이는 국토교통부 GIS건물통합정보'
               '<span id="building-snapshot"></span>를 사용합니다. 등록 높이가 없으면 층수 × 3m로, 층수도 없으면 일반 건물 높이로 추정해 표시합니다. '
               '배경지도는 OpenStreetMap, 지형은 Copernicus GLO-30 자료를 사용합니다. ')
    text = text[:start] + details + text[end:]
    text = text.replace('<div class="source-links">', f'<div class="source-links"><a href="{SOURCE}">국토교통부 GIS건물통합정보</a>', 1)
    page.write_text(text)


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
        counts = index_archive(archive, index, archive.stem, digest)
        print(counts, flush=True)
        write(receipt, json_bytes({"datasetId": dataset_id, "snapshot": str(snapshot), "sourceKind": "vworld-gis",
                                  "file": {"file": archive.name, "sha256": digest, "bytes": archive.stat().st_size,
                                           "url": PORTAL},
                                  "buildings": {"provider": "국토교통부", "source": SOURCE, "license": LICENSE}}))
        stage_app(base, preview, dataset_id)
        dataset = preview / "data/korea" / dataset_id
        subprocess.run([args.tool, "korea-refresh-buildings", "--terrain-source", args.terrain,
                        "--index", index, "--receipt", receipt, "--out", dataset,
                        *(["--outline-chunks"] if args.outline_chunks else [])], check=True)
        subprocess.run([args.tool, "verify-footprints", "--dataset", dataset], check=True)
        shutil.copyfile(ROOT / "dist/beta_3/DATA-LICENSE.txt", dataset / "DATA-LICENSE.txt")
        with (dataset / "DATA-LICENSE.txt").open("a", encoding="utf-8") as notice:
            notice.write(f"\n서울 건물 외곽선 및 높이 · 국토교통부 · {snapshot} · 공공누리 제1유형\n{SOURCE}\n{LICENSE}\n")
        manifest = read_json(dataset / "manifest.json")
        manifest["licenseUrl"] = "DATA-LICENSE.txt"
        write(dataset / "manifest.json", json_bytes(manifest))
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
    for name in ("archive", "output", "terrain", "report"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--site", type=Path, default=ROOT / "out")
    parser.add_argument("--tool", type=Path, default=ROOT / "tools/data-prep/target/release/wgpu-map-data")
    parser.add_argument("--outline-chunks", action="store_true",
                        help="store each building chunk as one compact outline file")
    build(parser.parse_args())


if __name__ == "__main__":
    main()

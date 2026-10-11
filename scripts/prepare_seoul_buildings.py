#!/usr/bin/env python3
"""Create bounded wgpu building tiles from retained nationwide public sources.

Seoul membership means that the repaired footprint centroid is covered by OSM
administrative relation 2297418. Building parts are excluded. Height tags and
levels remain distinguishable from the 1.5 m unknown-height display marker.
The ground grid is an estimate derived from DSM, not a surveyed bare-earth DTM.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import gzip
import hashlib
import json
import math
from pathlib import Path
import re
import time

import numpy as np
import osmium
import shapely
from shapely.geometry import LineString, Polygon, shape, mapping
from shapely.ops import polygonize, unary_union

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT.parent / "data/south-korea"
OUTPUT = ROOT / "dist/beta_2/data"
ORIGIN = {"lon": 126.978, "lat": 37.5665}
EARTH_CIRCUMFERENCE = 2 * math.pi * 6371008.8
SCALE = 1 / (EARTH_CIRCUMFERENCE * math.cos(math.radians(ORIGIN["lat"])))
OX = (ORIGIN["lon"] + 180) / 360
OY = (1 - math.log(math.tan(math.pi / 4 + math.radians(ORIGIN["lat"]) / 2)) / math.pi) / 2
CELL_METERS = 1000
MAX_BUILDINGS = 900
MAX_BYTES = 4 * 1024 * 1024
BOUNDARY_RELATION = 2297418
SNAPSHOT = "2026-10-09"


def local(lon: float, lat: float) -> tuple[float, float]:
    x = (lon + 180) / 360
    z = (1 - math.log(math.tan(math.pi / 4 + math.radians(lat) / 2)) / math.pi) / 2
    return (x - OX) / SCALE, (z - OY) / SCALE


def meters(raw) -> float | None:
    if raw is None:
        return None
    match = re.fullmatch(r"\s*(\d+(?:\.\d+)?)\s*(m|meters?|metres?|ft|feet)?\s*", str(raw), re.I)
    if not match:
        return None
    value = float(match[1])
    result = value * .3048 if (match[2] or "").lower() in ("ft", "feet") else value
    return result if math.isfinite(result) and result >= 0 else None


def building_height(properties: dict) -> dict:
    registered = properties.get("height_m")
    levels_raw = properties.get("building_levels_raw") or ""
    levels = float(levels_raw) if re.fullmatch(r"\d+(?:\.\d+)?", levels_raw) else None
    if levels is not None and not (0 < levels <= 150):
        levels = None
    if isinstance(registered, (float, int)) and math.isfinite(registered) and registered > 0:
        height, source = float(registered), "OSM height"
    elif levels is not None:
        height, source = levels * 3, "building:levels"
    else:
        height, source = 1.5, "unknown"
    raw_min = properties.get("min_height_raw")
    parsed_min = meters(raw_min)
    minimum = parsed_min if source != "unknown" and parsed_min is not None and parsed_min < height else 0
    ignored = raw_min is not None and (source == "unknown" or parsed_min is None or parsed_min >= height)
    return {"height": None if source == "unknown" else round(height, 3), "renderHeight": height,
            "source": source, "levels": levels, "minHeight": minimum,
            "minHeightRaw": raw_min, "minHeightIgnored": ignored}


def seoul_boundary(pbf: Path):
    members = None
    for relation in osmium.FileProcessor(pbf, entities=osmium.osm.RELATION).with_filter(
            osmium.filter.IdFilter([BOUNDARY_RELATION])):
        if relation.tags.get("boundary") != "administrative" or relation.tags.get("ISO3166-2") != "KR-11":
            raise ValueError("The retained Seoul relation has unexpected administrative tags")
        members = {member.ref: member.role for member in relation.members if member.type == "w"}
    if not members:
        raise ValueError("Seoul administrative boundary is absent from the retained PBF")
    ways, required_nodes = {}, set()
    for way in osmium.FileProcessor(pbf, entities=osmium.osm.WAY).with_filter(osmium.filter.IdFilter(list(members))):
        refs = [node.ref for node in way.nodes]
        ways[way.id] = refs
        required_nodes.update(refs)
    if set(ways) != set(members):
        raise ValueError("Seoul boundary has missing member ways")
    nodes = {}
    for node in osmium.FileProcessor(pbf, entities=osmium.osm.NODE).with_filter(osmium.filter.IdFilter(list(required_nodes))):
        nodes[node.id] = (node.lon, node.lat)
    if set(nodes) != required_nodes:
        raise ValueError("Seoul boundary has missing node coordinates")
    outer, inner = [], []
    for identifier, role in members.items():
        line = LineString([nodes[node] for node in ways[identifier]])
        (inner if role == "inner" else outer).append(line)
    boundary = unary_union(list(polygonize(outer))).difference(unary_union(list(polygonize(inner))))
    if boundary.is_empty or not boundary.is_valid or boundary.geom_type not in ("Polygon", "MultiPolygon"):
        raise ValueError("Seoul boundary could not be assembled into a valid polygon")
    return boundary


def polygon_parts(geometry):
    if geometry.geom_type == "Polygon":
        if geometry.area > 1e-14:
            yield geometry
    else:
        for part in getattr(geometry, "geoms", []):
            yield from polygon_parts(part)


def estimated_mesh_bytes(geometry) -> int:
    # A polygon with n ring vertices and h holes has n+2h-2 roof triangles.
    total = 0
    for polygon in polygon_parts(geometry):
        count = len(polygon.exterior.coords) - 1 + sum(len(ring.coords) - 1 for ring in polygon.interiors)
        roof = max(0, count + 2 * len(polygon.interiors) - 2)
        total += (roof + count * 2) * 3 * 40
    return total


def extract_buildings(path: Path, boundary):
    west, south, east, north = boundary.bounds
    shapely.prepare(boundary)
    records, counts = [], Counter()
    with path.open() as stream:
        if not next(stream).startswith('{"type":"FeatureCollection"'):
            raise ValueError("Expected the retained line-oriented FeatureCollection")
        for line in stream:
            if line.strip() == "]}":
                break
            feature = json.loads(line.strip().removesuffix(","))
            properties = feature["properties"]
            if properties.get("building_part") not in (None, "no"):
                counts["excludedBuildingPartsNationwide"] += 1
                continue
            coordinates = feature["geometry"]["coordinates"]
            # Full footprint bounds, rather than its first vertex, prevent losing
            # buildings that cross a city bounding-box edge.
            all_points = [point for polygon in coordinates for ring in polygon for point in ring]
            if not all_points:
                continue
            xs, ys = zip(*[(point[0], point[1]) for point in all_points])
            if max(xs) < west or min(xs) > east or max(ys) < south or min(ys) > north:
                continue
            geometry = shapely.make_valid(shape(feature["geometry"]))
            parts = list(polygon_parts(geometry))
            if not parts:
                continue
            geometry = unary_union(parts)
            centroid = geometry.centroid
            if not boundary.covers(centroid):
                continue
            height = building_height(properties)
            min_lon, min_lat, max_lon, max_lat = geometry.bounds
            x0, z1 = local(min_lon, min_lat)
            x1, z0 = local(max_lon, max_lat)
            center = local(centroid.x, centroid.y)
            records.append({"globalId": properties["building_id"], "name": properties.get("name"),
                            "geometry": geometry, "center": center, "bounds": [x0, z0, x1, z1],
                            "estimatedBytes": estimated_mesh_bytes(geometry), **height})
            counts[height["source"]] += 1
            counts["minHeightIgnored"] += height["minHeightIgnored"]
    return records, counts


def split_records(records: list[dict], key: str, depth=0):
    if len(records) <= MAX_BUILDINGS and sum(record["estimatedBytes"] for record in records) <= MAX_BYTES:
        yield key, sorted(records, key=lambda record: record["globalId"])
        return
    if len(records) > 1 and depth < 12:
        cx = (min(record["center"][0] for record in records) + max(record["center"][0] for record in records)) / 2
        cz = (min(record["center"][1] for record in records) + max(record["center"][1] for record in records)) / 2
        quadrants = defaultdict(list)
        for record in records:
            quadrants[int(record["center"][0] >= cx) + 2 * int(record["center"][1] >= cz)].append(record)
        if len(quadrants) > 1:
            for quadrant in sorted(quadrants):
                yield from split_records(quadrants[quadrant], f"{key}-q{quadrant}", depth + 1)
            return
    # Coincident centroids and exceptionally detailed individual polygons need
    # a bounded fallback. The latter are split into complete-triangle files.
    chunk, used, index = [], 0, 0
    for record in sorted(records, key=lambda record: record["globalId"]):
        size = record["estimatedBytes"]
        if chunk and (len(chunk) >= MAX_BUILDINGS or used + size > MAX_BYTES):
            yield f"{key}-c{index}", chunk
            chunk, used, index = [], 0, index + 1
        chunk.append(record)
        used += size
    if chunk:
        yield f"{key}-c{index}", chunk


class GroundSampler:
    def __init__(self, metadata: dict, values: np.ndarray):
        self.size, self.step, self.extent = metadata["grid_size"], metadata["grid_step_m"], metadata["extent_m"]
        if metadata["origin"] != ORIGIN:
            raise ValueError("Ground and building origins must match")
        if self.size < 2 or self.step <= 0 or not math.isclose((self.size - 1) * self.step, 2 * self.extent):
            raise ValueError("Ground grid dimensions do not match its extent")
        self.values = np.asarray(values).reshape(self.size, self.size)
        if not np.isfinite(self.values).all():
            raise ValueError("Ground grid contains missing or invalid heights")

    def sample(self, points: np.ndarray) -> np.ndarray:
        points = np.asarray(points, dtype=np.float64).reshape(-1, 2)
        if not np.isfinite(points).all() or np.any(np.abs(points) > self.extent + 1e-7):
            raise ValueError("Building footprint extends outside the retained ground grid")
        cols = np.clip((points[:, 0] + self.extent) / self.step, 0, self.size - 1)
        rows = np.clip((points[:, 1] + self.extent) / self.step, 0, self.size - 1)
        x0 = np.minimum(cols.astype(int), self.size - 2)
        z0 = np.minimum(rows.astype(int), self.size - 2)
        fx, fz = cols - x0, rows - z0
        # Match the fine terrain's NW-SW-NE / NE-SW-SE triangles exactly.
        # Bilinear sampling lifts or sinks vertices on non-planar cells.
        a, b = self.values[z0, x0], self.values[z0, x0 + 1]
        c, d = self.values[z0 + 1, x0], self.values[z0 + 1, x0 + 1]
        return np.where(fx + fz <= 1, a + (b - a) * fx + (c - a) * fz,
                        d + (c - d) * (1 - fx) + (b - d) * (1 - fz))


def projected_polygon(polygon):
    return shapely.orient_polygons(Polygon([local(*point[:2]) for point in polygon.exterior.coords],
                                           [[local(*point[:2]) for point in ring.coords] for ring in polygon.interiors]))


def building_mesh(record: dict, identifier: int, ground: GroundSampler) -> np.ndarray:
    rows = []
    color = [.88, .90, .91] if record["source"] != "unknown" else [.72, .77, .79]
    for geometry in polygon_parts(record["geometry"]):
        polygon = projected_polygon(geometry)
        for triangle in shapely.constrained_delaunay_triangles(polygon).geoms:
            coordinates = np.array(list(triangle.exterior.coords)[:3])
            roof_heights = ground.sample(coordinates) + record["renderHeight"]
            roof_points = np.column_stack((coordinates[:, 0], roof_heights, coordinates[:, 1]))
            normal = np.cross(roof_points[1] - roof_points[0], roof_points[2] - roof_points[0])
            length = np.linalg.norm(normal)
            if length <= 1e-9:
                continue
            normal /= length
            if normal[1] < 0:
                normal *= -1
            for point in roof_points:
                rows.append([*point, *normal, *color, identifier])
        for ring in [polygon.exterior, *polygon.interiors]:
            coordinates = np.asarray(ring.coords)
            elevations = ground.sample(coordinates)
            for index, (a, b) in enumerate(zip(coordinates, coordinates[1:])):
                dx, dz = b[0] - a[0], b[1] - a[1]
                length = math.hypot(dx, dz)
                if length < .001:
                    continue
                normal = [dz / length, 0, -dx / length]
                bottom_a, bottom_b = elevations[index:index + 2] + record["minHeight"]
                top_a, top_b = elevations[index:index + 2] + record["renderHeight"]
                for p, height in [(a, bottom_a), (b, bottom_b), (b, top_b), (a, bottom_a), (b, top_b), (a, top_a)]:
                    rows.append([p[0], height, p[1], *normal, *color, identifier])
    mesh = np.asarray(rows, dtype="<f4").reshape(-1, 10)
    if not len(mesh) or len(mesh) % 3 or not np.isfinite(mesh).all():
        raise ValueError(f"Invalid generated mesh for {record['globalId']}")
    return mesh


def union_bounds(records):
    bounds = [record["bounds"] for record in records]
    return [min(bound[0] for bound in bounds), min(bound[1] for bound in bounds),
            max(bound[2] for bound in bounds), max(bound[3] for bound in bounds)]


def write_tile(output: Path, key: str, records: list[dict], ground: GroundSampler):
    meshes, metadata = [], []
    for identifier, record in enumerate(records, 1):
        meshes.append(building_mesh(record, identifier, ground))
        elevation = float(ground.sample(np.array([record["center"]]))[0])
        metadata.append({"id": identifier, "globalId": record["globalId"], "name": record["name"],
                         "height": record["height"], "renderHeight": record["renderHeight"],
                         "source": record["source"], "levels": record["levels"],
                         "groundElevation": round(elevation, 3), "baseHeight": round(elevation + record["minHeight"], 3),
                         "minHeight": record["minHeight"], "minHeightRaw": record["minHeightRaw"],
                         "minHeightIgnored": record["minHeightIgnored"],
                         "bounds": [round(value, 3) for value in record["bounds"]]})
    mesh = np.concatenate(meshes)
    # Chunk only complete triangles, retaining IDs and globalId metadata across
    # chunks. This fallback covers a single exceptionally complex footprint.
    vertices_per_chunk = MAX_BYTES // 120 * 3
    parts = math.ceil(len(mesh) / vertices_per_chunk)
    for part in range(parts):
        tile_key = key if parts == 1 else f"{key}-mesh{part}"
        values = mesh[part * vertices_per_chunk:(part + 1) * vertices_per_chunk]
        ids = set(values[:, 9].astype(int).tolist())
        retained = [building for building in metadata if building["id"] in ids]
        raw = values.tobytes()
        compressed = gzip.compress(raw, compresslevel=9, mtime=0)
        filename = f"{tile_key}.bin.gz"
        (output / filename).write_bytes(compressed)
        meta_name = f"{tile_key}.json.gz"
        document = {"origin": ORIGIN, "key": tile_key, "vertexCount": len(values), "buildings": retained}
        meta_bytes = (json.dumps(document, ensure_ascii=False, separators=(",", ":")) + "\n").encode()
        meta_compressed = gzip.compress(meta_bytes, compresslevel=9, mtime=0)
        (output / meta_name).write_bytes(meta_compressed)
        yield {"key": tile_key, "bounds": [round(value, 3) for value in union_bounds(retained)],
               "url": f"data/buildings/{filename}", "metadataUrl": f"data/buildings/{meta_name}",
               "byteLength": len(raw), "compressedByteLength": len(compressed), "vertexCount": len(values),
               "buildingCount": len(retained), "sha256": hashlib.sha256(compressed).hexdigest(),
               "uncompressedSha256": hashlib.sha256(raw).hexdigest(),
               "metadataSha256": hashlib.sha256(meta_bytes).hexdigest(),
               "metadataCompressedSha256": hashlib.sha256(meta_compressed).hexdigest(),
               "metadataByteLength": len(meta_bytes), "metadataCompressedByteLength": len(meta_compressed)}


def self_test():
    import unittest

    class Checks(unittest.TestCase):
        def test_height_sources_and_minimum(self):
            self.assertEqual(building_height({"height_m": 10, "min_height_raw": "6 ft"})["minHeight"], 1.8288000000000002)
            self.assertEqual(building_height({"building_levels_raw": "4"})["height"], 12)
            self.assertEqual(building_height({"min_height_raw": "5"})["height"], None)
            self.assertEqual(building_height({"height_m": 8, "min_height_raw": "10"})["minHeight"], 0)

        def test_grid_sampling_and_edges(self):
            ground = GroundSampler({"origin": ORIGIN, "grid_size": 2, "grid_step_m": 2, "extent_m": 1}, np.array([0, 2, 4, 6]))
            np.testing.assert_allclose(ground.sample([[-1, -1], [0, 0], [1, 1]]), [0, 3, 6])
            with self.assertRaises(ValueError):
                ground.sample([[2, 0]])
            warped = GroundSampler({"origin": ORIGIN, "grid_size": 2, "grid_step_m": 2, "extent_m": 1}, np.array([0, 2, 4, 10]))
            np.testing.assert_allclose(warped.sample([[0, 0], [.5, .5]]), [3, 6.5])

        def test_partition_caps_and_coincident_centroids(self):
            records = [{"globalId": f"way/{index}", "center": [0, 0], "estimatedBytes": 6000} for index in range(1801)]
            tiles = list(split_records(records, "test"))
            self.assertEqual(sum(len(records) for _, records in tiles), 1801)
            self.assertTrue(all(len(records) <= MAX_BUILDINGS and sum(record["estimatedBytes"] for record in records) <= MAX_BYTES for _, records in tiles))

        def test_roof_hole_and_ground_contact(self):
            outer = [(126.978, 37.5665), (126.9781, 37.5665), (126.9781, 37.5666), (126.978, 37.5666)]
            hole = [(126.97802, 37.56652), (126.97808, 37.56652), (126.97808, 37.56658), (126.97802, 37.56658)]
            record = {"geometry": Polygon(outer, [hole]), "globalId": "way/test", **building_height({"height_m": 9, "min_height_raw": "3"})}
            ground = GroundSampler({"origin": ORIGIN, "grid_size": 3, "grid_step_m": 100, "extent_m": 100}, np.full(9, 20))
            mesh = building_mesh(record, 7, ground)
            self.assertEqual(mesh.nbytes, estimated_mesh_bytes(record["geometry"]))
            self.assertEqual(mesh[:, 1].min(), 23)
            self.assertEqual(mesh[:, 1].max(), 29)
            roof = mesh.reshape(-1, 3, 10)
            roof = roof[np.all(roof[:, :, 4] > .9, axis=1)]
            area = 0
            for triangle in roof:
                a = triangle[1, [0, 2]] - triangle[0, [0, 2]]
                b = triangle[2, [0, 2]] - triangle[0, [0, 2]]
                area += abs(a[0] * b[1] - a[1] * b[0]) / 2
            self.assertAlmostEqual(area, projected_polygon(record["geometry"]).area, places=3)
            self.assertTrue(np.all(mesh[:, 9] == 7))

    result = unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Checks))
    return 0 if result.wasSuccessful() else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    start = time.monotonic()
    pbf = args.source / "raw/osm/south-korea-261009.osm.pbf"
    boundary = seoul_boundary(pbf)
    args.output.mkdir(parents=True, exist_ok=True)
    boundary_document = {"type": "Feature", "properties": {"name": "서울특별시", "osmRelationId": BOUNDARY_RELATION,
                         "snapshot": SNAPSHOT, "source": "© OpenStreetMap contributors / Geofabrik", "license": "ODbL 1.0"}, "geometry": mapping(boundary)}
    (args.output / "boundary.geojson").write_text(json.dumps(boundary_document, ensure_ascii=False, separators=(",", ":")) + "\n")
    print("Extracting Seoul building footprints from retained national GeoJSON…", flush=True)
    records, counts = extract_buildings(args.source / "processed/buildings.geojson", boundary)
    print(json.dumps({"buildings": len(records), "counts": counts, "extractionSeconds": round(time.monotonic() - start, 2)}, ensure_ascii=False), flush=True)
    ground_metadata = json.loads((args.output / "ground-grid.json").read_text())
    ground = GroundSampler(ground_metadata, np.fromfile(args.output / "ground-grid.bin", dtype="<f4"))
    target = args.output / "buildings"
    target.mkdir(exist_ok=True)
    # Clear only this script's own previous generated tile files. The catalog
    # is written last; failed generation never advertises an incomplete result.
    for pattern in ("x*.bin.gz", "x*.json", "x*.json.gz"):
        for existing in target.glob(pattern):
            existing.unlink()
    cells = defaultdict(list)
    for record in records:
        x, z = record["center"]
        cells[(math.floor(x / CELL_METERS), math.floor(z / CELL_METERS))].append(record)
    tiles = []
    for index, ((x, z), members) in enumerate(sorted(cells.items())):
        for key, batch in split_records(members, f"x{x}-z{z}"):
            for tile in write_tile(target, key, batch, ground):
                tile["gpuId"] = 100000 + len(tiles)
                tiles.append(tile)
        if index % 50 == 0:
            print(f"Generated {index + 1}/{len(cells)} cells, {len(tiles)} bounded tiles…", flush=True)
    unique_ids = set()
    for tile in tiles:
        document = json.loads(gzip.decompress((args.output / tile["metadataUrl"].removeprefix("data/")).read_bytes()))
        unique_ids.update(building["globalId"] for building in document["buildings"])
        if tile["byteLength"] > MAX_BYTES or tile["buildingCount"] > MAX_BUILDINGS:
            raise ValueError("Generated tile exceeds its declared budget")
    if len(unique_ids) != len(records):
        raise ValueError("Catalog building membership changed during mesh partitioning")
    catalog = {"version": "beta_2", "origin": ORIGIN, "snapshot": SNAPSHOT, "totalBuildings": len(records),
               "counts": {"registered": counts["OSM height"], "estimated": counts["building:levels"], "unknown": counts["unknown"],
                          "minHeightIgnored": counts["minHeightIgnored"]},
               "bounds": list(boundary.bounds), "boundaryUrl": "data/boundary.geojson", "osmBoundaryRelationId": BOUNDARY_RELATION,
               "membershipPolicy": "Repaired footprint centroid covered by the OSM Seoul administrative boundary; footprints are not clipped at that boundary.",
               "buildingPartsIncluded": False, "cellSizeMeters": CELL_METERS, "maxTileBuildings": MAX_BUILDINGS,
               "maxTileBytes": MAX_BYTES, "source": "© OpenStreetMap contributors / Geofabrik", "license": "ODbL 1.0",
               "sourceUrl": "https://download.geofabrik.de/asia/south-korea.html",
               "heightPolicy": "OSM height tag; otherwise building:levels × 3 m; otherwise a 1.5 m unknown-height display marker. OSM heights are contributed tags, not official surveyed heights.",
               "groundPolicy": "Per-footprint-vertex fine 30m triangle interpolation of estimated DSM-derived ground plus relative roof/min_height. Uses the same diagonal as displayed fine terrain. Roofs follow estimated terrain; long footprint edges can still cross multiple ground cells.",
               "boundarySha256": hashlib.sha256((args.output / "boundary.geojson").read_bytes()).hexdigest(),
               "groundGridSha256": hashlib.sha256((args.output / "ground-grid.bin").read_bytes()).hexdigest(),
               "groundGridMetadataSha256": hashlib.sha256((args.output / "ground-grid.json").read_bytes()).hexdigest(),
               "totalVertexCount": sum(tile["vertexCount"] for tile in tiles), "totalByteLength": sum(tile["byteLength"] for tile in tiles),
               "totalCompressedByteLength": sum(tile["compressedByteLength"] for tile in tiles),
               "metadataCompression": "gzip", "totalMetadataByteLength": sum(tile["metadataByteLength"] for tile in tiles),
               "totalMetadataCompressedByteLength": sum(tile["metadataCompressedByteLength"] for tile in tiles), "tiles": tiles}
    (args.output / "buildings-catalog.json").write_text(json.dumps(catalog, ensure_ascii=False, separators=(",", ":")) + "\n")
    print(json.dumps({"buildings": len(records), "tiles": len(tiles), "vertices": catalog["totalVertexCount"],
                      "bytes": catalog["totalByteLength"], "compressedBytes": catalog["totalCompressedByteLength"],
                      "seconds": round(time.monotonic() - start, 2)}, ensure_ascii=False), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

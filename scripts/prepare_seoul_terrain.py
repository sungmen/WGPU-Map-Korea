#!/usr/bin/env python3
"""Generate Seoul's common estimated ground grid, gzip wgpu LODs and RGB DEMs.

All heights come from retained Copernicus GLO-30 DSM data. The ground filter is
an estimate, not a surveyed bare-earth DTM. Every mesh/DEM uses one shared grid
and height exaggeration 1. Local X points east and Z points south.
"""
from __future__ import annotations

import argparse
import gzip
import json
import math
from pathlib import Path
import struct
import time
import zlib

import numpy as np
import rasterio

ROOT = Path(__file__).resolve().parents[1]
ORIGIN = {"lon": 126.978, "lat": 37.5665}
EXTENT = 23040
TILE_SIZE = 3840
GRID_STEP = 30
PAD = 8
RADIUS = 6371008.8
SCALE = 1 / (2 * math.pi * RADIUS * math.cos(math.radians(ORIGIN["lat"])))
OX = (ORIGIN["lon"] + 180) / 360
OY = (1 - math.log(math.tan(math.pi / 4 + math.radians(ORIGIN["lat"]) / 2)) / math.pi) / 2
ATTRIBUTION = (
    "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and "
    "© Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by "
    "the European Union and ESA; all rights reserved"
)
SOURCE_URL = "https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM"
HEIGHT_TYPE = (
    "Estimated ground from Copernicus GLO-30 DSM: 5x5 morphological opening "
    "at 30 m, followed by weighted 3x3 smoothing, capped at source DSM. "
    "Not a surveyed bare-earth DTM; vegetation and building residuals remain."
)


def lnglat(x, z):
    """Convert local meters using the same convention as dist/projection.js."""
    lon = (OX + np.asarray(x) * SCALE) * 360 - 180
    lat = np.degrees(np.arctan(np.sinh(math.pi * (1 - 2 * (OY + np.asarray(z) * SCALE)))))
    return lon, lat


def shared_ground(source_file: Path):
    axis = np.arange(-EXTENT - PAD * GRID_STEP, EXTENT + (PAD + 1) * GRID_STEP, GRID_STEP)
    x, z = np.meshgrid(axis, axis)
    lon, lat = lnglat(x, z)
    with rasterio.open(source_file) as source:
        # Read a small geographic window, keeping the original neighboring
        # pixels for bilinear interpolation across the E126/E127 boundary.
        crop = rasterio.windows.from_bounds(
            float(lon.min()), float(lat.min()), float(lon.max()), float(lat.max()), source.transform
        )
        window = rasterio.windows.Window(
            math.floor(crop.col_off) - 2,
            math.floor(crop.row_off) - 2,
            math.ceil(crop.width) + 5,
            math.ceil(crop.height) + 5,
        )
        pixels = source.read(1, window=window)
        transform = source.window_transform(window)
        col = (lon - transform.c) / transform.a - 0.5
        row = (lat - transform.f) / transform.e - 0.5
        if np.any(col < 0) or np.any(row < 0) or np.any(col >= pixels.shape[1] - 1) or np.any(row >= pixels.shape[0] - 1):
            raise ValueError("Ground sample falls outside retained source raster window")
        a, b = col.astype(int), row.astype(int)
        fx, fz = col - a, row - b
        neighbors = (pixels[b, a], pixels[b, a + 1], pixels[b + 1, a], pixels[b + 1, a + 1])
        if any(not np.isfinite(v).all() for v in neighbors):
            raise ValueError("Missing DSM elevation must not become a zero-height sample")
        if source.nodata is not None and np.isfinite(source.nodata) and any(np.any(v == source.nodata) for v in neighbors):
            raise ValueError("Ground sample contains source nodata")
        raw = (
            neighbors[0] * (1 - fx) * (1 - fz)
            + neighbors[1] * fx * (1 - fz)
            + neighbors[2] * (1 - fx) * fz
            + neighbors[3] * fx * fz
        ).astype("<f4")
    def morph(values, minimum):
        padded = np.pad(values, 2, mode="edge")
        windows = np.lib.stride_tricks.sliding_window_view(padded, (5, 5))
        return (windows.min if minimum else windows.max)(axis=(-1, -2))
    opened = morph(morph(raw, True), False)
    padded = np.pad(opened, 1, mode="edge")
    smooth = sum(
        padded[a:a + opened.shape[0], b:b + opened.shape[1]] * weight
        for a, b, weight in (
            (0, 0, 1), (0, 1, 2), (0, 2, 1),
            (1, 0, 2), (1, 1, 4), (1, 2, 2),
            (2, 0, 1), (2, 1, 2), (2, 2, 1),
        )
    ) / 16
    return np.minimum(smooth, raw)[PAD:-PAD, PAD:-PAD].astype("<f4")


def sample_grid(grid, x, z):
    size = grid.shape[0]
    col = np.clip((np.asarray(x) + EXTENT) / GRID_STEP, 0, size - 1)
    row = np.clip((np.asarray(z) + EXTENT) / GRID_STEP, 0, size - 1)
    a, b = np.minimum(col.astype(int), size - 2), np.minimum(row.astype(int), size - 2)
    fx, fz = col - a, row - b
    return (
        grid[b, a] * (1 - fx) * (1 - fz)
        + grid[b, a + 1] * fx * (1 - fz)
        + grid[b + 1, a] * (1 - fx) * fz
        + grid[b + 1, a + 1] * fx * fz
    )


def mesh_for(grid, normals, col, row, step):
    stride = step // GRID_STEP
    start_x, start_z = col * TILE_SIZE - EXTENT, row * TILE_SIZE - EXTENT
    start_col, start_row = col * TILE_SIZE // GRID_STEP, row * TILE_SIZE // GRID_STEP
    end_col, end_row = start_col + TILE_SIZE // GRID_STEP, start_row + TILE_SIZE // GRID_STEP
    h = grid[start_row:end_row + 1:stride, start_col:end_col + 1:stride]
    normal = normals[start_row:end_row + 1:stride, start_col:end_col + 1:stride]
    x, z = np.meshgrid(np.arange(start_x, start_x + TILE_SIZE + 1, step), np.arange(start_z, start_z + TILE_SIZE + 1, step))
    vertices = np.zeros((*h.shape, 10), dtype="<f4")
    vertices[..., 0] = x
    vertices[..., 1] = h
    vertices[..., 2] = z
    vertices[..., 3:6] = normal
    # Neutral ground material; transparency remains a runtime wgpu setting.
    t = np.clip(h / 800, 0, 1)[..., None]
    vertices[..., 6:9] = np.array([0.38, 0.52, 0.43]) * (1 - t) + np.array([0.64, 0.62, 0.51]) * t
    vertices[..., 9] = -1
    return np.stack((
        vertices[:-1, :-1], vertices[1:, :-1], vertices[:-1, 1:],
        vertices[:-1, 1:], vertices[1:, :-1], vertices[1:, 1:],
    ), axis=2).astype("<f4").reshape(-1, 10)


def write_png(path, heights):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)
    encoded = np.rint((heights + 10000) * 10).astype("uint32")
    rgb = np.stack(((encoded >> 16) & 255, (encoded >> 8) & 255, encoded & 255), axis=-1).astype("uint8")
    scan = b"".join(b"\0" + line.tobytes() for line in rgb)
    content = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 256, 256, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(scan, 9)) + chunk(b"IEND", b"")
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)


def make_dems(grid, out):
    keys = []
    # Requests outside retained tiles use an explicitly zero-height DEM.
    write_png(out / "terrain/dem/flat.png", np.zeros((256, 256), dtype="float32"))
    for zoom in range(10, 14):
        n = 2 ** zoom
        for tx in range(math.floor((OX - EXTENT * SCALE) * n), math.floor((OX + EXTENT * SCALE) * n) + 1):
            for ty in range(math.floor((OY - EXTENT * SCALE) * n), math.floor((OY + EXTENT * SCALE) * n) + 1):
                mx, mz = np.meshgrid((tx + (np.arange(256) + 0.5) / 256) / n, (ty + (np.arange(256) + 0.5) / 256) / n)
                x, z = (mx - OX) / SCALE, (mz - OY) / SCALE
                heights = sample_grid(grid, x, z)
                # Outside the explicitly bounded beta extent there is no
                # surveyed geometry. A short edge transition avoids cliffs.
                distance = np.minimum(EXTENT - np.abs(x), EXTENT - np.abs(z))
                t = np.clip(distance / 180, 0, 1)
                heights *= t * t * (3 - 2 * t)
                key = f"{zoom}/{tx}/{ty}"
                write_png(out / "terrain/dem" / str(zoom) / str(tx) / f"{ty}.png", heights)
                keys.append(key)
    (out / "terrain/dem-keys.json").write_text(json.dumps({
        "keys": keys, "minzoom": 10, "maxzoom": 13,
        "tileSize": 256, "encoding": "mapbox", "bounds": geographic_bounds(),
        "url": "data/terrain/dem/{z}/{x}/{y}.png", "exaggeration": 1,
        "fallback_url": "data/terrain/dem/flat.png",
        "edge_blend_m": 180, "height_type": HEIGHT_TYPE,
    }, ensure_ascii=False, indent=2) + "\n")
    return len(keys)


def geographic_bounds():
    west, north = lnglat(-EXTENT, -EXTENT)
    east, south = lnglat(EXTENT, EXTENT)
    return [float(west), float(south), float(east), float(north)]


def generate(source_file, out, skip_dem=False):
    started = time.monotonic()
    out.mkdir(parents=True, exist_ok=True)
    (out / "terrain").mkdir(exist_ok=True)
    grid = shared_ground(source_file)
    metadata = {
        "name": "서울 beta_2 추정 지면", "origin": ORIGIN, "extent_m": EXTENT,
        "grid": {"columns": grid.shape[1], "rows": grid.shape[0], "step_m": GRID_STEP},
        "grid_size": grid.shape[0], "grid_step_m": GRID_STEP,
        "bounds": geographic_bounds(), "minimum_m": float(grid.min()), "maximum_m": float(grid.max()),
        "height_type": HEIGHT_TYPE, "vertical_datum": "EGM2008", "exaggeration": 1,
        "source_file": "../data/south-korea/processed/terrain.vrt",
        "source_url": SOURCE_URL, "attribution": ATTRIBUTION,
        "row_order": "north-to-south", "first_x_m": -EXTENT, "first_z_m": -EXTENT,
        "format": "little-endian float32, row-major", "byteLength": grid.nbytes,
    }
    (out / "ground-grid.bin").write_bytes(grid.tobytes())
    (out / "ground-grid.json").write_text(json.dumps(metadata, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps({"ground_ready": str(out / "ground-grid.bin"), "shape": grid.shape, "seconds": round(time.monotonic() - started, 2)}), flush=True)
    dz, dx = np.gradient(grid, GRID_STEP)
    normals = np.stack((-dx, np.ones_like(dx), -dz), axis=-1)
    normals /= np.linalg.norm(normals, axis=-1, keepdims=True)
    tiles = []
    mesh_bytes = 0
    for row in range(2 * EXTENT // TILE_SIZE):
        for col in range(2 * EXTENT // TILE_SIZE):
            key = f"{col}-{row}"
            item = {"key": key, "gpuId": 1000 + len(tiles), "bounds": [
                col * TILE_SIZE - EXTENT, row * TILE_SIZE - EXTENT,
                (col + 1) * TILE_SIZE - EXTENT, (row + 1) * TILE_SIZE - EXTENT,
            ], "lods": {}}
            for level, step in (("coarse", 120), ("medium", 60), ("fine", 30)):
                mesh = mesh_for(grid, normals, col, row, step)
                # Deterministic gzip (mtime=0), not HTTP Content-Encoding.
                blob = gzip.compress(mesh.tobytes(), compresslevel=6, mtime=0)
                path = out / "terrain" / f"{key}-{level}.bin.gz"
                path.write_bytes(blob)
                mesh_bytes += len(blob)
                item["lods"][level] = {
                    "url": f"data/terrain/{path.name}", "byteLength": mesh.nbytes,
                    "compressedByteLength": len(blob), "vertexCount": len(mesh), "step": step,
                }
            tiles.append(item)
        print(json.dumps({"tile_rows_done": row + 1, "mesh_mib": round(mesh_bytes / 1048576, 2)}), flush=True)
    catalog = {
        "origin": ORIGIN, "bounds": geographic_bounds(), "local_bounds": [-EXTENT, -EXTENT, EXTENT, EXTENT],
        "tile_size_m": TILE_SIZE, "tiles": tiles, "height_type": HEIGHT_TYPE,
        "vertical_datum": "EGM2008", "exaggeration": 1, "source_url": SOURCE_URL,
        "source_resolution": "1 arc-second (nominal 30 m)", "attribution": ATTRIBUTION,
        "compression": "gzip files; browser DecompressionStream('gzip') before Float32 upload",
    }
    (out / "terrain-catalog.json").write_text(json.dumps(catalog, ensure_ascii=False, separators=(",", ":")) + "\n")
    dem_count = 0 if skip_dem else make_dems(grid, out)
    print(json.dumps({"tiles": len(tiles), "mesh_mib": round(mesh_bytes / 1048576, 2), "dem_tiles": dem_count, "seconds": round(time.monotonic() - started, 2)}), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT.parent / "data/south-korea/processed/terrain.vrt")
    parser.add_argument("--out", type=Path, default=ROOT / "dist/beta_2/data")
    parser.add_argument("--skip-dem", action="store_true")
    args = parser.parse_args()
    generate(args.source, args.out, args.skip_dem)

"""Match local VWorld GIS building shapefiles to the published OSM footprint index."""

import argparse
from collections import Counter
from contextlib import ExitStack
from itertools import islice
import json
import math
from pathlib import Path
import sqlite3
from statistics import median
from zipfile import ZipFile

import numpy as np
from pyproj import CRS, Transformer
import shapefile
import shapely
from shapely.geometry import shape

WORLD_WIDTH = 2 * math.pi * 6378137
MIN_IOU = .60
HEIGHT_FIELDS = ("A16", "HEIGHT", "HG")


def report(path, document):
    path.write_text(json.dumps(document, ensure_ascii=False, allow_nan=False, separators=(",", ":")) + "\n",
                    encoding="utf-8")


def height(value):
    try:
        number = float(value)
    except (TypeError, ValueError):
        return None
    return number if math.isfinite(number) and number > 0 else None


def open_osm(index):
    with sqlite3.connect(index.resolve().as_uri() + "?mode=ro", uri=True) as database:
        source = database.execute("SELECT value FROM meta WHERE key='source'").fetchone()[0]
        ids, direct, levels, geometry = [], {}, {}, []
        rows = database.execute("SELECT gid,geometry,properties FROM buildings ORDER BY gid")
        for batch in iter(lambda: list(islice(rows, 8192)), []):
            offset = len(ids)
            ids.extend(row[0] for row in batch)
            geometry.extend(shapely.transform(
                shapely.from_geojson([row[1] for row in batch]),
                lambda xy: (xy - .5) * [WORLD_WIDTH, -WORLD_WIDTH],
            ))
            for i, (_, _, raw) in enumerate(batch, offset):
                props = json.loads(raw)
                recorded = height(props.get("height"))
                if props["source"] == "OSM height" and recorded is not None:
                    direct[i] = recorded
                    levels[i] = height(props.get("levels"))
    geometries = np.asarray(geometry, dtype=object)
    if not len(ids):
        raise ValueError("Expected a populated OSM footprint index")
    invalid = ~shapely.is_valid(geometries)
    geometries[invalid] = shapely.make_valid(geometries[invalid])
    unusable = ~np.isin(shapely.get_type_id(geometries), (3, 6)) | (shapely.area(geometries) <= 0)
    geometries[unusable] = None
    return source, ids, direct, levels, geometries, int(invalid.sum()), int(unusable.sum())


def shapefiles(root):
    for path in sorted(root.rglob("*")):
        if path.suffix.lower() == ".shp":
            yield str(path.relative_to(root)), path, None
        if path.suffix.lower() == ".zip":
            with ZipFile(path) as archive:
                for member in archive.namelist():
                    if member.lower().endswith(".shp"):
                        yield f"{path.relative_to(root)}!{member}", path, member


def registered_shapes(path, member):
    with ExitStack() as stack:
        if member is None:
            projection = path.with_suffix(".prj").read_bytes()
            reader = stack.enter_context(shapefile.Reader(path, encodingErrors="replace"))
        else:
            archive = stack.enter_context(ZipFile(path))
            catalog = {name.lower(): name for name in archive.namelist()}
            stem = member.lower().removesuffix(".shp")
            projection = archive.read(catalog[stem + ".prj"])
            reader = stack.enter_context(shapefile.Reader(
                shp=stack.enter_context(archive.open(member)),
                dbf=stack.enter_context(archive.open(catalog[stem + ".dbf"])),
                encodingErrors="replace",
            ))
        crs = CRS.from_wkt(projection.decode("utf-8-sig"))
        projection = Transformer.from_crs(crs, "EPSG:3857", always_xy=True)
        fields = {field[0].upper(): field[0] for field in reader.fields[1:]}
        selected = [fields[key] for key in HEIGHT_FIELDS if key in fields]
        if len(selected) != 1:
            raise ValueError(f"Cannot identify one building height column in {member or path.name}")
        level_field = fields.get("A26")
        if level_field is not None:
            selected.append(level_field)
        for row in reader.iterShapeRecords(fields=selected):
            try:
                geometry = shape(row.shape.__geo_interface__)
            except ValueError:
                geometry = None
            levels = height(row.record[level_field]) if level_field is not None else None
            yield geometry, height(row.record[selected[0]]), levels, projection


def scan(tree, areas, shapes, matched, ambiguous):
    counts = Counter()
    for batch in iter(lambda: list(islice(shapes, 2048)), []):
        counts["rows"] += len(batch)
        counts["positiveHeightRows"] += sum(row[1] is not None for row in batch)
        projection = batch[0][3]
        official = shapely.transform([row[0] for row in batch], projection.transform, interleaved=False)
        invalid = ~shapely.is_valid(official)
        repair = invalid & ~shapely.is_missing(official) & np.isfinite(shapely.bounds(official)).all(axis=1)
        official[repair] = shapely.make_valid(official[repair])
        official_areas = shapely.area(official)
        good = np.flatnonzero(np.isin(shapely.get_type_id(official), (3, 6)) & (official_areas > 0))
        counts["unusableGeometryRows"] += len(batch) - len(good)
        incoming, old = tree.query(official[good], predicate="intersects")
        incoming = good[incoming]
        shared = shapely.area(shapely.intersection(official[incoming], tree.geometries[old]))
        qualifies = shared >= MIN_IOU * (official_areas[incoming] + areas[old] - shared)
        incoming, old = incoming[qualifies], old[qualifies]
        incoming_counts = np.bincount(incoming, minlength=len(batch))
        for feature, osm in zip(incoming.tolist(), old.tolist()):
            if incoming_counts[feature] != 1 or osm in matched:
                ambiguous.add(osm)
            matched[osm] = batch[feature][1:3]
    return counts


def major_difference(first, second, minimum_difference):
    lower, higher = sorted((first, second))
    return higher - lower >= minimum_difference and higher >= 2 * lower


def height_conflicts(candidates, direct, levels):
    conflicts = {}
    for i in direct.keys() & candidates.keys():
        public_height, public_levels = candidates[i]
        osm_height, osm_levels = direct[i], levels[i]
        if (public_levels is not None and osm_levels is not None
                and (public_height > osm_height) == (public_levels > osm_levels)
                and major_difference(public_height, osm_height, 10)
                and major_difference(public_levels, osm_levels, 3)):
            conflicts[i] = {"osmHeight": osm_height, "officialHeight": public_height,
                            "osmLevels": osm_levels, "officialLevels": public_levels}
    return conflicts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shp-directory", required=True, type=Path)
    parser.add_argument("--index", required=True, type=Path)
    parser.add_argument("--report", required=True, type=Path)
    args = parser.parse_args()
    layers = list(shapefiles(args.shp_directory))
    if not layers:
        parser.error("Expected VWorld full SHP files or ZIP archives")
    source, ids, direct, levels, geometry, invalid_osm, unusable_osm = open_osm(args.index)
    tree = shapely.STRtree(geometry)
    areas = shapely.area(geometry)
    counts, matched, ambiguous = {}, {}, set()
    for name, path, member in layers:
        if Path(member or path.name).stem.upper().startswith("CH_"):
            parser.error(f"Use monthly full files rather than change-only files: {name}")
        counts[name] = scan(tree, areas, registered_shapes(path, member), matched, ambiguous)
        print(name, dict(counts[name]), flush=True)
    unique = matched.keys() - ambiguous
    candidates = {i: matched[i] for i in unique if matched[i][0] is not None}
    conflicts = height_conflicts(candidates, direct, levels)
    positive = {i: values[0] for i, values in candidates.items() if i not in conflicts}
    differences = [candidates[i][0] - direct[i] for i in direct.keys() & candidates.keys()]
    absolute = sorted(map(abs, differences))
    stats = {
        "osmFootprints": len(ids), "osmDirectHeight": len(direct), "minimumIoU": MIN_IOU,
        "invalidOsmGeometry": invalid_osm, "unusableOsmGeometry": unusable_osm,
        "oneToOne": len(unique), "ambiguousOsm": len(ambiguous), "heightApplied": len(positive),
        "heightConflictsRetained": len(conflicts),
        "retainingExistingHeight": len(ids) - len(positive),
        "oneToOneRate": len(unique) / len(ids), "heightAppliedRate": len(positive) / len(ids),
        "matchedOsmDirectHeight": len(absolute),
        "medianSignedMeters": median(differences) if differences else None,
        "medianAbsoluteMeters": median(absolute) if absolute else None,
        "p90AbsoluteMeters": absolute[math.ceil(.9 * len(absolute)) - 1] if absolute else None,
        "withinOneMeter": sum(value <= 1 for value in absolute),
        "atLeastFiveMeters": sum(value >= 5 for value in absolute),
        "maximumAbsoluteMeters": absolute[-1] if absolute else None,
        "maximumAppliedAbsoluteMeters": max((abs(positive[i] - direct[i])
                                             for i in direct.keys() & positive.keys()), default=None),
    }
    for name, count in stats.items():
        print(name, count)
    report(args.report, {"osmSourceSha256": source, "officialLayers": counts, "stats": stats,
                         "heightConflicts": {ids[i]: entry for i, entry in sorted(conflicts.items())},
                         "matches": {ids[i]: {"height": h} for i, h in sorted(positive.items())}})


if __name__ == "__main__":
    main()

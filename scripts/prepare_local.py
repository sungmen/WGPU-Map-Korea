#!/usr/bin/env python3
"""Build a small real-data scene around an OSM subway station."""
from array import array
from collections import Counter
import json
import math
from pathlib import Path
import re
import sys

import shapely
from shapely.geometry import Polygon, box

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT.parent / 'data/south-korea'
OUT = ROOT / 'dist/data'
OUT.mkdir(parents=True, exist_ok=True)
LON, LAT = 126.9779692, 37.5662952  # OSM station node 0.
MX, MY = 111320 * math.cos(math.radians(LAT)), 111320
LIMIT = 1100
CLIP = box(-LIMIT, -LIMIT, LIMIT, LIMIT)
CIRCUMFERENCE = 2 * math.pi * 6371008.8  # Same sphere as MapLibre.
SCALE = 1 / (CIRCUMFERENCE * math.cos(math.radians(LAT)))
ORIGIN_X = (LON + 180) / 360
ORIGIN_Y = (1 - math.log(math.tan(math.pi / 4 + math.radians(LAT) / 2)) / math.pi) / 2
vertices = array('f')
buildings = []
counts = Counter()


def local(coordinate):
    # X east, Y height, Z south, a right-handed world for the camera.
    x = (coordinate[0] + 180) / 360
    y = (1 - math.log(math.tan(math.pi / 4 + math.radians(coordinate[1]) / 2)) / math.pi) / 2
    return [(x - ORIGIN_X) / SCALE, (y - ORIGIN_Y) / SCALE]


def polygon_mesh(polygon, height, color, identifier, base=0.0, walls=True):
    if polygon.is_empty or polygon.area < 0.1:
        return
    if polygon.geom_type != 'Polygon':
        for component in getattr(polygon, 'geoms', []):
            polygon_mesh(component, height, color, identifier, base, walls)
        return
    polygon = shapely.orient_polygons(polygon)
    for triangle in shapely.constrained_delaunay_triangles(polygon).geoms:
        coords = list(triangle.exterior.coords)[:3]
        for x,z in coords:
            vertices.extend([x,height,z, 0,1,0, *color, identifier])
    if not walls:
        return
    for ring in [polygon.exterior, *polygon.interiors]:
        coords = list(ring.coords)
        for a,b in zip(coords, coords[1:]):
            dx, dz = b[0]-a[0], b[1]-a[1]
            length = math.hypot(dx,dz)
            if length < 0.001:
                continue
            normal = [dz/length, 0, -dx/length]
            for p,y in [(a,base),(b,base),(b,height),(a,base),(b,height),(a,height)]:
                vertices.extend([p[0],y,p[1], *normal, *color, identifier])


print('Extracting building footprints…',flush=True)
with (SOURCE/'processed/buildings.geojson').open() as source:
    next(source)
    for line in source:
        if line.strip()==']}':
            break
        feature=json.loads(line.strip().removesuffix(','))
        props=feature['properties']
        if props.get('building_part') not in (None,'no'):
            continue
        polygons=[]
        for coordinates in feature['geometry']['coordinates']:
            first=coordinates[0][0]
            if abs((first[0]-LON)*MX)>LIMIT+250 or abs((first[1]-LAT)*MY)>LIMIT+250:
                continue
            polygons.append(Polygon([local(p) for p in coordinates[0]], [[local(p) for p in ring] for ring in coordinates[1:]]))
        if not polygons:
            continue
        polygons=[shapely.make_valid(p).intersection(CLIP) for p in polygons]
        polygons=[p for p in polygons if not p.is_empty and p.area>=2]
        if not polygons:
            continue
        registered=props.get('height_m')
        raw_levels=props.get('building_levels_raw') or ''
        levels=float(raw_levels) if re.fullmatch(r'\d+(?:\.\d+)?',raw_levels) and 0<float(raw_levels)<=150 else None
        if registered is not None:
            height,kind=float(registered),'registered'
        elif levels is not None:
            height,kind=levels*3.0,'estimated'
        else:
            height,kind=1.5,'unknown'  # Display marker only; excluded from statistics.
        identifier=len(buildings)+1
        color=[0.88,0.90,0.91] if kind!='unknown' else [0.72,0.77,0.79]
        valid_polygons=[]
        for geometry in polygons:
            parts=[geometry] if geometry.geom_type=='Polygon' else [p for p in geometry.geoms if p.geom_type=='Polygon']
            for polygon in parts:
                polygon_mesh(polygon,height,color,identifier)
                valid_polygons.append([[ [round(x,2),round(z,2)] for x,z in ring.coords] for ring in [polygon.exterior,*polygon.interiors]])
        if not valid_polygons:
            continue
        all_points=[p for polygon in valid_polygons for p in polygon[0]]
        bounds=[min(p[0] for p in all_points),min(p[1] for p in all_points),max(p[0] for p in all_points),max(p[1] for p in all_points)]
        buildings.append(dict(id=identifier,source_id=props['building_id'],name=props.get('name'),kind=kind,
                              height=round(height,2) if kind!='unknown' else None,levels=levels,
                              bounds=bounds,polygons=valid_polygons,source='OSM height' if kind=='registered' else 'levels × 3.0m' if kind=='estimated' else None))
        counts[kind]+=1
if sys.byteorder!='little':
    vertices.byteswap()
(OUT/'scene.bin').write_bytes(vertices.tobytes())
metadata=dict(title='기준역 주변',center=dict(lon=LON,lat=LAT,osm_station_id=0),extent_m=LIMIT,
              snapshot='2026-10-09',floor_height_m=3.0,buildings=buildings,
              counts=dict(counts),vertices=len(vertices)//10,mercator_units_per_meter=SCALE,
              source='© OpenStreetMap contributors / Geofabrik',license='ODbL 1.0',
              projection='Normalized Web Mercator relative to center, divided by mercator_units_per_meter; X east, Y up, Z south. Flat ground.')
(OUT/'local.json').write_text(json.dumps(metadata,ensure_ascii=False,separators=(',',':'))+'\n')
print(json.dumps(dict(counts=counts,buildings=len(buildings),vertices=len(vertices)//10,mesh_bytes=len(vertices)*4),ensure_ascii=False),flush=True)

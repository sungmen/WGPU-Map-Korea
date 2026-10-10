#!/usr/bin/env python3
"""Build a small real-data scene around an OSM subway station."""
from array import array
from collections import Counter
import json
import math
from pathlib import Path
import re
import sys

import osmium
import shapely
from shapely.geometry import shape, Polygon, LineString, box

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT.parent / 'data/south-korea'
OUT = ROOT / 'dist/data'
OUT.mkdir(parents=True, exist_ok=True)
LON, LAT = 126.9779692, 37.5662952  # OSM station node 0.
MX, MY = 111320 * math.cos(math.radians(LAT)), 111320
LIMIT = 1100
CLIP = box(-LIMIT, -LIMIT, LIMIT, LIMIT)
vertices = array('f')
buildings, roads, places = [], [], []
counts = Counter()


def local(coordinate):
    # X east, Y height, Z south, a right-handed world for the camera.
    return [(coordinate[0] - LON) * MX, -(coordinate[1] - LAT) * MY]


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


polygon_mesh(CLIP, -0.1, [0.72,0.77,0.79], 0, walls=False)
# Fine ground grid gives scale without requiring third-party map tiles.
for axis in range(-1000,1001,100):
    polygon_mesh(box(axis-0.3,-LIMIT,axis+0.3,LIMIT),0,[0.64,0.70,0.73],0,walls=False)
    polygon_mesh(box(-LIMIT,axis-0.3,LIMIT,axis+0.3),0,[0.64,0.70,0.73],0,walls=False)


class Context(osmium.SimpleHandler):
    def way(self, way):
        highway = way.tags.get('highway')
        green = way.tags.get('leisure') in ('park','garden','pitch') or way.tags.get('landuse') in ('forest','grass','recreation_ground')
        if not highway and not green:
            return
        try:
            # First check a node without copying entire remote ways.
            if not any(abs((n.lon-LON)*MX)<LIMIT+100 and abs((n.lat-LAT)*MY)<LIMIT+100 for n in way.nodes):
                return
            coords = [local([n.lon,n.lat]) for n in way.nodes]
        except (osmium.InvalidLocationError, RuntimeError):
            return
        if green and len(coords)>=4 and coords[0]==coords[-1]:
            polygon = shapely.make_valid(Polygon(coords)).intersection(CLIP)
            polygon_mesh(polygon,0.05,[0.38,0.57,0.42],0,walls=False)
            if way.tags.get('name'):
                center=polygon.centroid
                if not center.is_empty:
                    places.append(dict(name=way.tags['name'],x=round(center.x,1),z=round(center.y,1),kind='park'))
        if highway and len(coords)>=2:
            width={'primary':24,'secondary':20,'tertiary':14,'residential':8,'service':5,'footway':2,'path':2,'cycleway':2,'living_street':5,'trunk':26,'motorway':26}.get(highway,4)
            line=LineString(coords).intersection(CLIP)
            if line.is_empty:
                return
            polygon_mesh(line.buffer(width/2,cap_style='flat',join_style='round'),0.1,[0.90,0.92,0.92],0,walls=False)
            if highway in ('primary','secondary','tertiary'):
                polygon_mesh(line.buffer(0.45,cap_style='flat'),0.12,[0.69,0.67,0.56],0,walls=False)
            roads.append(dict(id=way.id,name=way.tags.get('name'),type=highway))


print('Extracting real roads and parks…',flush=True)
Context().apply_file(str(SOURCE/'raw/osm/south-korea-261009.osm.pbf'), locations=True, idx='flex_mem')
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
        color={'registered':[0.05,0.47,0.44],'estimated':[0.70,0.38,0.15],'unknown':[0.39,0.46,0.49]}[kind]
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
              snapshot='2026-10-09',floor_height_m=3.0,buildings=buildings,places=places,
              counts=dict(counts),roads=len(roads),vertices=len(vertices)//10,
              source='© OpenStreetMap contributors / Geofabrik',license='ODbL 1.0',
              projection='Local equirectangular approximation; X east, Y up, Z south. Flat ground.')
(OUT/'local.json').write_text(json.dumps(metadata,ensure_ascii=False,separators=(',',':'))+'\n')
print(json.dumps(dict(counts=counts,buildings=len(buildings),roads=len(roads),vertices=len(vertices)//10,mesh_bytes=len(vertices)*4),ensure_ascii=False),flush=True)

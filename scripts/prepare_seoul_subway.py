#!/usr/bin/env python3
"""OSM Seoul subway 1–8 routes; station depths anchor an estimated rail profile."""
from pathlib import Path
from collections import defaultdict
import argparse, csv, gzip, hashlib, json, math, re
import numpy as np
import osmium
from shapely.geometry import LineString, Point, box
from shapely.ops import unary_union

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / 'dist/beta_2/data'
SOURCE = ROOT.parent / 'data/south-korea'
COLORS = {1: (.22,.35,.90), 2: (.15,.78,.37), 3: (1,.55,.20), 4: (.20,.75,1),
          5: (.72,.42,1), 6: (.85,.55,.26), 7: (.66,.74,.20), 8: (1,.38,.62)}
ALIASES = {
    1: {'서울역': '서울'},
    2: {'을지3가': '을지로3가', '을지4가': '을지로4가', '구로디지털': '구로디지털단지'},
    4: {'미아삼거리': '미아사거리', '서울역': '서울', '총신대입구(이수)': '총신대입구', '당고개역': '당고개'},
    5: {'애오게': '애오개', '동대문운동장': '동대문역사문화공원', '둔촌': '둔촌동'},
    6: {'DMC': '디지털미디어시티'},
    7: {'총신대입구': '이수', '총신대입구(이수)': '이수', '숭실대': '숭실대입구',
        '신대방': '신대방삼거리', '광명': '광명사거리'},
}
PATH_MATCH_METERS = 300
MESH_STEP_METERS = 80
TUBE_SIDES = 6
TUBE_RADIUS_METERS = 3.5


def canonical_name(line, name):
    name = name.strip()
    return ALIASES.get(line, {}).get(name, name)


def station_names(tags):
    names = set()
    for key in ('name:ko', 'name', 'official_name:ko', 'official_name', 'alt_name:ko', 'alt_name', 'old_name:ko', 'old_name'):
        for value in tags.get(key, '').split(';'):
            if value.strip():
                names.add(value.strip())
    return names


def select_station(line, name, candidates, path, local):
    """Match a same-name subway station inside a 300 m same-line path corridor.

    Numeric station codes are a preference, not a rejection rule: one OSM node
    may represent an interchange served by multiple lines.
    """
    ranked = []
    for candidate in candidates:
        if not any(canonical_name(line, value) == name for value in candidate['names']):
            continue
        x, z = local(candidate['lon'], candidate['lat'])
        distance = path.distance(Point(x, z))
        if distance > PATH_MATCH_METERS:
            continue
        ref_match = bool(re.match(rf'^{line}\d{{2}}(?:\D|$)', candidate.get('ref', '')))
        ranked.append((not ref_match, distance, candidate['id'], candidate))
    return min(ranked, key=lambda item: item[:3])[-1] if ranked else None

def main():
    meta = json.loads((DATA/'ground-grid.json').read_text())
    ground = np.fromfile(DATA/'ground-grid.bin', dtype='<f4').reshape(meta['grid']['rows'],meta['grid']['columns'])
    origin = meta['origin']; extent = meta['extent_m']; step = meta['grid']['step_m']
    scale = 1/(2*math.pi*6371008.8*math.cos(math.radians(origin['lat'])))
    ox = (origin['lon']+180)/360
    oy = (1-math.log(math.tan(math.pi/4+math.radians(origin['lat'])/2))/math.pi)/2
    def local(lon,lat):
        return ((lon+180)/360-ox)/scale,((1-math.log(math.tan(math.pi/4+math.radians(lat)/2))/math.pi)/2-oy)/scale
    def height(x,z):
        c=np.clip((x+extent)/step,0,ground.shape[1]-1);r=np.clip((z+extent)/step,0,ground.shape[0]-1)
        a=min(int(c),ground.shape[1]-2);b=min(int(r),ground.shape[0]-2);fx=c-a;fz=r-b
        return float(ground[b,a]*(1-fx)*(1-fz)+ground[b,a+1]*fx*(1-fz)+ground[b+1,a]*(1-fx)*fz+ground[b+1,a+1]*fx*fz)
    def rows(name):
        raw=(SOURCE/'raw/subway'/name).read_bytes()
        for enc in ('utf-8-sig','cp949'):
            try: return list(csv.DictReader(raw.decode(enc).splitlines()))
            except UnicodeDecodeError: pass
    coordinate_rows = rows('station-coordinates.csv')
    depth_rows = rows('station-depth.csv')
    coordinates = {(int(r['호선']), canonical_name(int(r['호선']), r['역명'])): r for r in coordinate_rows}
    depths = {(int(r['호선']), canonical_name(int(r['호선']), r['역명'])): r for r in depth_rows}
    pbf=SOURCE/'raw/osm/south-korea-261009.osm.pbf'
    ways={}
    for relation in osmium.FileProcessor(pbf,entities=osmium.osm.RELATION).with_filter(osmium.filter.TagFilter(('route','subway'))):
        ref=relation.tags.get('ref','')
        if ref not in tuple(str(i) for i in range(1,9)): continue
        if not any(s in relation.tags.get('name','') for s in ('서울','Seoul','수도권')): continue
        for member in relation.members:
            if member.type=='w': ways.setdefault(member.ref,int(ref))
    clip=box(-extent,-extent,extent,extent)
    path_segments = []
    for way in osmium.FileProcessor(pbf,entities=osmium.osm.NODE|osmium.osm.WAY).with_locations().with_filter(osmium.filter.IdFilter(set(ways))):
        if not way.is_way() or way.tags.get('railway') not in ('subway','light_rail'): continue
        geometry=LineString([local(n.lon,n.lat) for n in way.nodes]).intersection(clip)
        parts=[geometry] if geometry.geom_type=='LineString' else list(getattr(geometry,'geoms',[]))
        for part in parts:
            if part.geom_type=='LineString' and part.length>=1:
                path_segments.append((ways[way.id], way.id, part))
    line_paths = {line: unary_union([part for route_line, _, part in path_segments if route_line == line]) for line in COLORS}
    candidates = []
    for node in osmium.FileProcessor(pbf,entities=osmium.osm.NODE).with_filter(osmium.filter.TagFilter(('railway','station'))):
        tags = dict(node.tags)
        subway = tags.get('station') == 'subway' or tags.get('subway') == 'yes'
        network = ' '.join(tags.get(key, '') for key in ('network', 'network:en', 'operator', 'operator:en'))
        metro = any(term in network for term in ('서울교통공사', 'Seoul Metro', '수도권 전철', 'Seoul Metropolitan Subway'))
        # A subway interchange must not be replaced with an adjacent KTX/GTX
        # station merely because the network or station name is shared.
        if not subway and (not metro or tags.get('station') == 'train' or tags.get('train') == 'yes'): continue
        x, z = local(node.lon, node.lat)
        if max(abs(x), abs(z)) > extent: continue
        candidates.append(dict(id=node.id, lon=node.lon, lat=node.lat, names=station_names(tags),
                               display_name=tags.get('name:ko') or tags.get('name'), ref=tags.get('ref', '')))
    stations, omissions, corrections, aliases_used = [], [], [], []
    for line, name in sorted(set(coordinates) | set(depths)):
        row = coordinates.get((line, name))
        depth_row = depths.get((line, name))
        if depth_row is None:
            omissions.append(dict(line=line, name=name, reason='official_station_depth_unavailable'))
            continue
        candidate = select_station(line, name, candidates, line_paths[line], local)
        original = [float(row['경도']), float(row['위도'])] if row else None
        if candidate:
            lon, lat = candidate['lon'], candidate['lat']
            coordinate_source = 'OpenStreetMap subway station node; exact/explicit-alias name and same-line path corridor'
            osm_id = candidate['id']
        elif original is not None:
            lon, lat = original
            x, z = local(lon, lat)
            if max(abs(x), abs(z)) > extent:
                omissions.append(dict(line=line, name=name, reason='outside_retained_ground_extent'))
                continue
            if line_paths[line].distance(Point(x, z)) > PATH_MATCH_METERS:
                omissions.append(dict(line=line, name=name, reason='station_coordinate_not_verified_near_same_line_path'))
                continue
            coordinate_source = 'Official coordinate CSV; same-line path corridor verified; no matching OSM subway node'
            osm_id = None
        else:
            omissions.append(dict(line=line, name=name, reason='station_coordinates_unavailable_or_unverified'))
            continue
        x, z = local(lon, lat)
        depth = float(depth_row['선로기준정거장깊이'])
        if not math.isfinite(depth): raise ValueError('Invalid official station depth')
        changed_names = [r['역명'] for r in (row, depth_row) if r is not None and r['역명'] != name]
        if changed_names:
            aliases_used.append(dict(line=line, name=name, raw_names=changed_names))
        distance = None
        if original is not None:
            old_x, old_z = local(*original)
            distance = math.hypot(old_x-x, old_z-z)
            if distance > 350:
                corrections.append(dict(line=line, name=name, original_coordinates=original, coordinates=[lon,lat],
                                        displacement_m=round(distance,1), osm_node_id=osm_id))
        stations.append(dict(name=name,line=line,lon=lon,lat=lat,x=x,z=z,depth_m=depth,
                             rail_elevation_m=height(x,z)-depth,coordinate_source=coordinate_source,
                             osm_node_id=osm_id,osm_station_name=candidate['display_name'] if candidate else None,
                             coordinate_csv_name=row['역명'] if row else None,
                             depth_csv_name=depth_row['역명'],coordinate_displacement_m=round(distance,1) if distance is not None else None))
    mesh=[]; paths=0; lengths={}
    station_arrays={line:np.array([[s['x'],s['z'],s['rail_elevation_m']] for s in stations if s['line']==line]) for line in COLORS}
    def rail(x,z,line):
        # Interpolate the two closest same-line station anchors. This is a
        # display approximation, not tunnel survey geometry or a route planner.
        values=station_arrays[line]
        dist=np.hypot(values[:,0]-x,values[:,1]-z)
        nearest=np.argsort(dist)[:2]
        if dist[nearest[0]] < 1e-6: return float(values[nearest[0],2])
        weights=1/np.maximum(dist[nearest],1)
        return float(np.sum(values[nearest,2]*weights)/weights.sum())
    def triangle(a,b,c,n,color):
        for point in (a,b,c): mesh.extend((*point,*n,*color,0))
    for line, way_id, part in path_segments:
        if len(station_arrays[line])<2: continue
        count=max(1,math.ceil(part.length/MESH_STEP_METERS));points=[part.interpolate(part.length*i/count) for i in range(count+1)]
        for a,b in zip(points,points[1:]):
            dx,dz=b.x-a.x,b.y-a.y; length=math.hypot(dx,dz)
            if length<.01: continue
            nx,nz=-dz/length,dx/length
            rings=[]
            for p in (a,b):
                y=rail(p.x,p.y,line)
                rings.append([(p.x+nx*TUBE_RADIUS_METERS*math.cos(i*2*math.pi/TUBE_SIDES),y+TUBE_RADIUS_METERS*math.sin(i*2*math.pi/TUBE_SIDES),p.y+nz*TUBE_RADIUS_METERS*math.cos(i*2*math.pi/TUBE_SIDES)) for i in range(TUBE_SIDES)])
            for i in range(TUBE_SIDES):
                j=(i+1)%TUBE_SIDES; angle=(i+.5)*2*math.pi/TUBE_SIDES;n=(nx*math.cos(angle),math.sin(angle),nz*math.cos(angle))
                triangle(rings[0][i],rings[1][i],rings[1][j],n,COLORS[line]);triangle(rings[0][i],rings[1][j],rings[0][j],n,COLORS[line])
        paths+=1;lengths[line]=lengths.get(line,0)+part.length
    vertices=np.array(mesh,dtype='<f4')
    if not len(vertices) or len(vertices)%30 or not np.isfinite(vertices).all(): raise ValueError('Invalid subway mesh')
    compressed = gzip.compress(vertices.tobytes(),compresslevel=9,mtime=0)
    (DATA/'subway.bin.gz').write_bytes(compressed)
    metadata=dict(origin=origin,vertexCount=len(vertices)//10,byteLength=vertices.nbytes,paths=paths,stations=stations,
                  lines=[dict(line=n,color=COLORS[n],length_m=round(lengths[n])) for n in sorted(lengths)],
                  height_method='Copernicus estimated ground minus official station depth, inverse-distance interpolation between two closest same-line stations. Display approximation; no surveyed tunnel elevations.',
                  scope='OSM Seoul subway routes 1–8 inside the terrain square; other operators and extensions may be missing.',
                  omissions=omissions,coordinate_corrections=corrections,name_aliases_used=aliases_used,
                  coordinates_policy='Prefer exact/explicit-alias OSM subway station names within 300 m of that line path; numeric station codes disambiguate same-name stations. CSV coordinates only retained when path-verified. Missing station depths are not invented.',
                  interpolation_limitations='The two nearest same-line anchors may belong to a different branch or nonadjacent section; heights can change near nearest-anchor boundaries. This is not a surveyed rail profile.',
                  mesh_step_m=MESH_STEP_METERS,tube_sides=TUBE_SIDES,tube_radius_m=TUBE_RADIUS_METERS,tube_width_is_display_only=True,
                  compressedByteLength=len(compressed),sha256=hashlib.sha256(compressed).hexdigest(),
                  groundGridSha256=hashlib.sha256((DATA/'ground-grid.bin').read_bytes()).hexdigest(),
                  sources=['https://download.geofabrik.de/asia/south-korea.html','https://www.data.go.kr/data/15071319/fileData.do','https://www.data.go.kr/data/15099316/fileData.do'])
    (DATA/'subway.json').write_text(json.dumps(metadata,ensure_ascii=False,separators=(',',':')))
    print(json.dumps(dict(paths=paths,lines=sorted(lengths),stations=len(stations),vertices=metadata['vertexCount'],bytes=vertices.nbytes)))

def self_test():
    import unittest
    class Checks(unittest.TestCase):
        def test_aliases_and_line_scope(self):
            self.assertEqual(canonical_name(2, '삼성 '), '삼성')
            self.assertEqual(canonical_name(5, '애오게'), '애오개')
            self.assertEqual(canonical_name(7, '총신대입구'), '이수')
            self.assertEqual(canonical_name(4, '총신대입구(이수)'), '총신대입구')
        def test_name_and_same_line_corridor_required(self):
            path = LineString([(0,0),(1000,0)])
            candidates = [dict(id=1,lon=20,lat=20,names={'발산'},ref=''),dict(id=2,lon=20,lat=700,names={'발산'},ref='')]
            self.assertEqual(select_station(5, '발산', candidates, path, lambda x,z:(x,z))['id'], 1)
            self.assertIsNone(select_station(5, '발산', candidates[1:], path, lambda x,z:(x,z)))
            self.assertIsNone(select_station(5, '다른역', candidates, path, lambda x,z:(x,z)))
        def test_line_code_disambiguates_interchanges(self):
            path = LineString([(0,0),(1000,0)])
            candidates = [dict(id=1,lon=20,lat=0,names={'서울역'},ref='426'),dict(id=2,lon=20,lat=80,names={'서울역'},ref='133')]
            self.assertEqual(select_station(1, '서울', candidates, path, lambda x,z:(x,z))['id'], 2)
    result = unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Checks))
    return 0 if result.wasSuccessful() else 1


if __name__=='__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--self-test', action='store_true')
    args = parser.parse_args()
    if args.self_test: raise SystemExit(self_test())
    main()

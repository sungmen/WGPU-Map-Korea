#!/usr/bin/env python3
"""Build a separate, real-path Line 5 mesh with station-anchored rail elevations."""
from array import array
import csv,json,math
from pathlib import Path
import osmium
from shapely.geometry import LineString,Point,box

ROOT=Path(__file__).resolve().parents[1]
SOURCE=ROOT.parent/'data/south-korea'
OUT=ROOT/'dist/data'
LON,LAT=126.9779692,37.5662952
EXTENT=1800
SCALE=1/(2*math.pi*6371008.8*math.cos(math.radians(LAT)))
OX=(LON+180)/360
OY=(1-math.log(math.tan(math.pi/4+math.radians(LAT)/2))/math.pi)/2
def local(lon,lat):
    return ((lon+180)/360-OX)/SCALE,((1-math.log(math.tan(math.pi/4+math.radians(lat)/2))/math.pi)/2-OY)/SCALE
def rows(name):
    raw=(SOURCE/'raw/subway'/name).read_bytes()
    for enc in ('utf-8-sig','cp949'):
        try:return list(csv.DictReader(raw.decode(enc).splitlines()))
        except UnicodeDecodeError:pass
depths={r['역명']:r for r in rows('station-depth.csv') if r['호선']=='5'}
origin_ground=float(depths['기준 지역']['지반고'])
stations=[]
for r in rows('station-coordinates.csv'):
    if r['호선']!='5':continue
    d=depths.get(r['역명'])
    if not d:continue
    x,z=local(float(r['경도']),float(r['위도']))
    if abs(x)>EXTENT or abs(z)>EXTENT:continue
    stations.append({'name':r['역명'],'lon':float(r['경도']),'lat':float(r['위도']),
      'x':x,'z':z,'depth_m':float(d['선로기준정거장깊이']),
      'rail_elevation_m':float(d['레일면고'])-100.3,
      'display_height_m':float(d['레일면고'])-origin_ground})
stations.sort(key=lambda s:s['x'])
pbf=SOURCE/'raw/osm/south-korea-261009.osm.pbf'
way_ids=set()
for r in osmium.FileProcessor(pbf,entities=osmium.osm.RELATION).with_filter(osmium.filter.TagFilter(('route','subway'))):
    if r.tags.get('ref')=='5' and '서울' in r.tags.get('name',''):
        way_ids.update(m.ref for m in r.members if m.type=='w')
print('Reading Line 5 coordinates…',flush=True)
paths=[]
clip=box(-EXTENT,-EXTENT,EXTENT,EXTENT)
for w in osmium.FileProcessor(pbf,entities=osmium.osm.NODE|osmium.osm.WAY).with_locations().with_filter(osmium.filter.IdFilter(way_ids)):
    if not w.is_way() or w.tags.get('railway')!='subway':continue
    line=LineString([local(n.lon,n.lat) for n in w.nodes])
    cut=line.intersection(clip)
    if cut.is_empty:continue
    parts=[cut] if cut.geom_type=='LineString' else list(cut.geoms)
    for part in parts:
        if part.geom_type=='LineString' and part.length>2:
            paths.append((w.id,part))
if not paths:raise ValueError('No actual Line 5 paths in the preview extent')

vertices=array('f')
COLOR=(.68,.38,.98)
def triangle(a,b,c,normal,color=COLOR):
    for p in (a,b,c):vertices.extend((*p,*normal,*color,1))
def height(x,z):
    # Heights are anchored to real station rail levels, in a shared vertical datum.
    # The continuous profile between stations is an approximation, not survey data.
    station_pairs=list(zip(stations,stations[1:]))
    best=None
    for a,b in station_pairs:
        dx,dz=b['x']-a['x'],b['z']-a['z'];length2=dx*dx+dz*dz
        t=max(0,min(1,((x-a['x'])*dx+(z-a['z'])*dz)/length2))
        distance=(x-a['x']-dx*t)**2+(z-a['z']-dz*t)**2
        value=a['display_height_m']*(1-t)+b['display_height_m']*t
        if best is None or distance<best[0]:best=distance,value
    return best[1]
def tube(a,b,radius=3.5,sides=12):
    dx,dz=b[0]-a[0],b[2]-a[2];length=math.hypot(dx,dz)
    if length<.01:return
    # Segment frames keep tubes circular in the vertical plane.
    nx,nz=-dz/length,dx/length
    rings=[]
    for p in (a,b):
        rings.append([(p[0]+nx*radius*math.cos(i*2*math.pi/sides),
                       p[1]+radius*math.sin(i*2*math.pi/sides),
                       p[2]+nz*radius*math.cos(i*2*math.pi/sides)) for i in range(sides)])
    for i in range(sides):
        j=(i+1)%sides;angle=(i+.5)*2*math.pi/sides
        normal=(nx*math.cos(angle),math.sin(angle),nz*math.cos(angle))
        triangle(rings[0][i],rings[1][i],rings[1][j],normal)
        triangle(rings[0][i],rings[1][j],rings[0][j],normal)
def sphere(x,y,z,radius=10):
    def point(i,j):
        phi=math.pi*i/8;theta=2*math.pi*j/16
        normal=(math.sin(phi)*math.cos(theta),math.cos(phi),math.sin(phi)*math.sin(theta))
        return (x+radius*normal[0],y+radius*normal[1],z+radius*normal[2]),normal
    for i in range(8):
        for j in range(16):
            p,n=point(i,j);q,_=point(i+1,j);r,_=point(i+1,j+1);s,_=point(i,j+1)
            triangle(p,q,r,n,(.95,.78,1));triangle(p,r,s,n,(.95,.78,1))
features=[]
for identifier,line in paths:
    points=[]
    # Densify before vertical interpolation to avoid long straight vertical jumps.
    count=max(1,math.ceil(line.length/20))
    for i in range(count+1):
        point=line.interpolate(line.length*i/count);points.append((point.x,height(point.x,point.y),point.y))
    for a,b in zip(points,points[1:]):tube(a,b)
    features.append({'osm_way_id':identifier,'points_local_m':points,'length_m':line.length})
for s in stations:sphere(s['x'],s['display_height_m'],s['z'])
OUT.mkdir(exist_ok=True)
(OUT/'subway.bin').write_bytes(vertices.tobytes())
(OUT/'subway.json').write_text(json.dumps({'name':'수도권 전철 5호선','origin':{'lon':LON,'lat':LAT},
  'extent_m':EXTENT,'stations':stations,'paths':features,'vertex_count':len(vertices)//10,
  'height_method':'Official station rail elevations; interpolated between stations. Flat ground display datum at the reference station.',
  'tube_radius_m':3.5,'tube_width_is_display_only':True,
  'sources':['https://download.geofabrik.de/asia/south-korea.html','https://www.data.go.kr/data/15071319/fileData.do','https://www.data.go.kr/data/15099316/fileData.do']},ensure_ascii=False,indent=2))
print(json.dumps({'paths':len(paths),'vertices':len(vertices)//10,'stations':[(s['name'],s['depth_m']) for s in stations]},ensure_ascii=False))

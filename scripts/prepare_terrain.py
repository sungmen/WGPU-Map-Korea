#!/usr/bin/env python3
"""Produce a local Copernicus DSM grid, wgpu mesh, and matching RGB elevation tiles."""
from pathlib import Path
import json, math, struct, zlib
import numpy as np
import rasterio
import osmium

ROOT=Path(__file__).resolve().parents[1]
SOURCE=ROOT.parent/'data/south-korea'
OUT=ROOT/'dist/data'
LON,LAT=126.9779692,37.5662952
EXTENT=12000
STEP=30
MESH_STEP=120
SCALE=1/(2*math.pi*6371008.8*math.cos(math.radians(LAT)))
OX=(LON+180)/360
OY=(1-math.log(math.tan(math.pi/4+math.radians(LAT)/2))/math.pi)/2
SOURCE_FILE=SOURCE/'processed/terrain.vrt'
with rasterio.open(SOURCE_FILE) as source:
    # Include complete coarsest tiles, including the adjacent longitude cell.
    minx=math.floor((OX-EXTENT*SCALE)*1024)/1024
    maxx=(math.floor((OX+EXTENT*SCALE)*1024)+1)/1024
    miny=math.floor((OY-EXTENT*SCALE)*1024)/1024
    maxy=(math.floor((OY+EXTENT*SCALE)*1024)+1)/1024
    north=math.degrees(math.atan(math.sinh(math.pi*(1-2*miny))))
    south=math.degrees(math.atan(math.sinh(math.pi*(1-2*maxy))))
    crop=rasterio.windows.from_bounds(minx*360-180,south,maxx*360-180,north,source.transform)
    window=rasterio.windows.Window(math.floor(crop.col_off)-2,math.floor(crop.row_off)-2,math.ceil(crop.width)+5,math.ceil(crop.height)+5)
    pixels=source.read(1,window=window)
    transform=source.window_transform(window)
    nodata=source.nodata

def lnglat(mx,my):
    return mx*360-180, np.degrees(np.arctan(np.sinh(math.pi*(1-2*my))))

def elevation(mx,my):
    lon,lat=lnglat(np.asarray(mx),np.asarray(my))
    col=(lon-transform.c)/transform.a-.5
    row=(lat-transform.f)/transform.e-.5
    if np.any(col<0) or np.any(row<0) or np.any(col>=pixels.shape[1]-1) or np.any(row>=pixels.shape[0]-1):
        raise ValueError('Preview or elevation tile extends outside the retained source raster')
    x=col.astype(int);y=row.astype(int);fx=col-x;fy=row-y
    v00=pixels[y,x];v10=pixels[y,x+1];v01=pixels[y+1,x];v11=pixels[y+1,x+1]
    if not all(np.isfinite(v).all() and (nodata is None or (v!=nodata).all()) for v in (v00,v10,v01,v11)):
        raise ValueError('Missing elevation data must not become a zero-height terrain sample')
    return (v00*(1-fx)*(1-fy)+v10*fx*(1-fy)+v01*(1-fx)*fy+v11*fx*fy).astype('<f4')

axis=np.arange(-EXTENT,EXTENT+STEP,STEP)
x,z=np.meshgrid(axis,axis)
grid=elevation(OX+x*SCALE,OY+z*SCALE)
OUT.mkdir(exist_ok=True)
(OUT/'terrain-grid.bin').write_bytes(grid.tobytes())

mesh_axis=np.arange(-EXTENT,EXTENT+MESH_STEP,MESH_STEP)
mx,mz=np.meshgrid(mesh_axis,mesh_axis)
heights=elevation(OX+mx*SCALE,OY+mz*SCALE)
dz,dx=np.gradient(heights,MESH_STEP)
normals=np.stack((-dx,np.ones_like(dx),-dz),axis=-1)
normals/=np.linalg.norm(normals,axis=-1,keepdims=True)
t=np.clip(heights/800,0,1)[...,None]
colors=np.array([.23,.55,.36])*(1-t)+np.array([.74,.66,.43])*t
vertices=np.zeros((*heights.shape,10),dtype='<f4')
vertices[...,0]=mx;vertices[...,1]=heights;vertices[...,2]=mz
vertices[...,3:6]=normals;vertices[...,6:9]=colors
v=vertices
triangles=np.stack((v[:-1,:-1],v[1:,:-1],v[:-1,1:],v[:-1,1:],v[1:,:-1],v[1:,1:]),axis=2)
(OUT/'terrain.bin').write_bytes(triangles.tobytes())

def png(path,rgb):
    def chunk(kind,data):
        return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data)&0xffffffff)
    size=rgb.shape[0]
    scan=b''.join(b'\0'+row.tobytes() for row in rgb)
    content=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',size,size,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(scan,9))+chunk(b'IEND',b'')
    path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(content)

tile_count=0
# These are elevation tiles derived from retained local data, never map imagery downloads.
for zoom in range(10,14):
    n=2**zoom
    for tx in range(math.floor((OX-EXTENT*SCALE)*n),math.floor((OX+EXTENT*SCALE)*n)+1):
        for ty in range(math.floor((OY-EXTENT*SCALE)*n),math.floor((OY+EXTENT*SCALE)*n)+1):
            a,b=np.meshgrid((tx+(np.arange(256)+.5)/256)/n,(ty+(np.arange(256)+.5)/256)/n)
            h=elevation(a,b)
            encoded=np.rint((h+10000)*10).astype(np.uint32)
            rgb=np.stack(((encoded>>16)&255,(encoded>>8)&255,encoded&255),axis=-1).astype('uint8')
            png(OUT/'dem'/str(zoom)/str(tx)/(str(ty)+'.png'),rgb);tile_count+=1

peaks=[]
for node in osmium.FileProcessor(SOURCE/'raw/osm/south-korea-261009.osm.pbf',entities=osmium.osm.NODE).with_filter(osmium.filter.TagFilter(('natural','peak'))):
    px=(node.lon+180)/360
    pz=(1-math.log(math.tan(math.pi/4+math.radians(node.lat)/2))/math.pi)/2
    if abs(px-OX)>EXTENT*SCALE or abs(pz-OY)>EXTENT*SCALE:continue
    name=node.tags.get('name:ko') or node.tags.get('name')
    if not name:continue
    raw=node.tags.get('ele')
    try:registered=float(raw) if raw else None
    except ValueError:registered=None
    peaks.append({'name':name,'lon':node.lon,'lat':node.lat,'surface_elevation_m':round(float(elevation(px,pz)),1),
                  'osm_elevation_m':registered,'osm_node_id':node.id})
peaks.sort(key=lambda p:p['surface_elevation_m'],reverse=True)
west,north=lnglat(OX-EXTENT*SCALE,OY-EXTENT*SCALE)
east,south=lnglat(OX+EXTENT*SCALE,OY+EXTENT*SCALE)
notice='produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved'
metadata={'name':'기준역 주변 산·지형','origin':{'lon':LON,'lat':LAT},'extent_m':EXTENT,'bounds':[float(west),float(south),float(east),float(north)],
          'grid_size':len(axis),'grid_step_m':STEP,'mesh_step_m':MESH_STEP,'vertex_count':triangles.size//10,
          'minimum_m':round(float(grid.min()),1),'maximum_m':round(float(grid.max()),1),'center_elevation_m':round(float(elevation(OX,OY)),1),
          'vertical_datum':'EGM2008','height_type':'DSM — includes vegetation and building surfaces; not a bare-earth DTM',
          'source_resolution':'1 arc-second (nominal 30 m)','exaggeration':1,'peaks':peaks,'dem_tile_count':tile_count,
          'source_file':SOURCE_FILE.name,'source_url':'https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM',
          'attribution':notice}
(OUT/'terrain.json').write_text(json.dumps(metadata,ensure_ascii=False,indent=2))
print(json.dumps({k:metadata[k] for k in ['grid_size','minimum_m','maximum_m','center_elevation_m','vertex_count','dem_tile_count','peaks']},ensure_ascii=False))

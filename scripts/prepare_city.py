#!/usr/bin/env python3
"""Local urban ground estimate and contours from retained Copernicus DSM data."""
from pathlib import Path
import json, math, struct, zlib
import numpy as np

ROOT=Path(__file__).resolve().parents[1]
OUT=ROOT/'dist/data'
source=json.loads((OUT/'terrain.json').read_text())
raw=np.fromfile(OUT/'terrain-grid.bin',dtype='<f4').reshape(source['grid_size'],source['grid_size'])
STEP=30;EXTENT=2400;BLEND=180;INTERVAL=5
center=source['grid_size']//2
radius=EXTENT//STEP
pad=8
crop=raw[center-radius-pad:center+radius+pad+1,center-radius-pad:center+radius+pad+1]
def morph(values,minimum=True):
    padded=np.pad(values,2,mode='edge')
    windows=np.lib.stride_tricks.sliding_window_view(padded,(5,5))
    return (windows.min if minimum else windows.max)(axis=(-1,-2))
# Morphological opening suppresses small elevated objects, followed by mild smoothing.
# This is an estimate from DSM, never a surveyed bare-earth DTM.
opened=morph(morph(crop),minimum=False)
padded=np.pad(opened,1,mode='edge')
smoothed=sum(padded[a:a+opened.shape[0],b:b+opened.shape[1]]*weight
             for a,b,weight in [(0,0,1),(0,1,2),(0,2,1),(1,0,2),(1,1,4),(1,2,2),(2,0,1),(2,1,2),(2,2,1)])/16
ground=np.minimum(smoothed,crop)[pad:-pad,pad:-pad].astype('<f4')
raw_crop=crop[pad:-pad,pad:-pad]
(OUT/'city-grid.bin').write_bytes(ground.tobytes())
size=ground.shape[0]
axis=np.linspace(-EXTENT,EXTENT,size)
x,z=np.meshgrid(axis,axis)
dz,dx=np.gradient(ground,STEP)
normals=np.stack((-dx,np.ones_like(dx),-dz),axis=-1)
normals/=np.linalg.norm(normals,axis=-1,keepdims=True)
t=np.clip((ground-10)/70,0,1)[...,None]
colors=np.array([.22,.61,.59])*(1-t)+np.array([.88,.70,.37])*t
vertices=np.zeros((size,size,10),dtype='<f4')
vertices[...,0]=x;vertices[...,1]=ground;vertices[...,2]=z
vertices[...,3:6]=normals;vertices[...,6:9]=colors;vertices[...,9]=-2
triangles=np.stack((vertices[:-1,:-1],vertices[1:,:-1],vertices[:-1,1:],vertices[:-1,1:],vertices[1:,:-1],vertices[1:,1:]),axis=2).reshape(-1,3,10)
contours=[]
segments=[]
for triangle in triangles:
    points=triangle[:,:3]
    if np.any(np.abs(points[:,[0,2]])>EXTENT-BLEND):continue
    low,high=points[:,1].min(),points[:,1].max()
    for height in range((int(low)//INTERVAL+1)*INTERVAL,int(high)+1,INTERVAL):
        crossings=[]
        for a,b in zip(points,np.roll(points,-1,axis=0)):
            if (a[1]<=height<b[1]) or (b[1]<=height<a[1]):
                t=(height-a[1])/(b[1]-a[1]);crossings.append(a+(b-a)*t)
        if len(crossings)!=2:continue
        a,b=crossings;dx,dz=b[0]-a[0],b[2]-a[2];length=math.hypot(dx,dz)
        if length<.01:continue
        halfwidth=1.5 if height%20==0 else .8
        offset=np.array([-dz/length*halfwidth,0,dx/length*halfwidth])
        color=[.10,.40,.37] if height%20 else [.62,.38,.13]
        for point in (a+offset,b+offset,b-offset,a+offset,b-offset,a-offset):
            contours.append([point[0],height+.35,point[2],0,1,0,*color,-3])
        segments.append({'height_m':height,'points':[[float(a[0]),float(a[2])],[float(b[0]),float(b[2])]]})
mesh=np.concatenate((triangles.reshape(-1,10),np.array(contours,dtype='<f4')))
(OUT/'city.bin').write_bytes(mesh.astype('<f4').tobytes())

origin=source['origin']
scale=1/(2*math.pi*6371008.8*math.cos(math.radians(origin['lat'])))
ox=(origin['lon']+180)/360
oy=(1-math.log(math.tan(math.pi/4+math.radians(origin['lat'])/2))/math.pi)/2
def decode_png(path):
    blob=path.read_bytes();cursor=8;compressed=b''
    while cursor<len(blob):
        length=struct.unpack('>I',blob[cursor:cursor+4])[0]
        kind=blob[cursor+4:cursor+8];data=blob[cursor+8:cursor+8+length];cursor+=length+12
        if kind==b'IDAT':compressed+=data
    scan=np.frombuffer(zlib.decompress(compressed),dtype='uint8').reshape(256,769)
    if np.any(scan[:,0]):raise ValueError('Retained elevation PNG must use filter 0')
    rgb=scan[:,1:].reshape(256,256,3).astype('uint32')
    return -10000+(rgb[:,:,0]*65536+rgb[:,:,1]*256+rgb[:,:,2])*.1
def png(path,heights):
    def chunk(kind,data):return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data)&0xffffffff)
    encoded=np.rint((heights+10000)*10).astype('uint32')
    rgb=np.stack(((encoded>>16)&255,(encoded>>8)&255,encoded&255),axis=-1).astype('uint8')
    scan=b''.join(b'\0'+row.tobytes() for row in rgb)
    blob=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',256,256,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(scan,9))+chunk(b'IEND',b'')
    path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(blob)
def sample(x,z):
    col=np.clip((x+EXTENT)/STEP,0,size-1);row=np.clip((z+EXTENT)/STEP,0,size-1)
    a=np.minimum(col.astype(int),size-2);b=np.minimum(row.astype(int),size-2);fx=col-a;fz=row-b
    return ground[b,a]*(1-fx)*(1-fz)+ground[b,a+1]*fx*(1-fz)+ground[b+1,a]*(1-fx)*fz+ground[b+1,a+1]*fx*fz
keys=[]
for zoom in range(10,14):
    n=2**zoom
    for tx in range(math.floor((ox-EXTENT*scale)*n),math.floor((ox+EXTENT*scale)*n)+1):
        for ty in range(math.floor((oy-EXTENT*scale)*n),math.floor((oy+EXTENT*scale)*n)+1):
            a,b=np.meshgrid((tx+(np.arange(256)+.5)/256)/n,(ty+(np.arange(256)+.5)/256)/n)
            x=(a-ox)/scale;z=(b-oy)/scale
            distance=np.minimum(EXTENT-np.abs(x),EXTENT-np.abs(z))
            t=np.clip(distance/BLEND,0,1);weight=t*t*(3-2*t)
            estimate=sample(x,z)
            original=decode_png(OUT/'dem'/str(zoom)/str(tx)/(str(ty)+'.png'))
            name=Path(str(zoom))/str(tx)/(str(ty)+'.png')
            png(OUT/'city-dem'/name,original*(1-weight)+estimate*weight)
            png(OUT/'city-only-dem'/name,estimate*weight)
            keys.append(f'{zoom}/{tx}/{ty}')
def lnglat(x,z):return (ox+x*scale)*360-180,math.degrees(math.atan(math.sinh(math.pi*(1-2*(oy+z*scale)))))
west,north=lnglat(-EXTENT,-EXTENT);east,south=lnglat(EXTENT,EXTENT)
metadata={'name':'기준역 도시 지형','origin':origin,'extent_m':EXTENT,'bounds':[west,south,east,north],'combined_bounds':source['bounds'],
          'grid_size':size,'grid_step_m':STEP,'mesh_step_m':STEP,'vertex_count':len(mesh),'surface_vertex_count':triangles.size//10,
          'contour_segment_count':len(segments),'contour_interval_m':INTERVAL,'major_contour_interval_m':20,'edge_blend_m':BLEND,
          'minimum_m':round(float(ground.min()),1),'maximum_m':round(float(ground.max()),1),
          'center_elevation_m':round(float(ground[radius,radius]),1),'raw_center_elevation_m':round(float(raw_crop[radius,radius]),1),
          'height_type':'Estimated ground from DSM; 5x5 morphological opening and mild smoothing, capped at source surface. Not a surveyed DTM.',
          'vertical_datum':'EGM2008','exaggeration':1,'dem_tile_keys':keys,'source_url':source['source_url'],'attribution':source['attribution']}
(OUT/'city.json').write_text(json.dumps(metadata,ensure_ascii=False,indent=2))
print(json.dumps({k:metadata[k] for k in ['grid_size','vertex_count','contour_segment_count','minimum_m','maximum_m','center_elevation_m','raw_center_elevation_m']},ensure_ascii=False))

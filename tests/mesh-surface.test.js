import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createMeshSurfaceSampler} from '../dist/mesh-surface.js';
import {createTerrainSampler} from '../dist/terrain.js';
import {urbanSurfaceMesh,urbanHeight} from '../dist/city.js';
import {localToLngLat} from '../dist/projection.js';

const center={lon:126.9779692,lat:37.5662952};
const json=name=>JSON.parse(readFileSync(new URL('../dist/data/'+name+'.json',import.meta.url),'utf8'));
const floats=name=>{const b=readFileSync(new URL('../dist/data/'+name+'.bin',import.meta.url));return new Float32Array(b.buffer,b.byteOffset,b.byteLength/4);};
const city=json('city'),terrain=json('terrain'),cityMesh=floats('city'),terrainMesh=floats('terrain');
const citySurface=createMeshSurfaceSampler({mesh:cityMesh,metadata:city});
const terrainSurface=createMeshSurfaceSampler({uploadedMesh:terrainMesh,metadata:terrain});
const close=(actual,expected,tolerance=1e-5)=>{
  assert.notEqual(actual,null,'point must have a surface');
  assert.ok(Math.abs(actual-expected)<tolerance,`${actual} ≠ ${expected}`);
};
const vertex=([x,y,z],id=0)=>[x,y,z,0,1,0,1,1,1,id];
const triangle=(a,b,c,id=0)=>[...vertex(a,id),...vertex(b,id),...vertex(c,id)];
const quad=new Float32Array([
  ...triangle([-1,0,-1],[-1,0,1],[1,0,-1]),
  ...triangle([1,0,-1],[-1,0,1],[1,10,1])
]);
const metadata={origin:center,extent_m:1,mesh_step_m:2,vertex_count:6,surface_vertex_count:6};
function facePoint(mesh,offset,weights=[.2,.3,.5]) {
  const value=index=>weights.reduce((sum,weight,i)=>sum+weight*mesh[offset+i*10+index],0);
  return {x:value(0),z:value(2),height:value(1)};
}

test('nonplanar quads sample the displayed triangular face rather than bilinear grid heights',()=>{
  const surface=createMeshSurfaceSampler({mesh:quad,metadata});
  close(surface.local(0,0),0); // Bilinear interpolation would give 2.5 m.
  close(surface.local(.5,.5),5); // Bilinear interpolation would give 5.625 m.
  close(surface.local(-.5,-.5),0);
  close(surface.local(1,1),10);
  close(surface.local(-1,-1),0);
});

test('triangle order is arbitrary and interleaved contour triangles never become ground',()=>{
  const contour=triangle([-1,200,-1],[-1,200,1],[1,200,1],-3);
  const shuffled=new Float32Array([...contour,...quad.slice(30),...quad.slice(0,30)]);
  const surface=createMeshSurfaceSampler({uploadedMesh:shuffled,metadata:{...metadata,vertex_count:9}});
  close(surface.local(.5,.5),5);close(surface.local(-.5,-.5),0);
  const wrong=new Float32Array(quad);for(let i=1;i<wrong.length;i+=10)wrong[i]=99;
  close(createMeshSurfaceSampler({uploadedMesh:quad,mesh:wrong,metadata}).local(0,0),0);
});

test('all four boundaries are included; holes, outside coverage and invalid queries return null',()=>{
  const surface=createMeshSurfaceSampler({mesh:quad,metadata});
  for(const [x,z] of [[-1,0],[1,0],[0,-1],[0,1],[-1,-1],[1,1]]) {
    assert.ok(Number.isFinite(surface.local(x,z)));
    const [lon,lat]=localToLngLat(x,z,center);
    close(surface.geographic(lon,lat),surface.local(x,z));
  }
  for(const [x,z] of [[1+1e-10,0],[-1.01,0],[0,1.01],[0,-1.01],[NaN,0],[0,Infinity]]) {
    assert.equal(surface.local(x,z),null);
  }
  const single=createMeshSurfaceSampler({mesh:quad.slice(0,30),metadata:{...metadata,vertex_count:3,surface_vertex_count:3}});
  assert.equal(single.local(.8,.8),null);
  for(const [lon,lat] of [[NaN,0],[0,90],[190,0],[0,Infinity]])assert.equal(surface.geographic(lon,lat),null);
});

test('retained 120 m terrain and 30 m city meshes reproduce actual face elevations',()=>{
  for(const [mesh,meta,surface] of [[terrainMesh,terrain,terrainSurface],[cityMesh,city,citySurface]]) {
    assert.ok(meta.mesh_step_m===120||meta.mesh_step_m===30);
    const surfaceCount=meta.surface_vertex_count??meta.vertex_count;
    for(const triangleIndex of [0,1,197,2581,Math.floor(surfaceCount/3)-1]) {
      const point=facePoint(mesh,triangleIndex*30);
      close(surface.local(point.x,point.z),point.height);
      const [lon,lat]=localToLngLat(point.x,point.z,meta.origin);
      close(surface.geographic(lon,lat),point.height);
    }
    for(const [x,z] of [[-meta.extent_m,-meta.extent_m],[meta.extent_m,meta.extent_m],[meta.extent_m,0],[0,-meta.extent_m]]) {
      assert.ok(Number.isFinite(surface.local(x,z)),'retained mesh boundary is covered');
    }
    assert.equal(surface.local(meta.extent_m+.01,0),null);
  }
});

test('urban blend variants are sampled from uploaded triangles including their edge transition',()=>{
  const cityGrid=createTerrainSampler(city,floats('city-grid'));
  const regionalGrid=createTerrainSampler(terrain,floats('terrain-grid'));
  for(const regional of [false,true]) {
    const uploadedMesh=urbanSurfaceMesh({id:'city',flatMesh:cityMesh},city,cityGrid,regionalGrid,regional);
    const surface=createMeshSurfaceSampler({uploadedMesh,metadata:city});
    for(const offset of [0,30,1530,151200]) {
      const point=facePoint(uploadedMesh,offset);
      close(surface.local(point.x,point.z),point.height);
    }
    close(surface.local(-2400,-2400),regional?regionalGrid.local(-2400,-2400):0);
    const point=facePoint(uploadedMesh,30);
    assert.ok(Math.abs(surface.local(point.x,point.z)-urbanHeight(point.x,point.z,city,cityGrid,regionalGrid,regional))>1e-4,
      'sampling keeps the piecewise planar GPU surface instead of reevaluating a continuous blend');
  }
});

test('large triangles use the bounding-volume fallback while disjoint patches keep holes',()=>{
  const vertices=[];
  for(let row=0;row<4;row++)for(let col=0;col<4;col++) {
    const x=-95+col*50,z=-95+row*50,height=row*10+col;
    const a=[x,height,z],b=[x,height,z+30],c=[x+30,height,z],d=[x+30,height,z+30];
    vertices.push(...triangle(a,b,c),...triangle(c,b,d));
  }
  const mesh=new Float32Array(vertices),meta={origin:center,extent_m:100,mesh_step_m:1,vertex_count:mesh.length/10};
  const surface=createMeshSurfaceSampler({mesh,metadata:meta});
  for(let row=0;row<4;row++)for(let col=0;col<4;col++)close(surface.local(-80+col*50,-80+row*50),row*10+col);
  assert.equal(surface.local(0,0),null);
});

test('geographic sampling wraps longitude around a date-line origin',()=>{
  const mesh=new Float32Array([
    ...triangle([-500,12,-500],[-500,12,500],[500,12,-500]),
    ...triangle([500,12,-500],[-500,12,500],[500,12,500])
  ]);
  const surface=createMeshSurfaceSampler({mesh,metadata:{origin:{lon:179.999,lat:0},extent_m:500,grid_step_m:1000}});
  close(surface.geographic(-179.999,0),12);
  assert.equal(surface.geographic(-179.98,0),null);
});

test('degenerate faces are ignored and malformed metadata or vertices fail at factory creation',()=>{
  const degenerate=new Float32Array(triangle([0,1,0],[0,2,0],[0,3,0]));
  const surface=createMeshSurfaceSampler({mesh:degenerate,metadata:{...metadata,vertex_count:3,surface_vertex_count:3}});
  assert.equal(surface.local(0,0),null);
  const invalid=new Float32Array(quad);invalid[1]=NaN;
  for(const mesh of [null,[],new Float32Array(10),invalid]) {
    assert.throws(()=>createMeshSurfaceSampler({mesh,metadata}),/triangle|non-finite/);
  }
  for(const meta of [{...metadata,extent_m:0},{...metadata,mesh_step_m:NaN},{...metadata,origin:{lon:0,lat:90}},
    {...metadata,vertex_count:3},{...metadata,surface_vertex_count:3},{...metadata,mesh_step_m:Number.MIN_VALUE}]) {
    assert.throws(()=>createMeshSurfaceSampler({mesh:quad,metadata:meta}),/Surface|surface|positive|count|index/);
  }
});

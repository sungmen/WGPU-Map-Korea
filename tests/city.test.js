import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createTerrainSampler,elevateMesh} from '../dist/terrain.js';
import {urbanWeight,urbanHeight,urbanSurfaceMesh} from '../dist/city.js';
const json=name=>JSON.parse(readFileSync(new URL('../dist/data/'+name+'.json',import.meta.url),'utf8'));
const floats=name=>{const b=readFileSync(new URL('../dist/data/'+name+'.bin',import.meta.url));return new Float32Array(b.buffer,b.byteOffset,b.byteLength/4);};
const city=json('city'),regional=json('terrain');
const grid=floats('city-grid'),raw=floats('terrain-grid');
const citySampler=createTerrainSampler(city,grid),surfaceSampler=createTerrainSampler(regional,raw);

test('urban ground estimate retains relief while reducing surface objects',()=>{
  assert.equal(grid.length,city.grid_size**2);assert.equal(city.exaggeration,1);
  let lowered=0;
  for(let row=0;row<city.grid_size;row++)for(let col=0;col<city.grid_size;col++) {
    const value=grid[row*city.grid_size+col],surface=surfaceSampler.local(col*30-2400,row*30-2400);
    assert.ok(Number.isFinite(value));assert.ok(value<=surface+.001);
    if(surface-value>1)lowered++;
  }
  assert.ok(lowered>100);assert.ok(Math.max(...grid)-Math.min(...grid)>70);
  assert.ok(Math.abs(citySampler.local(0,0)-city.center_elevation_m)<.1);
});
test('urban edge joins either regional relief or the flat basemap continuously',()=>{
  assert.equal(urbanWeight(0,0,city),1);assert.equal(urbanWeight(2400,0,city),0);
  assert.equal(urbanWeight(2600,0,city),0);
  assert.equal(urbanHeight(2400,0,city,citySampler,surfaceSampler,false),0);
  assert.equal(urbanHeight(2400,0,city,citySampler,surfaceSampler,true),surfaceSampler.local(2400,0));
  assert.ok(Math.abs(urbanHeight(2399.99,0,city,citySampler,surfaceSampler,true)-surfaceSampler.local(2400,0))<.01);
});
test('urban surface and contours share ground elevations without altering original geometry',()=>{
  const flat=floats('city'),layer={id:'city',flatMesh:flat};
  assert.equal(flat.length,city.vertex_count*10);assert.equal(city.contour_interval_m,5);
  const mesh=urbanSurfaceMesh(layer,city,citySampler,surfaceSampler,true);
  let contours=0,surface=0;
  for(let i=0;i<mesh.length;i+=10) {
    const contour=mesh[i+9]===-3;if(contour)contours++;else surface++;
    assert.ok(Math.abs(mesh[i+1]-urbanHeight(mesh[i],mesh[i+2],city,citySampler,surfaceSampler,true)-(contour?.35:0))<.001);
  }
  assert.equal(surface,city.surface_vertex_count);assert.equal(contours,city.vertex_count-surface);
  assert.notEqual(mesh,flat);
});
test('all urban building footings meet the ground and roofs retain building heights',()=>{
  const metadata=json('local'),flat=floats('scene');
  const ground=(x,z)=>citySampler.local(x,z);
  const raised=elevateMesh({id:'buildings',flatMesh:flat,metadata},{estimatedGround:ground,local:ground});
  const buildings=new Map(metadata.buildings.map(b=>[b.id,b]));
  let footings=0,roofVertices=0;
  for(let i=0;i<flat.length;i+=10) {
    if(Math.abs(flat[i+1])<.001) {
      assert.ok(Math.abs(raised[i+1]-ground(flat[i],flat[i+2]))<.001);footings++;
    } else {
      const [x0,z0,x1,z1]=buildings.get(flat[i+9]).bounds;
      assert.ok(Math.abs(raised[i+1]-flat[i+1]-ground((x0+x1)/2,(z0+z1)/2))<.001);roofVertices++;
    }
  }
  assert.ok(footings>100);assert.ok(roofVertices>100);
});

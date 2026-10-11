import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createTerrainSampler,elevateMesh} from '../dist/terrain.js';
import {localToLngLat} from '../dist/projection.js';
const metadata=JSON.parse(readFileSync(new URL('../dist/data/terrain.json',import.meta.url),'utf8'));
const bytes=readFileSync(new URL('../dist/data/terrain-grid.bin',import.meta.url));
const grid=new Float32Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/4);
const sampler=createTerrainSampler(metadata,grid);

test('height interpolation handles the whole grid including its boundaries and missing coverage',()=>{
  const m={origin:metadata.origin,grid_size:3,grid_step_m:10,extent_m:10};
  const plane=createTerrainSampler(m,new Float32Array([10,20,30,30,40,50,50,60,70]));
  assert.equal(plane.local(-10,-10),10);
  assert.equal(plane.local(10,10),70);
  assert.equal(plane.local(5,5),55);
  const [lon,lat]=localToLngLat(0,0,m.origin);
  assert.ok(Math.abs(plane.geographic(lon,lat)-40)<1e-6);
  assert.equal(plane.local(10.01,0),null);
  assert.equal(plane.local(NaN,0),null);
  assert.throws(()=>createTerrainSampler(m,new Float32Array(1)),/mismatch/);
});

test('retained DSM heights are finite and mountain elevations use the actual geographic grid',()=>{
  assert.equal(grid.length,metadata.grid_size**2);
  assert.equal(metadata.exaggeration,1);
  assert.match(metadata.height_type,/DSM/);
  assert.equal(metadata.vertical_datum,'EGM2008');
  assert.ok(Math.abs(sampler.local(0,0)-metadata.center_elevation_m)<.1);
  for(const value of grid)assert.ok(Number.isFinite(value)&&value>=0&&value<1000);
  for(const name of ['산2','산3','산1']) {
    const peak=metadata.peaks.find(p=>p.name===name);
    const sampled=sampler.geographic(peak.lon,peak.lat);
    assert.ok(Math.abs(sampled-peak.surface_elevation_m)<12,'two-stage resampling keeps the peak sample close');
  }
  assert.ok(sampler.geographic(126.9774000,37.6587000)>640);
  assert.equal(sampler.geographic(126.978,37.566),null);
});

test('terrain triangles retain unexaggerated grid elevations and normalized slope normals',()=>{
  const bytes=readFileSync(new URL('../dist/data/terrain.bin',import.meta.url));
  assert.equal(bytes.length,metadata.vertex_count*40);
  assert.equal(metadata.vertex_count%3,0);
  const view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  for(let offset=0;offset<bytes.length;offset+=40*193) {
    const values=Array.from({length:10},(_,i)=>view.getFloat32(offset+4*i,true));
    assert.ok(values.every(Number.isFinite));
    assert.ok(Math.abs(values[1]-sampler.local(values[0],values[2]))<.001);
    assert.ok(Math.abs(Math.hypot(...values.slice(3,6))-1)<1e-5);
  }
});

test('terrain toggle geometry uses one base per building and restores the untouched flat mesh',()=>{
  const flat=new Float32Array([0,0,0,0,1,0,1,1,1,1, 10,50,10,0,1,0,1,1,1,1]);
  const layer={id:'buildings',flatMesh:flat,metadata:{buildings:[{id:1,bounds:[0,0,10,10]}]}};
  const raised=elevateMesh(layer,{estimatedGround:()=>18});
  assert.equal(raised[1],18);assert.equal(raised[11],68);
  assert.equal(flat[1],0);assert.equal(flat[11],50);
  const subway=elevateMesh({id:'subway',flatMesh:flat,metadata:{}},{estimatedGround:()=>99});
  assert.ok(Math.abs(subway[1]-21.42)<1e-5);
});

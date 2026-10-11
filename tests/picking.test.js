import test from 'node:test';
import assert from 'node:assert/strict';
import {pickBuildings,projectPoint} from '../dist/picking.js';

const identity=new Float32Array([1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]);
const viewport={width:100,height:100};
const perspective=new Float32Array([1,0,0,0,0,1,0,0,0,0,0,1,0,0,.5,0]);
const triangle=(id,points)=>points.flatMap(position=>[...position,0,1,0,1,1,1,id]);
const roof=(id,depth)=>triangle(id,[[-.6,.6,depth],[-.6,-.6,depth],[.6,-.6,depth]]);
const mesh=(...triangles)=>new Float32Array(triangles.flat());
const close=(actual,expected)=>assert.ok(Math.abs(actual-expected)<1e-6,`${actual} differs from ${expected}`);

test('screen picking hits roof and slanted wall triangles at their projected CSS positions',()=>{
  const roofHits=pickBuildings(mesh(roof(4,.4)),identity,{x:30,y:60},viewport);
  assert.equal(roofHits.length,1);assert.equal(roofHits[0].id,4);close(roofHits[0].depth,.4);
  const wall=triangle(8,[[-.6,-.6,.8],[.6,-.6,.8],[.6,.6,.2]]);
  const wallHits=pickBuildings(mesh(wall),identity,{x:60,y:50},viewport);
  assert.equal(wallHits.length,1);assert.equal(wallHits[0].id,8);close(wallHits[0].depth,.5);
  assert.deepEqual(pickBuildings(mesh(roof(4,.4)),identity,{x:80,y:20},viewport),[]);
});
test('overlapping buildings are ordered front to back, deduplicated, and tied by ID',()=>{
  const hits=pickBuildings(mesh(roof(9,.7),roof(3,.4),roof(9,.2),roof(7,.2)),identity,{x:30,y:60},viewport);
  assert.deepEqual(hits.map(hit=>hit.id),[7,9,3]);
  close(hits[0].depth,.2);close(hits[1].depth,.2);close(hits[2].depth,.4);
});
test('perspective divide and screen-linear depth preserve the actual visible triangle',()=>{
  assert.deepEqual(projectPoint([1,1,2],perspective,viewport),{x:75,y:25,depth:.25});
  const points=triangle(5,[[-1,-1,2],[1,-1,2],[0,1,1]]);
  const hits=pickBuildings(mesh(points),perspective,{x:50,y:50},viewport);
  assert.equal(hits.length,1);assert.equal(hits[0].id,5);close(hits[0].depth,1/3);
  assert.deepEqual(pickBuildings(mesh(points),perspective,{x:90,y:90},viewport),[]);
});
test('homogeneous clipping keeps partially visible triangles and rejects geometry outside clip depth',()=>{
  const near=triangle(6,[[-.5,-.5,-.5],[.5,-.5,.5],[0,.5,.5]]);
  const hits=pickBuildings(mesh(near),identity,{x:50,y:50},viewport);
  assert.equal(hits.length,1);assert.equal(hits[0].id,6);close(hits[0].depth,.25);
  const crossingEye=triangle(8,[[-.8,-.5,-1],[.8,-.5,2],[0,.8,2]]);
  const crossingHits=pickBuildings(mesh(crossingEye),perspective,{x:50,y:50},viewport);
  assert.equal(crossingHits.length,1);assert.equal(crossingHits[0].id,8);
  assert.ok(crossingHits[0].depth>=0&&crossingHits[0].depth<=1);
  assert.deepEqual(pickBuildings(mesh(roof(1,-.1),roof(2,1.2)),identity,{x:30,y:60},viewport),[]);
  assert.deepEqual(pickBuildings(mesh(roof(1,-1)),perspective,{x:30,y:60},viewport),[]);
  assert.equal(projectPoint([0,0,-1],perspective,viewport),null);
  assert.equal(projectPoint([0,0,0],perspective,viewport),null);
});
test('invalid coordinates, matrices, IDs, viewports, and degenerate triangles safely return no hit',()=>{
  const valid=mesh(roof(1,.4));
  const cases=[
    [new Float32Array(20),identity,{x:30,y:60},viewport],
    [valid,new Float32Array(16).fill(NaN),{x:30,y:60},viewport],
    [valid,identity,{x:NaN,y:60},viewport],
    [valid,identity,{x:-1,y:60},viewport],
    [valid,identity,{x:30,y:60},{width:0,height:100}],
    [null,identity,{x:30,y:60},viewport],
    [mesh(triangle(1,[[0,0,.4],[0,0,.4],[0,0,.4]])),identity,{x:50,y:50},viewport]
  ];
  for(const args of cases)assert.deepEqual(pickBuildings(...args),[]);
  const broken=valid.slice();broken[0]=NaN;
  assert.deepEqual(pickBuildings(broken,identity,{x:30,y:60},viewport),[]);
  const mismatched=valid.slice();mismatched[19]=2;
  assert.deepEqual(pickBuildings(mismatched,identity,{x:30,y:60},viewport),[]);
  const invalidId=valid.slice();invalidId[9]=NaN;
  assert.deepEqual(pickBuildings(invalidId,identity,{x:30,y:60},viewport),[]);
  assert.deepEqual(pickBuildings(new Float32Array(),identity,{x:30,y:60},viewport),[]);
  assert.equal(projectPoint([Infinity,0,.5],identity,viewport),null);
  assert.equal(projectPoint([0,0,1.5],identity,viewport),null);
  assert.equal(projectPoint([0,0,.5],identity,{width:100,height:NaN}),null);
});

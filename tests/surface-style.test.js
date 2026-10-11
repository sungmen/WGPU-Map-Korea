import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {SLOPE_STOPS,slopeDegrees,slopeColor,surfaceVertexCount} from '../dist/surface-style.js';

const close=(actual,expected,tolerance=1e-10)=>assert.ok(Math.abs(actual-expected)<tolerance,`${actual} ≠ ${expected}`);
const normal=degrees=>[Math.sin(degrees*Math.PI/180),Math.cos(degrees*Math.PI/180),0];
const readLayer=id=>{
  const bytes=readFileSync(new URL(`../dist/data/${id}.bin`,import.meta.url));
  return {id,metadata:JSON.parse(readFileSync(new URL(`../dist/data/${id}.json`,import.meta.url),'utf8')),
    flatMesh:new Float32Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/4)};
};

test('slope angle is independent of normal magnitude, sign and horizontal direction',()=>{
  for(const degrees of [0,7.5,15,30,45,60,90]) {
    const n=normal(degrees);close(slopeDegrees(n),degrees);
    for(const scale of [1e-300,3,1e300,-7])close(slopeDegrees(n.map(value=>value*scale)),degrees);
    close(slopeDegrees([n[0]/Math.SQRT2,n[1],n[0]/Math.SQRT2]),degrees);
  }
  close(slopeDegrees(new Float32Array([0,8,0])),0);
  close(slopeDegrees([3,0,4]),90);
});

test('undefined and non-finite normals give a finite flat fallback',()=>{
  for(const n of [null,undefined,[],[1,2],[0,0,0],[NaN,1,0],[0,Infinity,0],[0,1,-Infinity]]) {
    assert.equal(slopeDegrees(n),0);
    assert.deepEqual(slopeColor(n),SLOPE_STOPS[0].color);
  }
});

test('slope colors match legend stops, interpolate smoothly and clamp steep slopes to red',()=>{
  for(const {degrees,color} of SLOPE_STOPS) {
    const result=slopeColor(normal(degrees));
    result.forEach((value,index)=>close(value,color[index]));
  }
  const midpoint=slopeColor(normal(22.5));
  midpoint.forEach((value,index)=>close(value,(SLOPE_STOPS[1].color[index]+SLOPE_STOPS[2].color[index])/2));
  for(const degrees of [45,60,90])slopeColor(normal(degrees)).forEach((value,index)=>close(value,SLOPE_STOPS[3].color[index]));
  for(const stop of [15,30,45]) {
    const before=slopeColor(normal(stop-.00001)),after=slopeColor(normal(stop+.00001));
    before.forEach((value,index)=>assert.ok(Math.abs(value-after[index])<.00001));
  }
  for(let angle=0;angle<=90;angle++)assert.ok(slopeColor(normal(angle)).every(value=>Number.isFinite(value)&&value>=0&&value<=1));
});

test('actual urban and mountain GPU normals provide finite slope colors across retained relief',()=>{
  for(const id of ['city','terrain']) {
    const layer=readLayer(id),count=id==='city'?layer.metadata.surface_vertex_count:layer.flatMesh.length/10;
    let maximum=0;
    for(let vertex=0;vertex<count;vertex++) {
      const offset=vertex*10,n=layer.flatMesh.subarray(offset+3,offset+6),degrees=slopeDegrees(n);
      assert.ok(Number.isFinite(degrees)&&degrees>=0&&degrees<=90);
      assert.ok(slopeColor(n).every(value=>Number.isFinite(value)&&value>=0&&value<=1));
      maximum=Math.max(maximum,degrees);
    }
    assert.ok(maximum>20&&maximum<45,'retained surface contains meaningful gradients');
  }
});

test('city contour draw limits use the retained surface boundary without altering GPU geometry',()=>{
  const city=readLayer('city'),before=city.flatMesh.slice();
  assert.equal(surfaceVertexCount(city,true),230796);
  assert.equal(surfaceVertexCount(city,false),153600);
  assert.equal(city.flatMesh[153599*10+9],-2);
  assert.equal(city.flatMesh[153600*10+9],-3);
  for(const visible of [true,false,true,false])assert.equal(surfaceVertexCount(city,visible)%3,0);
  assert.deepEqual(city.flatMesh,before);
  const terrain=readLayer('terrain');
  assert.equal(surfaceVertexCount(terrain,false),terrain.metadata.vertex_count);
  const uploaded=city.flatMesh.slice(0,900);
  assert.equal(surfaceVertexCount({...city,uploadedMesh:uploaded},false),90,'current uploaded mesh bounds the draw limit');
});

test('draw counts remain complete triangles within available buffers for incomplete metadata',()=>{
  const mesh=new Float32Array(103);
  assert.equal(surfaceVertexCount({id:'city',mesh,metadata:{surface_vertex_count:8}},false),6);
  for(const surface_vertex_count of [NaN,Infinity,-3,3.5,undefined])
    assert.equal(surfaceVertexCount({id:'city',mesh,metadata:{surface_vertex_count}},false),9);
  assert.equal(surfaceVertexCount({id:'city',mesh,metadata:{surface_vertex_count:300}},false),9);
  assert.equal(surfaceVertexCount({id:'buildings',mesh,metadata:{surface_vertex_count:3}},false),9);
  assert.equal(surfaceVertexCount({id:'city'}),0);
  assert.equal(surfaceVertexCount(null),0);
});

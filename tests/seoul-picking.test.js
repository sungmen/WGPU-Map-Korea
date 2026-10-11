import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {gunzipSync} from 'node:zlib';
import {pickBuildings,projectPoint} from '../dist/picking.js';
import {createBuildingPicker} from '../dist/beta_2/building-picking.js';

const identity=new Float32Array([1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]);
const perspective=new Float32Array([1,0,0,0,0,1,0,0,0,0,0,1,0,0,.5,0]);
const view={width:1299,height:711};
const triangle=(id,points)=>points.flatMap(p=>[...p,0,1,0,1,1,1,id]);
const roof=(id,depth,x=0)=>triangle(id,[[x-.2,.2,depth],[x-.2,-.2,depth],[x+.2,-.2,depth]]);
const mesh=(...values)=>new Float32Array(values.flat());
function same(data,matrix,points,viewport=view) {
  const indexed=createBuildingPicker(data);
  for(const point of points)assert.deepEqual(indexed.pick(matrix,point,viewport),pickBuildings(data,matrix,point,viewport));
  return indexed;
}

test('indexed picking retains every overlapping feature, depth ordering and interleaved triangles',()=>{
  const data=mesh(roof(9,.7),roof(3,.4),roof(9,.2),roof(7,.2),roof(20,.5,.8));
  const picker=same(data,identity,[{x:600,y:380},{x:100,y:100},{x:1100,y:380}]);
  assert.deepEqual(picker.pick(identity,{x:600,y:380},view).map(hit=>hit.id),[7,9,3]);
  assert.ok(picker.stats.testedTriangles<picker.stats.triangleCount);
});
test('projected bounds preserve near clipping, eye-plane crossing and singular matrices',()=>{
  const data=mesh(triangle(6,[[-.5,-.5,-.5],[.5,-.5,.5],[0,.5,.5]]),
    triangle(8,[[-.8,-.5,-1],[.8,-.5,2],[0,.8,2]]),roof(10,1.2));
  const points=Array.from({length:49},(_,i)=>({x:(i%7+.5)*view.width/7,y:(Math.floor(i/7)+.5)*view.height/7}));
  for(const camera of [identity,perspective,new Float32Array(16)])same(data,camera,points);
});
test('a cached immutable mesh index reuses camera bounds and rebuilds for camera or CSS viewport changes',()=>{
  const data=mesh(roof(1,.4)),picker=createBuildingPicker(data);
  assert.equal(createBuildingPicker(data),picker);
  picker.pick(identity,{x:600,y:380},view);picker.pick(identity.slice(),{x:610,y:385},view);
  assert.equal(picker.stats.projectionBuilds,1);
  const moved=identity.slice();moved[12]=.2;
  same(data,moved,[{x:600,y:380}]);assert.equal(picker.stats.projectionBuilds,2);
  same(data,moved,[{x:300,y:190}],{width:650,height:356});assert.equal(picker.stats.projectionBuilds,3);
});
test('invalid picking inputs and malformed feature triangles remain safely ignored',()=>{
  for(const data of [null,new Float32Array(20),mesh(triangle(1,[[0,0,.4],[0,0,.4],[0,0,.4]]))])
    same(data,identity,[{x:600,y:380}]);
  const data=mesh(roof(1,.4));data[19]=2;same(data,identity,[{x:600,y:380}]);
  const picker=createBuildingPicker(mesh(roof(1,.4)));
  assert.deepEqual(picker.pick(identity,{x:-1,y:380},view),[]);
  assert.deepEqual(picker.pick(new Float32Array(16).fill(NaN),{x:600,y:380},view),[]);
  assert.deepEqual(picker.pick(identity,{x:600,y:380},{width:0,height:711}),[]);
});
test('actual Seoul meshes match full triangle picking while testing a small candidate subset',()=>{
  const root=new URL('../dist/beta_2/',import.meta.url);
  const catalog=JSON.parse(readFileSync(new URL('data/buildings-catalog.json',root)));
  const tiles=[...catalog.tiles].sort((a,b)=>{
    const distance=t=>((t.bounds[0]+t.bounds[2])/2)**2+((t.bounds[1]+t.bounds[3])/2)**2;
    return distance(a)-distance(b);
  }).slice(0,3);
  let allTriangles=0,tested=0;
  for(const tile of tiles) {
    const bytes=gunzipSync(readFileSync(new URL(tile.url,root)));
    const data=new Float32Array(bytes.buffer.slice(bytes.byteOffset,bytes.byteOffset+bytes.byteLength));
    const cx=(tile.bounds[0]+tile.bounds[2])/2,cz=(tile.bounds[1]+tile.bounds[3])/2;
    const matrix=new Float32Array([1/2000,0,0,0,0,0,-1/2000,0,0,1/2000,0,0,-cx/2000,-cz/2000,.8,1]);
    const points=Array.from({length:9},(_,i)=>({x:(i%3+.5)*view.width/3,y:(Math.floor(i/3)+.5)*view.height/3}));
    // Include real roof/wall centroids so equivalence checks contain hits.
    const position=[0,1,2].map(axis=>(data[axis]+data[axis+10]+data[axis+20])/3);
    const projected=projectPoint(position,matrix,view);if(projected)points.push(projected);
    const picker=same(data,matrix,points);
    allTriangles+=picker.stats.triangleCount;tested+=picker.stats.testedTriangles;
    assert.equal(picker.stats.copiedBytes,0,'generated building features remain contiguous views');
    const oblique=matrix.slice();oblique[8]=.2/2000;oblique[1]=.15/2000;oblique[5]=1/2000;
    same(data,oblique,points);
  }
  assert.ok(tested<allTriangles/10,`${tested} of ${allTriangles} triangles tested`);
});

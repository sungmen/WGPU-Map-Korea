import test from 'node:test';
import assert from 'node:assert/strict';
import {queryBuildings,summary,inPolygon} from '../dist/geometry.js';
const square=(x,z,size)=>[[x,z],[x+size,z],[x+size,z+size],[x,z+size],[x,z]];
const building=(id,polygons,kind='registered',height=20)=>({id,polygons,bounds:[0,0,20,20],kind,height});
test('Includes boundary crossings and excludes selections wholly within courtyard holes',()=>{
  const courtyard=building(1,[[square(0,0,20),square(5,5,10)]]);
  assert.equal(queryBuildings([courtyard],square(7,7,2)).length,0);
  assert.equal(queryBuildings([courtyard],square(18,18,5)).length,1);
  assert.equal(queryBuildings([courtyard],square(20,1,2)).length,1);
});
test('Supports MultiPolygon footprints and rejects empty regions',()=>{
  const multipart=building(1,[[square(0,0,3)],[square(10,10,3)]]);
  assert.equal(queryBuildings([multipart],square(11,11,1)).length,1);
  assert.equal(queryBuildings([multipart],square(5,5,1)).length,0);
  assert.equal(inPolygon([2,2],[square(0,0,3)]),true);
});
test('Registered height averages exclude estimates and unknown display markers',()=>{
  const stats=summary([{kind:'registered',height:20},{kind:'registered',height:40},{kind:'estimated',height:90},{kind:'unknown',height:null}]);
  assert.equal(stats.mean,30);assert.equal(stats.max,40);assert.equal(stats.total,4);
  assert.deepEqual(stats.histogram,[0,1,1,1]);assert.equal(summary([]).mean,null);
});

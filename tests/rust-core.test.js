import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import init,{CpuMesh} from '../dist/pkg/korea_map.js';
import {pickBuildings} from './fixtures/reference-picking.js';
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});
const identity=new Float32Array([1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]);
const perspective=new Float32Array([1,0,0,0,0,1,0,0,0,0,0,1,0,0,.5,0]);
const view={width:1299,height:711};
const triangle=(id,points)=>points.flatMap(p=>[...p,0,1,0,1,1,1,id]);
const roof=(id,z,x=0)=>triangle(id,[[x-.2,.2,z],[x-.2,-.2,z],[x+.2,-.2,z]]);
function owned(mesh,ids=[...new Set(mesh.filter((_,i)=>i%10===9))]) {
 return new CpuMesh(mesh,mesh.byteLength,mesh.length/10,32*1048576,new Uint32Array(ids));
}
function compare(mesh,native,camera,points,viewport=view) {
 for(const point of points){
  const pairs=native.pick(camera,point.x,point.y,viewport.width,viewport.height),actual=[];
  for(let i=0;i<pairs.length;i+=2)actual.push({id:pairs[i],depth:pairs[i+1]});
  const expected=pickBuildings(mesh,camera,point,viewport);
  assert.deepEqual(actual.map(h=>h.id),expected.map(h=>h.id));
  for(let i=0;i<actual.length;i++)assert.ok(Math.abs(actual[i].depth-expected[i].depth)<1e-12);
 }
}
test('actual WASM picker retains overlapping IDs and interleaved triangles',()=>{
 const mesh=new Float32Array([roof(9,.7),roof(3,.4),roof(9,.2),roof(7,.2),roof(20,.5,.8)].flat());const native=owned(mesh);
 try {compare(mesh,native,identity,[{x:600,y:380},{x:1100,y:380},{x:10,y:10}]);
  native.pick(identity,600,380,view.width,view.height);assert.equal(native.pick_stats()[3],1);
  native.pick(identity,300,190,650,356);assert.equal(native.pick_stats()[3],2);
 }finally{native.free();}
});
test('WASM homogeneous clipping matches reference at eye/near/far planes and singular cameras',()=>{
 const mesh=new Float32Array([triangle(6,[[-.5,-.5,-.5],[.5,-.5,.5],[0,.5,.5]]),triangle(8,[[-.8,-.5,-1],[.8,-.5,2],[0,.8,2]]),roof(10,1.2)].flat());
 const native=owned(mesh),points=Array.from({length:81},(_,i)=>({x:(i%9+.5)*view.width/9,y:(Math.floor(i/9)+.5)*view.height/9}));
 try{for(const camera of [identity,perspective,new Float32Array(16)])compare(mesh,native,camera,points);
  assert.equal(native.pick(new Float32Array(16).fill(NaN),600,380,1299,711).length,0);
 }finally{native.free();}
});
test('WASM admission rejects invalid size, nonfinite data and metadata/triangle mismatch',()=>{
 const data=new Float32Array(roof(1,.4));
 assert.throws(()=>new CpuMesh(data,120,3,119,new Uint32Array([1])));
 assert.throws(()=>owned(data,[2]));assert.throws(()=>owned(data,[1,1]));
 data[29]=2;assert.throws(()=>owned(data,[1,2]));data[29]=1;data[0]=NaN;assert.throws(()=>owned(data));
});
test('actual WASM retains 28B vertices and rejects unsupported packed attributes',()=>{
 const data=new Float32Array(roof(1,.4)),native=owned(data);
 try{assert.equal(native.length(),30);assert.equal(native.byte_length(),84);compare(data,native,identity,[{x:600,y:380}]);}finally{native.free();}
 for(const [offset,value] of [[3,1.01],[4,-1.01],[6,-.01],[8,1.01]]){const bad=data.slice();bad[offset]=value;assert.throws(()=>owned(bad));}
});
test('actual WASM batches coverage for 777 building bounds and rejects invalid input',async()=>{
 const module=await import('../dist/pkg/korea_map.js');
 const bounds=new Float64Array(Array.from({length:777},()=>[0,0,1,1]).flat());
 assert.deepEqual(Array.from(module.coverage_mask(bounds,new Float64Array([0,0,1,1]))),Array(777).fill(1));
 assert.deepEqual(Array.from(module.coverage_mask(new Float64Array(5),new Float64Array(4))),[]);
});

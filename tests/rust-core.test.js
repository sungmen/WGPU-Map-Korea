import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {gunzipSync} from 'node:zlib';
import init,{CpuMesh} from '../dist/pkg/korea_map.js';
import {pickBuildings,projectPoint} from '../dist/picking.js';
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
test('actual Seoul Rust/WASM picking agrees with full triangle reference and bounds index memory',()=>{
 const root=new URL('../dist/beta_2/',import.meta.url),catalog=JSON.parse(readFileSync(new URL('data/buildings-catalog.json',root)));
 const distance=t=>((t.bounds[0]+t.bounds[2])/2)**2+((t.bounds[1]+t.bounds[3])/2)**2;
 let tested=0,total=0;
 for(const tile of [...catalog.tiles].sort((a,b)=>distance(a)-distance(b)).slice(0,3)){
  const bytes=gunzipSync(readFileSync(new URL(tile.url,root))),mesh=new Float32Array(bytes.buffer.slice(bytes.byteOffset,bytes.byteOffset+bytes.byteLength));
  const metadata=JSON.parse(gunzipSync(readFileSync(new URL(tile.metadataUrl,root))));const native=owned(mesh,metadata.buildings.map(b=>b.id));
  try{
   const cx=(tile.bounds[0]+tile.bounds[2])/2,cz=(tile.bounds[1]+tile.bounds[3])/2;
   const camera=new Float32Array([1/2000,0,0,0,0,0,-1/2000,0,0,1/2000,0,0,-cx/2000,-cz/2000,.8,1]);
   const points=Array.from({length:9},(_,i)=>({x:(i%3+.5)*view.width/3,y:(Math.floor(i/3)+.5)*view.height/3}));
   const p=projectPoint([0,1,2].map(a=>(mesh[a]+mesh[a+10]+mesh[a+20])/3),camera,view);if(p)points.push(p);
   compare(mesh,native,camera,points);
   const stats=native.pick_stats();tested+=stats[5];total+=stats[1];
   assert.ok(stats[2]<=metadata.buildings.length*160,'contiguous buildings need no per-triangle index');
   const oblique=camera.slice();oblique[8]=.2/2000;oblique[1]=.15/2000;oblique[5]=1/2000;compare(mesh,native,oblique,points);
  }finally{native.free();}
 }
 assert.ok(tested<total/10);
});

test('real WASM owners survive GPU reset and are freed on eviction and late arrival',async()=>{
 const module=await import('../dist/pkg/korea_map.js');
 const {importNativeMesh,validateNativeResource}=await import('../dist/beta_2/native-resources.js');
 const {createTileStream}=await import('../dist/beta_2/tile-stream.js');
 const vertices=new Float32Array(roof(1,.4)),bytes=new Uint8Array(vertices.buffer),descriptor={byteLength:120,vertexCount:3};
 const resources=[],tiles=[{key:'a',bounds:[0,0,1,1],byteLength:120},{key:'b',bounds:[2,0,3,1],byteLength:120}];
 const resource=()=>{const r=importNativeMesh(module,bytes,descriptor);resources.push(r);return r;};
 let uploads=0;
 const stream=createTileStream({load:resource,upload:()=>{uploads++;},remove:()=>{},maxActive:1,maxCached:1,
  validateResource:validateNativeResource,resourceBytes:r=>r.cpuBytes,disposeResource:r=>r.dispose()});
 const view={tiles,center:[.5,.5],bounds:[0,0,1,1]};stream.update(view);await stream.idle();
 stream.resetGpu();assert.equal(uploads,2);assert.equal(resources[0].disposed,false);
 stream.update({...view,bounds:[2,0,3,1],center:[2.5,.5]});await stream.idle();assert.equal(resources[0].disposed,true);
 stream.dispose();stream.dispose();assert.equal(resources[1].disposed,true);
 let resolve;const late=new Promise(r=>{resolve=r;});
 const s=createTileStream({load:()=>late,upload:()=>assert.fail('late upload'),remove:()=>{},validateResource:validateNativeResource,disposeResource:r=>r.dispose()});
 s.update(view);await new Promise(r=>setImmediate(r));s.dispose();const abandoned=resource();resolve(abandoned);await s.idle();assert.equal(abandoned.disposed,true);
});

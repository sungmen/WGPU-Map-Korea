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
test('actual WASM retains 28B vertices and rejects unsupported packed attributes',()=>{
 const data=new Float32Array(roof(1,.4)),native=owned(data);
 try{assert.equal(native.length(),30);assert.equal(native.byte_length(),84);compare(data,native,identity,[{x:600,y:380}]);}finally{native.free();}
 for(const [offset,value] of [[3,1.01],[4,-1.01],[6,-.01],[8,1.01]]){const bad=data.slice();bad[offset]=value;assert.throws(()=>owned(bad));}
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
   assert.equal(native.byte_length(),mesh.length/10*28);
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

test('actual WASM ground/projection/camera kernels match the original Float64-first calculations',async()=>{
 const module=await import('../dist/pkg/korea_map.js');const {groundSampler,lngLatToLocal}=await import('../dist/beta_2/data-loader.js');
 const {overlayMatrix,localToLngLat}=await import('../dist/projection.js');const origin={lon:126.978,lat:37.5665};
 const metadata={origin,extent_m:30,grid:{rows:3,columns:3,step_m:30}},values=new Float32Array([0,10,20,10,20,30,20,30,40]);
 const field=new module.GroundField(values,3,30,30,origin.lon,origin.lat),reference=groundSampler(metadata,values);
 try {
  for(const position of [[0,0],[15,15],[-20,10]]){const ll=localToLngLat(...position,origin);assert.ok(Math.abs(field.sample(...ll)-reference(...ll))<1e-7);}
  assert.equal(field.local(30,30),40);assert.equal(field.local(30.01,0),undefined);assert.equal(field.sample(NaN,0),undefined);
  for(const p of [[126.978,37.5665],[127.20,37.68],[126.70,37.40]]){
   const actual=module.local_coordinates(...p,origin.lon,origin.lat),expected=lngLatToLocal(...p,origin);actual.forEach((v,i)=>assert.ok(Math.abs(v-expected[i])<1e-7));
  }
  for(const matrix of [Array.from(identity),[1000,2,3,4,5,1200,7,8,9,10,1100,12,-500,-600,-700,16]]){
   assert.deepEqual(module.compose_camera(new Float64Array(matrix),origin.lon,origin.lat),overlayMatrix(matrix,origin));
  }
  assert.throws(()=>new module.GroundField(new Float32Array(8),3,30,30,origin.lon,origin.lat));
  assert.throws(()=>module.compose_camera(new Float64Array(16).fill(NaN),origin.lon,origin.lat));
 }finally{field.free();}
});
test('WASM batched coverage and tile priorities preserve seams and detect holes',async()=>{
 const module=await import('../dist/pkg/korea_map.js');const {hasTerrainCoverage}=await import('../dist/beta_2/terrain-coverage.js');
 const tiles=[{bounds:[0,0,10,10]},{bounds:[10,0,20,10]}],buildings=[[5,2,15,8],[0,0,10,10],[19,0,21,10]];
 const masks=module.coverage_mask(new Float64Array(buildings.flat()),new Float64Array(tiles.flatMap(t=>t.bounds)));
 assert.deepEqual(Array.from(masks),buildings.map(b=>Number(hasTerrainCoverage(b,tiles))));
 assert.equal(module.coverage_mask(new Float64Array([5,2,15,8]),new Float64Array([0,0,9,10,10,0,20,10]))[0],0);
 const index=new module.TileIndex(new Float64Array([0,0,10,10,10,0,20,10,20,0,30,10]),['a','b','c']);
 try{assert.deepEqual(Array.from(index.visible(new Float64Array([10,0,20,10]),15,5)),[1,0,2]);
  assert.throws(()=>index.visible(new Float64Array([0,0,1,1]),NaN,0));
  assert.throws(()=>new module.TileIndex(new Float64Array([0,0,1,1,0,0,1,1]),['a','a']));
 }finally{index.free();}
});
test('native geographic context releases provisional owners when a catalog is invalid',async()=>{
 const module=await import('../dist/pkg/korea_map.js'),{createNativeGeo}=await import('../dist/beta_2/native-resources.js');
 const bytes=new Uint8Array(new Float32Array(9).buffer),meta={origin:{lon:126.978,lat:37.5665},extent_m:30,grid:{rows:3,columns:3,step_m:30}};
 const valid={tiles:[{key:'a',bounds:[0,0,10,10]}]};
 assert.throws(()=>createNativeGeo(module,bytes,meta,valid,{tiles:[{key:'bad',bounds:[0,0,0,10]}]}));
 const good=createNativeGeo(module,bytes,meta,valid,valid);assert.equal(good.field.local(0,0),0);good.dispose();good.dispose();
});

test('native geographic context rejects trailing, short, unaligned and oversized grid bytes before creating owners',async()=>{
 const module=await import('../dist/pkg/korea_map.js'),{createNativeGeo}=await import('../dist/beta_2/native-resources.js');
 const meta={origin:{lon:126.978,lat:37.5665},extent_m:30,grid:{rows:3,columns:3,step_m:30}};
 const catalog={tiles:[{key:'a',bounds:[0,0,10,10]}]};
 let created=0;const guarded={...module,GroundField:class {constructor(){created++;throw new Error('Rust owner must not be created');}}};
 const invalid=[null,new ArrayBuffer(36),new Uint8Array(37),new Uint8Array(35),new Uint8Array(32),new Uint8Array(40),new Uint8Array(new ArrayBuffer(40),1,36)];
 for(const bytes of invalid){assert.throws(()=>createNativeGeo(guarded,bytes,meta,catalog,catalog),/ground grid/i);
  assert.throws(()=>createNativeGeo(module,bytes,meta,catalog,catalog),/ground grid/i);}
 for(const rows of [NaN,1,3.5,2049,Number.MAX_SAFE_INTEGER]){
  const bad={...meta,grid:{...meta.grid,rows,columns:rows}};
  assert.throws(()=>createNativeGeo(guarded,new Uint8Array(36),bad,catalog,catalog),/ground grid/i);
 }
 assert.throws(()=>createNativeGeo(guarded,new Uint8Array(36),{...meta,byteLength:37},catalog,catalog),/ground grid/i);
 const oversizedRows=2049,oversized=new Uint8Array(oversizedRows*oversizedRows*4);
 assert.throws(()=>createNativeGeo(guarded,oversized,{...meta,grid:{...meta.grid,rows:oversizedRows,columns:oversizedRows}},catalog,catalog),/ground grid/i);
 assert.equal(created,0);
 const good=createNativeGeo(module,new Uint8Array(36),meta,catalog,catalog);assert.equal(good.field.local(0,0),0);good.dispose();
});

test('actual WASM overview policy keeps city terrain coarse and supports 777 covered building sources',async()=>{
 const module=await import('../dist/pkg/korea_map.js');
 for(const [zoom,enabled,expected] of [[9,true,0],[10.8,true,0],[13,true,1],[14.299,true,1],[14.3,true,6],[14.3,false,1],[15.3,false,2]])
  assert.equal(module.building_view_policy(zoom,enabled),expected);
 assert.throws(()=>module.building_view_policy(NaN,true));
 const bounds=new Float64Array(Array.from({length:777},()=>[0,0,1,1]).flat());
 assert.deepEqual(Array.from(module.coverage_mask(bounds,new Float64Array([0,0,1,1]))),Array(777).fill(1));
 assert.deepEqual(Array.from(module.coverage_mask(new Float64Array(5),new Float64Array(4))),[]);
});

test('real 48B WASM overview owners remain compact, validate admission and survive reset without downloading',async()=>{
 const module=await import('../dist/pkg/korea_map.js');
 const {importNativeInstances,validateNativeInstances}=await import('../dist/beta_2/native-resources.js');
 const {createTileStream}=await import('../dist/beta_2/tile-stream.js');
 const root=new URL('../dist/beta_2/',import.meta.url),catalog=JSON.parse(readFileSync(new URL('data/overview-catalog.json',root)));
 const tile=catalog.tiles[20],descriptor=tile.lods.coarse,bytes=gunzipSync(readFileSync(new URL(descriptor.url,root)));
 const resource=importNativeInstances(module,bytes,descriptor);
 assert.equal(resource.mesh.instanceCount,tile.instanceCount);assert.equal(resource.mesh.byteLength,tile.instanceCount*48);
 assert.ok(resource.cpuBytes>=bytes.length&&resource.cpuBytes<bytes.length+5000);validateNativeInstances(resource);
 let downloads=0,uploads=0;
 const stream=createTileStream({load:()=>{downloads++;return resource;},upload:()=>uploads++,remove:()=>{},
  validateResource:validateNativeInstances,resourceBytes:r=>r.cpuBytes,disposeResource:r=>r.dispose()});
 stream.update({tiles:[tile],bounds:tile.bounds,center:[0,0],lod:'coarse'});await stream.idle();
 stream.resetGpu();assert.equal(downloads,1);assert.equal(uploads,2);assert.equal(resource.disposed,false);
 stream.dispose();stream.dispose();assert.equal(resource.disposed,true);assert.throws(()=>validateNativeInstances(resource));
 assert.throws(()=>importNativeInstances(module,bytes.subarray(1),descriptor));
 assert.throws(()=>importNativeInstances(module,bytes,{...descriptor,instanceCount:tile.instanceCount+1}));
 for(const offset of [0,16,32]){const bad=Uint8Array.from(bytes);new DataView(bad.buffer,bad.byteOffset).setFloat32(offset,NaN,true);assert.throws(()=>importNativeInstances(module,bad,descriptor));}
 const bad=Uint8Array.from(bytes);new DataView(bad.buffer,bad.byteOffset).setUint32(44,1024,true);assert.throws(()=>importNativeInstances(module,bad,descriptor));
 let resolve;const late=new Promise(r=>{resolve=r;});
 const deferred=createTileStream({load:()=>late,upload:()=>assert.fail('released instance upload'),remove:()=>{},
  validateResource:validateNativeInstances,disposeResource:r=>r.dispose()});
 deferred.update({tiles:[tile],bounds:tile.bounds,center:[0,0],lod:'coarse'});await new Promise(r=>setImmediate(r));deferred.dispose();
 const abandoned=importNativeInstances(module,bytes,descriptor);resolve(abandoned);await deferred.idle();assert.equal(abandoned.disposed,true);
});

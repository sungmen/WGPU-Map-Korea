// Actual retained data; CPU kernel comparison, not GPU time or browser FPS.
import{readFileSync}from'node:fs';import{gunzipSync}from'node:zlib';import assert from'node:assert/strict';
import init,{CpuMesh}from'../dist/pkg/korea_map.js';
import{createBuildingPicker}from'../dist/beta_2/building-picking.js';
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});
const root=new URL('../dist/beta_2/',import.meta.url),catalog=JSON.parse(readFileSync(new URL('data/buildings-catalog.json',root)));
const distance=t=>((t.bounds[0]+t.bounds[2])/2)**2+((t.bounds[1]+t.bounds[3])/2)**2;
const data=[...catalog.tiles].sort((a,b)=>distance(a)-distance(b)).slice(0,24).map(t=>{
 const b=gunzipSync(readFileSync(new URL(t.url,root))),mesh=new Float32Array(b.buffer.slice(b.byteOffset,b.byteOffset+b.byteLength));
 const metadata=JSON.parse(gunzipSync(readFileSync(new URL(t.metadataUrl,root))));return{mesh,ids:new Uint32Array(metadata.buildings.map(b=>b.id))};
});
let start=performance.now();const reference=data.map(d=>createBuildingPicker(d.mesh));const jsBuild=performance.now()-start;
start=performance.now();const native=data.map(d=>new CpuMesh(d.mesh,d.mesh.byteLength,d.mesh.length/10,32*1048576,d.ids));const rustImport=performance.now()-start;
const matrix=new Float32Array([1/2000,0,0,0,0,0,-1/2000,0,0,1/2000,0,0,0,0,.8,1]);const viewport={width:1280,height:720},point={x:640,y:360};
const js=()=>reference.map(p=>p.pick(matrix,point,viewport));
const rust=()=>native.map(p=>{const a=p.pick(matrix,point.x,point.y,viewport.width,viewport.height);const h=[];for(let i=0;i<a.length;i+=2)h.push({id:a[i],depth:a[i+1]});return h;});
assert.deepEqual(rust(),js());
const samples=fn=>{const values=[];for(let i=0;i<60;i++){const t=performance.now();fn();values.push(performance.now()-t);}values.sort((a,b)=>a-b);return{medianMs:values[29],p95Ms:values[56]};};
const result={tiles:24,vertices:data.reduce((n,d)=>n+d.mesh.length/10,0),jsBuildMs:jsBuild,rustImportValidationAndBuildMs:rustImport,
 jsIndexBytes:reference.reduce((n,p)=>n+p.stats.indexBytes,0),rustIndexBytes:native.reduce((n,p)=>n+p.pick_stats()[2],0),
 sourceVertexBytes:data.reduce((n,d)=>n+d.mesh.byteLength,0),packedVertexBytes:native.reduce((n,p)=>n+p.byte_length(),0),
 jsClick:samples(js),rustClick:samples(rust),scope:'Node WASM CPU; 60 warm samples, same camera/click; not browser FPS'};
console.log(JSON.stringify(result,null,2));for(const p of native)p.free();

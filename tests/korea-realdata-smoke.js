// Local integration probe: actual nationwide files, hashes, WASM ownership,
// decompression, streaming, admission and atlas. GPU uploads are only recorded:
// this does not create a browser/GPU, measure frame rate or prove rendered pixels.
// Run after building dist/pkg:
//   node tests/korea-realdata-smoke.js [dataset-directory] [view-or-diagnostic.json]
//   node tests/korea-realdata-smoke.js [dataset-directory] --pitch
// --pitch uses the committed pure MapLibre6.13.0 Seoul60->80 camera fixture.
// The large real dataset is optional and this probe is outside `npm test`.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {createHash,webcrypto} from 'node:crypto';
import init,* as native from '../dist/pkg/korea_map.js';
import {createNationalStream} from '../dist/beta_3/stream.js';
import {decodePayload,validateDescriptor,fetchPageBytes,fetchCompressed} from '../dist/beta_3/resources.js';

globalThis.crypto??=webcrypto;
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});
const arguments_=process.argv.slice(2),fixturePitch=arguments_.includes('--pitch'),http=arguments_.includes('--http');
const positional=arguments_.filter(argument=>argument!=='--pitch'&&argument!=='--http');
const pitchMode=fixturePitch||process.env.KOREA_SMOKE_PITCH==='1';
assert.ok(!fixturePitch||positional.length<=1,'--pitch accepts only an optional dataset directory');
const base=resolve(positional[0]??'../data/south-korea/derived/beta_3/korea-261009-footprint-v3');
const manifest=JSON.parse(await readFile(resolve(base,'manifest.json'),'utf8'));
const transportBase=http?`http://127.0.0.1:8091/data/korea/${manifest.datasetId}/`:'http://localhost/data/';
if(http){const response=await fetch(new URL('manifest.json',transportBase));assert.ok(response.ok);assert.deepEqual(await response.json(),manifest,'local server mounts the same immutable dataset');}
const runtime=new native.KoreaRuntime(),atlas=new native.GroundAtlas(),errors=[],downloads=[];
runtime.register_manifest_json(JSON.stringify(manifest));
// Each decoded footprint chunk must fit what its descriptor reserved: the
// adapter's measured ownership plus the candidates Rust charges separately.
const footprintReserved=new Map();let footprintChecked=0;
const registerNode=runtime.register_node_json.bind(runtime),markReady=runtime.mark_resource_ready.bind(runtime);
runtime.register_node_json=text=>{
  for(const r of JSON.parse(text).overview??[])if(r.outlines||r.mesh)footprintReserved.set(r.key,r.cpuBytes);
  return registerNode(text);
};
runtime.mark_resource_ready=(key,cpu,gpu)=>{
  const reserved=footprintReserved.get(key);
  if(reserved!==undefined){
    const kept=cpu+runtime.candidate_cpu_bytes(key);
    assert.ok(kept<=reserved,`${key} keeps ${kept} bytes, over its ${reserved}-byte reservation`);
    footprintChecked++;
  }
  return markReady(key,cpu,gpu);
};
const layers=new Map(),noop=()=>{};
const renderer={
  upload_cpu_layer(id,owner){layers.set(id,owner.byte_length());},
  update_cpu_instances_v2(id,owner){assert.notEqual(manifest.buildingRepresentation,'footprint-v3','original polygon dataset must never render a cube');layers.set(id,owner.count()*56);},
  update_cpu_footprints(id,owner,_opacity,vertices,indices){assert.ok(owner.vertex_count()*28<=vertices);assert.ok(owner.index_count()*4<=indices);assert.ok(owner.byte_length()<=4*1048576);layers.set(id,owner.byte_length());},
  remove_layer(id){layers.delete(id);},set_layer_origin:noop,set_layer_group:noop,set_layer_visible:noop,
  set_layer_opacity:noop,set_layer_occluder:noop,set_layer_surface_style:noop,set_layer_selected_features:noop,
  pick_layer_cpu(){return new Float64Array();}
};
const transport={
  async fetchPageBytes(_base,path,signal,maxBytes){
    signal.throwIfAborted();const bytes=http?await fetchPageBytes(transportBase,path,signal,maxBytes):await readFile(resolve(base,path));signal.throwIfAborted();
    assert.ok(bytes.byteLength<=maxBytes);downloads.push(path);return Uint8Array.from(bytes);
  },
  async fetchCompressed(_base,d,signal){
    validateDescriptor(d);signal.throwIfAborted();const bytes=http?await fetchCompressed(transportBase,d,signal):await readFile(resolve(base,d.url));signal.throwIfAborted();
    assert.equal(bytes.byteLength,d.compressedByteLength);
    assert.equal(createHash('sha256').update(bytes).digest('hex'),d.sha256);
    downloads.push(d.url);return Uint8Array.from(bytes);
  },decodePayload
};
const stream=createNationalStream({module:native,runtime,atlas,base:transportBase,transport,footprints:manifest.buildingRepresentation==='footprint-v3',
  onChange:()=>{if(stream.hasPlan)assertState();},
  onError:(error,request)=>errors.push({message:String(error),key:request?.key})});
function view(bounds,zoom){
  const [w,n,e,s]=bounds,dx=e-w,dy=s-n;
  return {bounds,zoom,width:1200,height:800,buildings:true,ground:true,subway:false,slope:false,
    matrix:[2/dx,0,0,0,0,-2/dy,0,0,0,0,1,0,-1-2*w/dx,1+2*n/dy,0,1]};
}
function assertState(){
  assert.deepEqual(errors,[],'streaming emits no errors');
  const u=JSON.parse(runtime.usage_json());
  assert.ok(u.cpuBytes+u.reservedCpuBytes<=128*1048576,'CPU reservations remain bounded');
  assert.ok(u.gpuBytes+u.reservedGpuBytes<=96*1048576,'GPU reservations remain bounded');
  assert.ok(u.transientBytes<=32*1048576,'decode/transfer peak remains bounded');
  assert.ok(u.network<=8&&u.decode<=1,'network and decode concurrency remain bounded');
  assert.ok(stream.stats.admission?.submittedWork<=2_000_000,'actual vertex/index work remains bounded');
  // Tile arithmetic here independently verifies the Rust selector output.
  const nodes=stream.stats.plan.renderNodes.map(key=>{
    const [z,x,y]=key.split('/').map(Number),scale=2**(-z);
    return {key,z,w:x*scale,n:y*scale,e:(x+1)*scale,s:(y+1)*scale};
  });
  for(let i=0;i<nodes.length;i++)for(let j=i+1;j<nodes.length;j++){
    const a=nodes[i],b=nodes[j],overlapX=Math.min(a.e,b.e)-Math.max(a.w,b.w),overlapY=Math.min(a.s,b.s)-Math.max(a.n,b.n);
    const neighbors=((a.e===b.w||b.e===a.w)&&overlapY>0)||((a.s===b.n||b.s===a.n)&&overlapX>0);
    if(neighbors)assert.ok(Math.abs(a.z-b.z)<=1,`2:1 terrain neighbors: ${a.key}, ${b.key}`);
    assert.ok(overlapX<=0||overlapY<=0,`terrain coverage does not overlap: ${a.key}, ${b.key}`);
  }
}
async function settle(next,label,predicate){
  const started=performance.now(),deadline=Date.now()+60000;stream.update(next);
  let idle=0;
  while(!predicate(stream.stats)||stream.stats.pending){
    assertState();
    if(Date.now()>deadline)throw new Error(`${label}: timeout ${JSON.stringify(stream.stats)}`);
    if(!stream.stats.pending&&++idle>20)throw new Error(`${label}: stopped before reaching detail ${JSON.stringify(stream.stats)}`);
    if(stream.stats.pending)idle=0;
    await new Promise(resolve=>setImmediate(resolve));
  }
  assertState();
  console.log(JSON.stringify({label,elapsedMs:Math.round(performance.now()-started),downloads:downloads.length,
    terrain:stream.stats.plan.renderNodes,detailCount:stream.stats.detailCount,overviewCount:stream.stats.overviewCount,
    usage:JSON.parse(runtime.usage_json()),footprintCpuOwnedBytes:stream.stats.footprintCpuOwnedBytes,submittedWork:stream.stats.admission?.submittedWork,gpuRecordedBytes:[...layers.values()].reduce((a,b)=>a+b,0)}));
}
try{
  stream.install(renderer);
  await settle(view(manifest.bounds,6),'nation',s=>s.plan.renderNodes.length===manifest.roots.length);
  const [x,y]=native.mercator_from_lng_lat(126.978,37.5665),side=1/8192;
  const diagnostic=fixturePitch?JSON.parse(readFileSync(new URL('./fixtures/korea-pitch-seoul-maplibre-6.13.0.json',import.meta.url),'utf8')):
    (positional[1]?JSON.parse(readFileSync(positional[1],'utf8')):null);
  if(fixturePitch){
    assert.equal(diagnostic.sourceVersion,'6.13.0');
    assert.deepEqual(diagnostic.centerLngLat,[126.978,37.5665]);
    assert.deepEqual(diagnostic.viewTrace.map(v=>v.pitch),[60,80]);
  }
  const trace=diagnostic?.viewTrace??[];
  const finalIndex=trace.findIndex(v=>v.zoom>=15.5);
  const city=finalIndex>=0?trace[finalIndex]:(diagnostic?.view??diagnostic??view([x-side*.28,y-side*.22,x+side*.28,y+side*.22],15.5));
  if(trace.length) {
    for(const intermediate of trace.slice(0,Math.max(0,finalIndex))) {
      stream.update(intermediate);await new Promise(resolve=>setTimeout(resolve,100));
      if(errors.length)throw new Error(JSON.stringify(errors));
    }
  } else if(process.env.KOREA_SMOKE_EASE==='1') {
    const [startX,startY]=native.mercator_from_lng_lat(127.6,35.95);
    for(let step=1;step<12;step++) {
      const fraction=step/12,zoom=7.2+(15.5-7.2)*fraction,scale=2**(15.5-zoom);
      const cx=startX+(x-startX)*fraction,cy=startY+(y-startY)*fraction;
      const dx=(city.bounds[2]-city.bounds[0])*scale*.5,dy=(city.bounds[3]-city.bounds[1])*scale*.5;
      stream.update(view([Math.max(0,cx-dx),Math.max(0,cy-dy),Math.min(1,cx+dx),Math.min(1,cy+dy)],zoom));
      await new Promise(resolve=>setTimeout(resolve,100));
      console.log(JSON.stringify({label:'ease',zoom,terrain:stream.stats.plan.renderNodes,pending:stream.stats.pending,
        usage:JSON.parse(runtime.usage_json()),blocked:stream.stats.plan.blocked}));
    }
  }
  const polygon=manifest.buildingRepresentation==='footprint-v3';
  await settle(city,'seoul',s=>s.detailCount+s.overviewCount>0&&s.plan.renderNodes.some(key=>key.startsWith('13/')));
  const before=downloads.length,details=stream.stats.detailCount;
  const installedDetailKeys=stream.stats.plan.renderResources.filter(key=>key.startsWith(polygon?'overview:':'detail:'));
  assert.ok(installedDetailKeys.length>0,'60 degree view submits detailed mesh resources');
  const pinned=polygon?stream.stats.admission.chunks.flatMap(c=>c.globalIds)[0]:null;
  if(pinned){runtime.toggle_selection(pinned);stream.syncSelection();}
  const orbits=finalIndex>=0?trace.slice(finalIndex+1):[-.01,.015,-.02,.01].map(shift=>{
    const next={...city,bounds:city.bounds.map((v,i)=>v+(i%2===0?side*shift:0)),matrix:[...city.matrix]};
    next.matrix[8]=shift*2;return next;
  });
  for(const orbit of orbits){
    assert.equal(orbit.zoom,city.zoom);
    assert.ok(orbit.matrix.some((value,index)=>value!==city.matrix[index]),'orbit changes the actual camera matrix');
    stream.update(orbit);
    if(pitchMode){
      assert.ok(stream.stats.detailCount>0,'a widened horizon keeps nearby detailed meshes visible immediately');
      if(!polygon)for(const key of installedDetailKeys)assert.ok(stream.stats.plan.renderResources.includes(key),`80 degree view immediately retains ${key}`);
      if(pinned)assert.ok(stream.stats.admission.chunks.some(c=>c.globalIds.includes(pinned)),'selected canonical original footprint remains admitted');
      assertState();
      console.log(JSON.stringify({label:'pitch-immediate',detailCount:stream.stats.detailCount,retainedDetailKeys:installedDetailKeys.length}));
      await settle(orbit,'pitch-horizon',s=>s.detailCount>0);
    }else{
      if(polygon)assert.ok(stream.stats.admission.chunks.some(c=>c.globalIds.includes(pinned)),'small orbit retains selected canonical footprint');
      else assert.ok(stream.stats.detailCount>=details,'small orbit retains the installed detailed shape');
    }
  }
  if(!pitchMode&&!polygon)assert.equal(downloads.length,before,'a fixed-zoom orbit does not fetch again');
  if(polygon)assert.ok(footprintChecked>0,'decoded footprint chunks were checked against their reservations');
  assertState();
  console.log(JSON.stringify({label:'orbit',downloads:downloads.length,detailCount:stream.stats.detailCount,footprintChecked,errors}));
}finally{stream.dispose();atlas.free();runtime.free();}

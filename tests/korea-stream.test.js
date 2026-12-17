import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {gzipSync} from 'node:zlib';
import {createHash,webcrypto} from 'node:crypto';
import init,* as native from '../dist/pkg/korea_map.js';
import {createNationalStream,RETRY_DELAYS} from '../dist/beta_3/stream.js';
import {DatasetRequestError,decodePayload,validateDescriptor} from '../dist/beta_3/resources.js';

globalThis.crypto??=webcrypto;
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
const flush=()=>new Promise(resolve=>setImmediate(resolve));
function deferred(){let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b;});return {promise,resolve,reject};}

// The GPU is intentionally a recorder; catalog selection, import, ownership,
// picking metadata, ground interpolation and compaction use the shipped WASM.
function fixture({detail=false,subwayCount=0}={}) {
  const key='7/110/50',side=1/128,origin=[110/128,0,50/128],bounds=[origin[0],origin[2],origin[0]+side,origin[2]+side];
  const terrainKey=`terrain:${key}`,overviewKey=`overview:${key}:0`,detailKey=`detail:${key}:0`,files=new Map();
  function payload(url,raw) {
    raw=Uint8Array.from(raw);const compressed=Uint8Array.from(gzipSync(raw));
    const descriptor={url,byteLength:raw.byteLength,compressedByteLength:compressed.byteLength,
      sha256:hash(compressed),uncompressedSha256:hash(raw)};
    files.set(url,{raw,compressed,descriptor});return descriptor;
  }
  const wireVertices=points=>{
    const bytes=new Uint8Array(points.length*28),d=new DataView(bytes.buffer);
    for(const [i,point] of points.entries()){
      [...point.slice(0,3),.35,.45,.55].forEach((v,j)=>d.setFloat32(i*28+j*4,v,true));
      d.setUint32(i*28+24,point[3]??0,true);
    }
    return bytes;
  };
  const terrainVertices=payload('terrain/vertices.gz',wireVertices(Array.from({length:129*129},(_,i)=>[(i%129)*side/128,1e-6,Math.floor(i/129)*side/128])));
  const terrainIndices=payload('terrain/indices.gz',new Uint8Array(new Uint32Array([0,129,1,1,129,130]).buffer));
  const ground=payload('terrain/ground.gz',new Uint8Array(new Float32Array(129*129).fill(1e-6).buffer));
  const validity=payload('terrain/validity.gz',new Uint8Array(129*129).fill(1));
  const peak=items=>items.reduce((sum,d)=>sum+d.byteLength*4+d.compressedByteLength*2,0);
  const terrain={key:terrainKey,origin,bounds,vertices:terrainVertices,indices:terrainIndices,ground,validity,
    // Legacy descriptors account for the mesh and its native ground atlas.
    gridSize:129,cpuBytes:terrainVertices.byteLength+terrainIndices.byteLength+ground.byteLength+validity.byteLength,
    gpuBytes:129*129*28+24,transientBytes:peak([terrainVertices,terrainIndices,ground,validity]),work:6};
  const building={id:1,globalId:'way/12345',name:'Fixture building',minHeight:0,renderHeight:25,source:'osm_height',
    sourceSlot:1,sourceKey:detailKey,detailPieceKeys:detail?[detailKey]:[],terrainKeys:[terrainKey]};
  const instanceBytes=new Uint8Array(56),instance=new DataView(instanceBytes.buffer);
  const instanceBounds=[side*.45,side*.45,side*.55,side*.55];
  [...instanceBounds,...Array(4).fill(1e-6),...Array(4).fill(2e-6)].forEach((v,i)=>instance.setFloat32(i*4,v,true));
  instanceBytes.set([180,200,220,255],48);instance.setUint32(52,1,true);
  const instances=payload('overview/instances.gz',instanceBytes);
  const metadata=payload('overview/metadata.gz',Buffer.from(JSON.stringify({key:overviewKey,origin,buildings:[building]})));
  const overview={key:overviewKey,origin,bounds,instances,metadata,instanceCount:1,cpuBytes:50000,gpuBytes:56,
    transientBytes:peak([instances,metadata]),work:36};
  const details=[];
  if(detail) {
    const mesh=payload('detail/mesh.gz',wireVertices([[side*.45,2e-6,side*.45,1],[side*.45,2e-6,side*.55,1],[side*.55,2e-6,side*.45,1]]));
    const detailMetadata=payload('detail/metadata.gz',Buffer.from(JSON.stringify({key:detailKey,origin,buildings:[building]})));
    details.push({key:detailKey,origin,bounds,mesh,metadata:detailMetadata,terrainKeys:[terrainKey],cpuBytes:50000,gpuBytes:84,
      transientBytes:peak([mesh,detailMetadata]),work:3});
  }
  const page={formatVersion:2,datasetId:'stream-test-v2',key,z:7,x:110,y:50,origin,bounds,children:[],terrain,overview:[overview],details};
  const pageRaw=Uint8Array.from(Buffer.from(JSON.stringify(page))),url=`nodes/${key}.json`;
  files.set(url,{raw:pageRaw});
  const manifest={formatVersion:2,datasetId:'stream-test-v2',bounds,roots:[{key,origin,bounds,url,pageBytes:pageRaw.byteLength,
    pageSha256:hash(pageRaw)}]};
  manifest.subway=Array.from({length:subwayCount},(_,i)=>{
    const mesh=payload(`subway/${i}.gz`,wireVertices([[0,1e-6,0],[0,1e-6,side],[side,1e-6,0]]));
    return {key:`subway:fixture:${i}`,origin,bounds,mesh,cpuBytes:50000,gpuBytes:84,transientBytes:peak([mesh]),work:3};
  });
  const matrix=[2/side,0,0,0,0,-2/side,0,0,0,0,1,0,-1-2*origin[0]/side,1+2*origin[2]/side,0,1];
  const view={bounds,zoom:detail?15:7,matrix,width:800,height:800,buildings:true,ground:true,subway:false,slope:false};
  const far={...view,bounds:[.01,.01,.02,.02]};
  return {files,manifest,page,view,far,key,url,terrainKey,overviewKey,detailKey};
}

function fakeRenderer({removeThrows=false}={}) {
  const events=[],layers=new Map();
  const has=id=>assert.ok(layers.has(id),`GPU layer ${id} must be uploaded before it is configured`);
  return {
    events,layers,
    upload_cpu_layer(id,owner){events.push(['upload',id,owner.vertex_count(),owner.index_count()]);layers.set(id,{type:'mesh',owner});},
    update_cpu_instances_v2(id,owner){events.push(['instances',id,owner.count()]);if(owner.count())layers.set(id,{type:'overview'});else layers.delete(id);},
    remove_layer(id){events.push(['remove',id]);if(removeThrows)throw new Error('lost GPU remove');layers.delete(id);},
    set_layer_origin(id){has(id);events.push(['origin',id]);},
    set_layer_group(id,group){has(id);events.push(['group',id,group]);},
    set_layer_visible(id,visible){has(id);events.push(['visible',id,visible]);layers.get(id).visible=visible;},
    set_layer_opacity(id,opacity){has(id);events.push(['opacity',id,opacity]);},
    set_layer_occluder(id,occluder){has(id);events.push(['occluder',id,occluder]);},
    set_layer_surface_style(id,count,slope){has(id);events.push(['surface',id,count,slope]);},
    set_layer_selected_features(id,ids){has(id);events.push(['selection',id,Array.from(ids)]);},
    pick_layer_cpu(){return new Float64Array();}
  };
}

function harness(t,options={}) {
  const data=fixture(options),owners=[],compacts=[],runtimeCalls=[],atlasCalls=[],downloads=[],errors=[];
  let nativeDisposed=false;
  const runtimeOwner=new native.KoreaRuntime(),atlasOwner=new native.GroundAtlas();
  runtimeOwner.register_manifest_json(JSON.stringify(data.manifest));
  const runtime=new Proxy(runtimeOwner,{get(target,key){const value=target[key];return typeof value==='function'?
    (...args)=>{runtimeCalls.push([key,...args]);assert.equal(nativeDisposed,false,'freed runtime must not receive late async calls');options.runtimeCall?.(key,args);return value.apply(target,args);}:value;}});
  function track(owner,kind,list=owners) {
    const entry={owner,kind,freed:0};list.push(entry);const nativeFree=owner.free.bind(owner);
    owner.free=()=>{entry.freed++;assert.equal(entry.freed,1,'CPU ownership must be released exactly once');nativeFree();};return owner;
  }
  const module={...native,CpuMesh:{
    from_indexed_packed(...args){return track(native.CpuMesh.from_indexed_packed(...args),'indexed terrain');},
    from_indexed_surface(...args){return track(native.CpuMesh.from_indexed_surface(...args),'indexed terrain surface');},
    from_packed(...args){return track(native.CpuMesh.from_packed(...args),'detail');}
  },CpuInstancesV2:class extends native.CpuInstancesV2 {
    constructor(...args){super(...args);track(this,'overview');}
  }};
  const atlas={
    insert(...args){atlasCalls.push(['insert',args[0]]);return atlasOwner.insert(...args);},
    remove(...args){atlasCalls.push(['remove',args[0]]);return atlasOwner.remove(...args);},
    set_active(...args){return atlasOwner.set_active(...args);},
    set_terrain_enabled(enabled){atlasOwner.set_terrain_enabled(enabled);},
    generation(){return atlasOwner.generation();},
    anchor_selected(...args){atlasCalls.push(['anchor',Array.from(args[1])]);return track(atlasOwner.anchor_selected(...args),'compact',compacts);}
  };
  const transport={
    async fetchPageBytes(base,path,signal,maxBytes){
      downloads.push({kind:'page',path,signal});signal.throwIfAborted();
      const file=data.files.get(path);assert.ok(file,`Fixture page exists: ${path}`);assert.ok(file.raw.byteLength<=maxBytes);
      if(options.pageDownload)return options.pageDownload({base,path,signal,bytes:file.raw,downloads});
      return file.raw.slice();
    },
    async fetchCompressed(base,d,signal){
      downloads.push({kind:'payload',path:d.url,signal});signal.throwIfAborted();validateDescriptor(d);
      const file=data.files.get(d.url);assert.ok(file,`Fixture payload exists: ${d.url}`);
      assert.equal(hash(file.compressed),d.sha256);
      if(options.payloadDownload)return options.payloadDownload({base,descriptor:d,signal,bytes:file.compressed,downloads});
      return file.compressed.slice();
    },
    decodePayload:options.decodePayload??decodePayload
  };
  const renderer=options.renderer??fakeRenderer();
  const stream=createNationalStream({module,runtime,atlas,base:'http://localhost/data/korea/stream-test-v2/',transport,footprints:options.footprints??false,
    onChange:()=>options.onChange?.(stream.stats),onError:(error,request,retry)=>errors.push({error,request,retry}),
    ...(options.retryDelays?{retryDelays:options.retryDelays}:{})});
  stream.install(renderer);
  const dispose=()=>{stream.dispose();if(!nativeDisposed){nativeDisposed=true;atlasOwner.free();runtimeOwner.free();}};
  t.after(dispose);
  async function until(predicate,label) {
    const deadline=Date.now()+5000;
    while(!predicate()){
      if(errors.length)assert.fail(`${label}: ${String(errors[0].error)}`);
      if(Date.now()>deadline)assert.fail(`${label}: streaming did not settle (${JSON.stringify(stream.stats)})`);
      await flush();
    }
  }
  async function load() {
    stream.update(data.view);
    await until(()=>stream.stats.pending===0&&stream.stats.plan?.renderResources.includes(data.terrainKey)
      &&(options.detail?stream.stats.detailCount===1:stream.stats.overviewCount===1),'initial real-WASM load');
  }
  return {data,stream,renderer,runtime:runtimeOwner,atlas:atlasOwner,atlasCalls,runtimeCalls,owners,compacts,downloads,errors,until,load,dispose};
}

for(const outcome of ['resolve','reject'])test(`late ${outcome} from a disposed decode never calls freed native resources`,async t=>{
  const gate=deferred();let decoding=false,decodeCalls=0;
  const h=harness(t,{decodePayload:()=>{decoding=true;decodeCalls++;return gate.promise;}});
  h.stream.update(h.data.view);await h.until(()=>decoding,'deferred decode');
  h.dispose();const calls=h.runtimeCalls.length,atlasCalls=h.atlasCalls.length;
  if(outcome==='resolve')gate.resolve(new Uint8Array());else gate.reject(new DOMException('Cancelled','AbortError'));
  await flush();await flush();
  assert.equal(h.runtimeCalls.length,calls,'late failure/fulfilment cannot unregister candidates on a freed runtime');
  assert.equal(h.atlasCalls.length,atlasCalls);assert.equal(decodeCalls,1,'stale decode must not begin another payload');
  assert.equal(h.errors.length,0);assert.equal(h.stream.stats.resourceCount,0);
});

test('evicted in-progress decode cannot alter the replacement request for the same key',async t=>{
  const gate=deferred();let first=true,started=false;
  const h=harness(t,{decodePayload:async(...args)=>{
    if(first){first=false;started=true;await gate.promise;}
    return decodePayload(...args);
  }});
  h.stream.update(h.data.view);await h.until(()=>started,'first decode');
  h.stream.update(h.data.far);h.stream.update(h.data.view);
  const before=h.runtimeCalls.length;
  gate.reject(new DOMException('Old request cancelled','AbortError'));
  await h.load();
  assert.ok(!h.runtimeCalls.slice(before).some(call=>call[0]==='unregister_candidates'||call[0]==='mark_resource_failed'),'old catch must not mutate state belonging to the current request');
  assert.equal(h.stream.stats.overviewCount,1);assert.equal(h.errors.length,0);
});

test('ground registration failure releases the atlas insertion and CPU owner before retry',async t=>{
  let rejectGround=true;
  const h=harness(t,{footprints:true,runtimeCall:key=>{if(key==='register_ground'&&rejectGround)throw new Error('Injected ground registration failure');}});
  h.stream.update(h.data.view);
  await h.until(()=>h.errors.length>0,'ground registration failure');
  assert.match(String(h.errors[0].error),/ground registration failure/);
  assert.ok(h.atlasCalls.some(call=>call[0]==='insert'&&call[1]===h.data.terrainKey));
  assert.ok(h.atlasCalls.some(call=>call[0]==='remove'&&call[1]===h.data.terrainKey));
  assert.ok(h.atlas.cpu_bytes()<1000,'a failed pre-publication grid must not remain resident');
  assert.equal(h.owners.find(owner=>owner.kind==='indexed terrain surface')?.freed,1);
  rejectGround=false;h.errors.length=0;h.stream.retry();await h.load();
  assert.equal(h.errors.length,0);assert.equal(h.stream.stats.overviewCount,1);
});

test('change observers receive the final plan and building counts after the last decode',async t=>{
  const snapshots=[];
  const h=harness(t,{onChange:stats=>snapshots.push(stats)});await h.load();
  const last=snapshots.at(-1);
  assert.equal(last.pending,0);assert.equal(last.overviewCount,1);
  assert.ok(last.plan.renderResources.includes(h.data.terrainKey));
  assert.ok(last.plan.renderResources.includes(h.data.overviewKey));
  assert.equal(last.plan,h.stream.stats.plan,'no hidden update should make the observer immediately stale');
});

test('simultaneous download completions share one plan before decoding starts',async t=>{
  const gate=deferred();
  const h=harness(t,{subwayCount:4,async payloadDownload({bytes}){await gate.promise;return bytes.slice();}});
  h.stream.update({...h.data.view,ground:false,buildings:false,subway:true});
  assert.equal(h.downloads.length,4);
  gate.resolve();
  await h.until(()=>h.stream.stats.pending===0&&h.stream.stats.resourceCount===4,'all bundles decoded');
  const calls=h.runtimeCalls.map(([name])=>name);
  const completed=calls.indexOf('mark_downloaded'),decoding=calls.indexOf('begin_decode');
  assert.deepEqual(calls.slice(completed,decoding).filter(name=>name==='mark_downloaded'||name==='plan_view_json'),
    [...Array(4).fill('mark_downloaded'),'plan_view_json']);
  assert.equal(h.stream.stats.plan.renderResources.length,4);
});

test('dispose before a queued I/O update never replans on the freed runtime',async t=>{
  const gate=deferred();
  const h=harness(t,{subwayCount:1,async payloadDownload({bytes}){await gate.promise;return bytes.slice();},
    runtimeCall(name){if(name==='mark_downloaded')queueMicrotask(()=>h.dispose());}});
  h.stream.update({...h.data.view,ground:false,buildings:false,subway:true});
  gate.resolve();
  await flush();
  const calls=h.runtimeCalls.map(([name])=>name);
  assert.equal(calls.at(-1),'mark_downloaded');
  assert.equal(h.stream.stats.pending,0);
  assert.equal(h.errors.length,0);
});

test('streaming reserves the catalog and browser grid before downloading an existing-format node',async t=>{
  const pageGate=deferred(),gridGate=deferred();
  t.after(()=>{pageGate.resolve();gridGate.resolve();});
  const h=harness(t,{
    pageDownload:async({bytes})=>{await pageGate.promise;return bytes;},
    payloadDownload:async({bytes})=>{await gridGate.promise;return bytes;},
  });
  h.stream.update({...h.data.view,buildings:false});
  await h.until(()=>h.downloads.some(({kind})=>kind==='page'),'catalog request');
  assert.ok(h.stream.stats.plan.usage.reservedCpuBytes>0,'a requested page reserves retained catalog bytes');
  pageGate.resolve();
  await h.until(()=>h.downloads.some(({kind})=>kind==='payload'),'terrain request');
  const {cpuBytes,ground,validity}=h.data.page.terrain;
  assert.ok(h.stream.stats.plan.usage.reservedCpuBytes>=cpuBytes+ground.byteLength+validity.byteLength,
    'the terrain reservation accounts for both the original and browser grid copies');
  gridGate.resolve();
  await h.until(()=>h.stream.stats.pending===0&&h.stream.terrainTiles.length===1,'terrain ready');
  assert.equal(h.errors.length,0);
});

test('national stream submits indexed terrain and removes terrain depth when disabled',async t=>{
  const h=harness(t);await h.load();
  const terrain=h.renderer.events.find(e=>e[0]==='upload'&&e[3]===6);
  assert.ok(terrain);assert.equal(terrain[2],129*129,'the full sampled grid is indexed by six submitted indices in this fixture');
  const styles=h.renderer.events.filter(e=>e[0]==='surface');assert.ok(styles.length);
  assert.ok(styles.every(e=>e[2]===6),'surface shader limits must use index_count, not vertex_count');
  const terrainTiles=h.stream.terrainTiles;
  assert.deepEqual(terrainTiles.map(tile=>tile.key),[h.data.terrainKey]);
  h.stream.update({...h.data.view,groundOpacity:.5});
  assert.equal(h.stream.terrainTiles,terrainTiles,'opacity changes keep the same drape tiles');
  const overviewUploads=h.renderer.events.filter(e=>e[0]==='instances').length;
  assert.equal(h.renderer.events.filter(e=>e[0]==='occluder'&&e[1]===terrain[1]).at(-1)[2],true);
  h.stream.update({...h.data.view,ground:false,slope:true});
  assert.deepEqual(h.stream.terrainTiles,[]);
  assert.equal(h.renderer.events.filter(e=>e[0]==='occluder'&&e[1]===terrain[1]).at(-1)[2],false);
  assert.equal(h.renderer.layers.get(terrain[1]).visible,false);
  assert.ok(h.renderer.events.some(e=>e[0]==='surface'&&e[1]===terrain[1]&&e[2]===6&&e[3]===true));
  assert.equal(h.renderer.events.filter(e=>e[0]==='instances').length,overviewUploads+1,'toggling terrain reanchors the admitted instances');
  assert.ok(h.compacts.length);assert.ok(h.compacts.every(c=>c.freed===1),'every temporary compact owner is freed after upload');
  assert.equal(h.errors.length,0);
});

test('unchanged projection and submitted coverage reuse admission across request notifications and opacity edits',async t=>{
  const h=harness(t);await h.load();
  const admissionCount=()=>h.runtimeCalls.filter(call=>call[0]==='admit_overview_json').length;
  const before=admissionCount(),anchors=h.atlasCalls.filter(call=>call[0]==='anchor').length;
  for(let i=0;i<20;i++)h.stream.update({...h.data.view,buildingOpacity:.2+i*.01,groundOpacity:.1});
  assert.equal(admissionCount(),before,'unchanged frame avoids repeating the native projection and ranking pass');
  assert.equal(h.atlasCalls.filter(call=>call[0]==='anchor').length,anchors,'opacity changes reuse anchored GPU instances');
  h.stream.update({...h.data.view,width:810});
  assert.equal(admissionCount(),before+1,'viewport changes invalidate screen-space admission');
  h.stream.update({...h.data.view,buildings:false});
  assert.equal(h.stream.stats.overviewCount,0);
  h.stream.update(h.data.view);
  assert.equal(h.stream.stats.overviewCount,1,'re-enabling buildings recalculates actual submitted geometry');
  assert.equal(h.errors.length,0);
});

test('an unchanged frame does not reapply cached layer settings or terrain activation',async t=>{
  const h=harness(t);await h.load();
  const gpuChanges=h.renderer.events.length,atlasChanges=h.atlasCalls.length;
  for(let index=0;index<5;index++)h.stream.update({...h.data.view});
  assert.equal(h.renderer.events.length,gpuChanges);
  assert.equal(h.atlasCalls.length,atlasChanges);
  h.stream.update({...h.data.view,groundOpacity:.4});
  assert.deepEqual(h.renderer.events.slice(gpuChanges),[['opacity',100,.4]]);
  assert.equal(h.stream.stats.overviewCount,1);
});

test('GPU recovery reuploads actual cached owners before selection or picking and never downloads again',async t=>{
  const h=harness(t,{detail:true});await h.load();
  assert.equal(h.renderer.events.filter(e=>e[0]==='selection').length,0);
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  h.stream.syncSelection();
  assert.equal(h.renderer.events.filter(e=>e[0]==='selection').length,1);
  const downloadCount=h.downloads.length,ownerCount=h.owners.length,replacement=fakeRenderer();
  h.stream.forget(h.renderer);h.stream.syncSelection();
  assert.deepEqual(h.stream.pick(400,400,800,800),[],'a forgotten renderer cannot receive picking commands');
  h.stream.install(replacement);
  await h.until(()=>h.stream.stats.detailCount===1&&h.stream.stats.pending===0,'cached recovery');
  assert.equal(h.downloads.length,downloadCount);assert.equal(h.owners.length,ownerCount);
  assert.ok(h.owners.every(o=>o.freed===0),'replacement device retains immutable CPU owners');
  const selected=replacement.events.filter(e=>e[0]==='selection'&&e[2].includes(1));assert.equal(selected.length,1);
  for(const selection of selected) {
    const position=replacement.events.indexOf(selection);
    assert.ok(replacement.events.slice(0,position).some(e=>e[0]==='upload'&&e[1]===selection[1]),'selection is sent only after cached GPU upload');
  }
  assert.deepEqual(JSON.parse(h.runtime.selection_json()),['way/12345']);assert.equal(h.errors.length,0);
});

test('a failed frame still starts transfers already reserved by the runtime',async t=>{
  const h=harness(t,{subwayCount:1});await h.load();
  const setOpacity=h.renderer.set_layer_opacity;
  h.renderer.set_layer_opacity=()=>{throw new Error('Injected frame failure');};
  const nextView={...h.data.view,subway:true,groundOpacity:.4};
  h.stream.update(nextView);
  assert.match(String(h.errors.at(-1)?.error),/Injected frame failure/);
  assert.ok(h.downloads.some(request=>request.path==='subway/0.gz'),'native Requested entries must have a matching browser request');

  h.renderer.set_layer_opacity=setOpacity;h.errors.length=0;
  h.stream.update(nextView);
  await h.until(()=>h.stream.stats.pending===0&&h.stream.stats.plan.renderResources.includes('subway:fixture:0'),'subway after failed frame');
  assert.equal(JSON.parse(h.runtime.usage_json()).network,0);
  assert.equal(h.errors.length,0);
});

test('a failed cached upload removes its partial layer and keeps the owner for retry',async t=>{
  const h=harness(t);await h.load();
  const replacement=fakeRenderer(),setOrigin=replacement.set_layer_origin;
  const downloadCount=h.downloads.length,ownerCount=h.owners.length;
  replacement.set_layer_origin=()=>{throw new Error('Injected configuration failure');};
  h.stream.forget(h.renderer);
  h.stream.install(replacement);
  assert.match(String(h.errors.at(-1)?.error),/Injected configuration failure/);
  assert.equal(replacement.layers.size,0,'partially configured GPU layers must be removed');

  replacement.set_layer_origin=setOrigin;h.errors.length=0;
  await h.load();
  assert.equal(h.downloads.length,downloadCount);
  assert.equal(h.owners.length,ownerCount);
  assert.ok(h.owners.every(owner=>owner.freed===0));
  assert.equal(h.errors.length,0);
});

test('GPU recovery applies the latest view received while the renderer was detached',async t=>{
  const h=harness(t);await h.load();
  const replacement=fakeRenderer();
  h.stream.forget(h.renderer);
  h.stream.update(h.data.far);
  h.stream.install(replacement);
  assert.deepEqual(h.stream.stats.plan.renderResources,[]);
  assert.equal(replacement.layers.size,0,'the replacement avoids uploads for the previous view');
  assert.equal(h.errors.length,0);
});

test('lost GPU removal cannot retain real CPU owners, ground grids or overview candidate strings',async t=>{
  const h=harness(t,{renderer:fakeRenderer({removeThrows:true})});await h.load();
  assert.ok(h.atlas.cpu_bytes()>80000);assert.ok(JSON.parse(h.runtime.usage_json()).candidateBytes>0);
  h.stream.dispose();h.stream.dispose();
  assert.equal(h.stream.stats.resourceCount,0);assert.equal(h.stream.stats.pending,0);
  assert.ok(h.owners.length>=2);assert.ok(h.owners.every(o=>o.freed===1));assert.ok(h.compacts.every(o=>o.freed===1));
  assert.ok(h.atlasCalls.some(e=>e[0]==='remove'&&e[1]===h.data.terrainKey));assert.ok(h.atlas.cpu_bytes()<1000);
  assert.equal(JSON.parse(h.runtime.usage_json()).candidateBytes,0);assert.equal(h.errors.length,0);
});

test('moving outside an active page aborts and evicts it; returning starts a new request without permanent cancellation',async t=>{
  const gate=deferred();let pages=0;
  const h=harness(t,{pageDownload:({bytes})=>++pages===1?gate.promise:bytes.slice()});
  h.stream.update(h.data.view);await h.until(()=>pages===1,'first deferred page');
  const first=h.downloads.find(d=>d.kind==='page');h.stream.update(h.data.far);
  assert.equal(first.signal.aborted,true);assert.equal(h.stream.stats.pending,0);
  assert.ok(h.runtimeCalls.some(c=>c[0]==='evict_resource'&&c[1]===`page:${h.data.key}`));
  assert.ok(!h.runtimeCalls.some(c=>c[0]==='cancel_resource'),'ordinary movement must not require an explicit failed-resource retry');
  await h.load();assert.equal(pages,2);gate.resolve(h.data.files.get(h.data.url).raw.slice());await flush();await flush();
  assert.equal(pages,2);assert.equal(h.stream.stats.overviewCount,1);assert.equal(h.errors.length,0);
  assert.ok(!h.runtimeCalls.some(c=>c[0]==='mark_resource_failed'),'a late response from an evicted request is discarded');
});

test('leaving a reserved multi-bundle group releases siblings that have no browser request or CPU owner',async t=>{
  const gate=deferred(),h=harness(t,{subwayCount:10,payloadDownload:()=>gate.promise});
  h.stream.update({...h.data.view,subway:true});
  const initial=h.stream.stats.plan;
  const queued=h.data.manifest.subway.map(bundle=>bundle.key).filter(key=>!initial.requests.some(request=>request.key===key));
  assert.ok(queued.length>=2,'network limit leaves reserved siblings without any browser request');
  assert.ok(JSON.parse(h.runtime.usage_json()).reservedCpuBytes>0);
  h.stream.update({...h.data.far,subway:false});
  const usage=JSON.parse(h.runtime.usage_json());
  assert.equal(usage.reservedCpuBytes,0,'every reservation is released after leaving the group');
  assert.equal(usage.reservedGpuBytes,0);assert.equal(usage.transientBytes,0);assert.equal(usage.network,0);
  assert.equal(h.stream.stats.pending,0);
  for(const key of queued)assert.equal(h.runtimeCalls.filter(call=>call[0]==='evict_resource'&&call[1]===key).length,1);
  gate.reject(new DOMException('Test request cancelled','AbortError'));await flush();
  assert.equal(h.errors.length,0);
});

test('inactive overview chunks never reanchor empty sets, and returning reuses their CPU owner',async t=>{
  const h=harness(t);await h.load();
  const downloads=h.downloads.length,owners=h.owners.length,anchors=h.atlasCalls.filter(c=>c[0]==='anchor').length;
  h.stream.update(h.data.far);h.stream.update(h.data.far);
  assert.equal(h.atlasCalls.filter(c=>c[0]==='anchor').length,anchors,'off-screen chunks do not copy metadata and invoke an empty Rust anchor');
  assert.ok(h.atlasCalls.filter(c=>c[0]==='anchor').every(c=>c[1].length>0));
  assert.equal(h.stream.stats.overviewCount,0);
  h.stream.update(h.data.view);assert.equal(h.stream.stats.overviewCount,1);
  assert.equal(h.downloads.length,downloads);assert.equal(h.owners.length,owners);
  assert.equal(h.errors.length,0);
});

test('a fixed-zoom camera orbit retains detailed meshes instead of returning to overview boxes',async t=>{
  const h=harness(t,{detail:true});await h.load();
  const downloadCount=h.downloads.length,ownerCount=h.owners.length,side=1/128;
  for(const shift of [-.02,.01,.04,-.01]) {
    const view={...h.data.view,bounds:h.data.bounds??h.data.view.bounds,matrix:[...h.data.view.matrix]};
    view.bounds=h.data.view.bounds.map((v,i)=>v+(i%2===0?side*shift:0));view.matrix[8]=shift*2;
    h.stream.update(view);await flush();
    assert.equal(h.stream.stats.detailCount,1);assert.equal(h.stream.stats.overviewCount,0);
    assert.equal(h.downloads.length,downloadCount);assert.equal(h.owners.length,ownerCount);
    assert.ok(h.owners.every(owner=>owner.freed===0));
    assert.ok(h.stream.stats.plan.baseWork<=h.stream.stats.plan.limits.submittedWork);
  }
  assert.equal(h.errors.length,0);
});

test('legacy meshes with baked elevation switch to flat instances while terrain is off',async t=>{
  const h=harness(t,{detail:true});await h.load();
  const view={...h.data.view,zoom:14.2};
  h.stream.update({...view,ground:false});
  assert.equal(h.stream.stats.detailCount,0);
  assert.equal(h.stream.stats.overviewCount,1);
  h.stream.update(view);
  assert.equal(h.stream.stats.detailCount,1);
  assert.equal(h.stream.stats.overviewCount,0);
  assert.equal(h.errors.length,0);
});

test('default retries start within a quarter second, grow, and repeat at most every 8 s',()=>{
  assert.ok(RETRY_DELAYS[0]<=250);
  assert.ok(RETRY_DELAYS.every((delay,i)=>i===0||delay>RETRY_DELAYS[i-1]));
  assert.ok(RETRY_DELAYS.at(-1)<=8000);
});

// What the transport throws for a dropped connection or an HTTP status.
const networkFailure=()=>new DatasetRequestError('자료 요청 실패',{cause:new TypeError('Failed to fetch'),transient:true});
const httpFailure=status=>new DatasetRequestError(`자료 요청 실패 (${status})`,{status,transient:status===408||status===429||status>=500});
async function waitFor(predicate,label,ms=5000) {
  const deadline=Date.now()+ms;
  while(!predicate()){
    assert.ok(Date.now()<deadline,label);
    await new Promise(resolve=>setTimeout(resolve,2));
  }
}
const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const failedBlocks=stats=>Object.values(stats.plan?.blocked??{}).filter(reason=>reason.startsWith('failed'));

test('3D loads when reading the browser cache storage throws',async t=>{
  const original=Object.getOwnPropertyDescriptor(globalThis,'caches');
  Object.defineProperty(globalThis,'caches',{configurable:true,get(){throw new DOMException('Storage is blocked','SecurityError');}});
  t.after(()=>{if(original)Object.defineProperty(globalThis,'caches',original);else delete globalThis.caches;});
  const h=harness(t);await h.load();
  assert.equal(h.errors.length,0);
  // Returning to the view is served from the memory cache.
  const downloads=h.downloads.length;
  h.stream.update(h.data.far);h.stream.update(h.data.view);await flush();
  assert.equal(h.downloads.length,downloads);
});

test('a failed download is requested again on its own after a short wait',async t=>{
  const attempts=new Map();
  const h=harness(t,{retryDelays:[5,10],payloadDownload({descriptor,bytes}){
    const attempt=(attempts.get(descriptor.url)??0)+1;attempts.set(descriptor.url,attempt);
    if(attempt<=2)throw attempt===1?networkFailure():httpFailure(503);
    return bytes.slice();
  }});
  h.stream.update(h.data.view);
  const deadline=Date.now()+5000;
  while(!(h.stream.stats.pending===0&&h.stream.stats.overviewCount===1&&!h.stream.stats.retrying)){
    assert.ok(Date.now()<deadline,`automatic retry did not finish (${JSON.stringify(h.stream.stats)})`);
    await new Promise(resolve=>setTimeout(resolve,5));
  }
  const byKey=Map.groupBy(h.errors,e=>e.request.key);
  assert.ok(byKey.size>0);
  for(const errors of byKey.values())
    assert.deepEqual(errors.map(e=>[e.retry.attempt,e.retry.retryIn,e.retry.transient]),[[1,5,true],[2,10,true]],'each failure waits longer');
  assert.equal(h.runtimeCalls.filter(c=>c[0]==='retry_resource').length,h.errors.length);
  assert.ok(!h.runtimeCalls.some(c=>c[0]==='retry_failed'),'no manual retry was needed');
  assert.ok(!Object.values(h.stream.stats.plan.blocked).some(reason=>reason.startsWith('failed')));
});

test('a waiting automatic retry never reaches a disposed runtime',async t=>{
  const h=harness(t,{retryDelays:[20],payloadDownload(){throw networkFailure();}});
  h.stream.update(h.data.view);
  await new Promise(resolve=>{const poll=()=>h.errors.length?resolve():setTimeout(poll,2);poll();});
  assert.ok(h.stream.stats.retrying>0);
  h.dispose();
  await new Promise(resolve=>setTimeout(resolve,50));
  assert.ok(!h.runtimeCalls.some(c=>c[0]==='retry_resource'));
});

test('automatic retries stop after the last delay and leave the manual retry',async t=>{
  const attempts=new Map();let healthy=false;
  const h=harness(t,{retryDelays:[2,4,6],payloadDownload({descriptor,bytes}){
    attempts.set(descriptor.url,(attempts.get(descriptor.url)??0)+1);
    if(!healthy)throw httpFailure(503);
    return bytes.slice();
  }});
  h.stream.update(h.data.view);
  await waitFor(()=>h.errors.some(e=>e.retry?.exhausted),'retries run out');
  await sleep(40);
  const failing=[...attempts.values()];
  assert.ok(failing.length>0&&failing.every(count=>count===4),`one request and three retries per file: ${failing}`);
  const last=h.errors.at(-1).retry;
  assert.deepEqual([last.attempt,last.retryIn,last.transient,last.exhausted],[4,undefined,true,true]);
  assert.equal(h.stream.stats.retrying,0,'nothing is waiting, so the map asks for the manual retry');
  assert.ok(failedBlocks(h.stream.stats).length>0);
  healthy=true;h.errors.length=0;h.stream.retry();await h.load();
  assert.equal(h.errors.length,0);
});

for(const [label,options] of [
  ['a missing file (HTTP 404)',{payloadDownload(){throw httpFailure(404);}}],
  ['a forbidden file (HTTP 403)',{pageDownload(){throw httpFailure(403);}}],
  ['bytes whose hash differs from the descriptor',{decodePayload(){throw new Error('자료 해시가 명세와 다릅니다.');}}],
  ['a payload that does not decode',{decodePayload(){throw new TypeError('incorrect header check');}}],
])test(`${label} is reported once and not requested again on its own`,async t=>{
  // Count the injected failure per file: a bundle reads its files together.
  const calls=new Map();
  const wrap=fn=>(...args)=>{const file=args[0]?.descriptor?.url??args[0]?.path??args[1]?.url;calls.set(file,(calls.get(file)??0)+1);return fn(...args);};
  const h=harness(t,{retryDelays:[2,4],...Object.fromEntries(Object.entries(options).map(([k,fn])=>[k,wrap(fn)]))});
  h.stream.update(h.data.view);
  await waitFor(()=>h.errors.length>0,'first failure');
  await sleep(40);
  assert.ok(calls.size>0&&[...calls.values()].every(count=>count===1),`one attempt per file: ${[...calls.values()]}`);
  for(const errors of Map.groupBy(h.errors,e=>e.request.key).values()){
    assert.equal(errors.length,1,'each failed request is reported once');
    const {retry}=errors[0];
    assert.deepEqual([retry.attempt,retry.retryIn,retry.transient,retry.exhausted],[1,undefined,false,false]);
  }
  assert.ok(!h.runtimeCalls.some(c=>c[0]==='retry_resource'));
  assert.equal(h.stream.stats.retrying,0);assert.ok(failedBlocks(h.stream.stats).length>0);
  // The manual retry still asks again.
  const before=[...calls.keys()];
  h.stream.retry();
  await waitFor(()=>before.some(file=>calls.get(file)===2),'manual retry repeats the request');
});

test('a throwing automatic retry reaches onError instead of being lost',async t=>{
  let failing=true;
  const h=harness(t,{retryDelays:[2],runtimeCall:key=>{if(key==='retry_resource'&&failing)throw new Error('Injected retry failure');},
    payloadDownload({bytes}){if(failing)throw networkFailure();return bytes.slice();}});
  h.stream.update(h.data.view);
  await waitFor(()=>h.errors.some(e=>/Injected retry failure/.test(String(e.error))),'timer failure reported');
  const reported=h.errors.find(e=>/Injected retry failure/.test(String(e.error)));
  assert.ok(reported.request?.key,'the report names the request');
  failing=false;h.errors.length=0;h.stream.retry();await h.load();
});

test('a retry that fires after moving away requests nothing off screen; returning loads',async t=>{
  let failing=true;
  const h=harness(t,{retryDelays:[20],pageDownload({bytes}){if(failing)throw networkFailure();return bytes.slice();}});
  h.stream.update(h.data.view);
  await waitFor(()=>h.errors.length>0,'first failure');
  assert.equal(h.stream.stats.retrying,1);
  h.stream.update(h.data.far);
  const downloads=h.downloads.length;failing=false;h.errors.length=0;
  await waitFor(()=>h.runtimeCalls.some(c=>c[0]==='retry_resource'),'timer fired');
  await sleep(10);
  assert.equal(h.downloads.length,downloads,'the healed tile is not requested while it is off screen');
  assert.equal(h.stream.stats.retrying,0);assert.equal(h.errors.length,0);
  await h.load();
});

test('GPU recovery requests an upload that failed with the old device, even after its retries ran out',async t=>{
  let broken=true;
  const lost=fakeRenderer(),upload=lost.upload_cpu_layer;
  lost.upload_cpu_layer=(...args)=>{if(broken)throw new Error('Injected lost device');return upload(...args);};
  const h=harness(t,{retryDelays:[],renderer:lost});
  h.stream.update(h.data.view);
  await waitFor(()=>h.errors.length>0,'upload failure');
  const {retry}=h.errors[0];
  assert.deepEqual([retry.transient,retry.exhausted],[true,true],'an upload failure is not a data error');
  broken=false;h.errors.length=0;
  h.stream.forget(lost);h.stream.install(fakeRenderer());
  assert.equal(h.runtimeCalls.filter(c=>c[0]==='retry_resource').length,1,'recovery cleared the failure');
  await h.load();
  assert.equal(h.errors.length,0);
});

test('a data error is not requested again by GPU recovery',async t=>{
  const h=harness(t,{retryDelays:[],payloadDownload(){throw httpFailure(404);}});
  h.stream.update(h.data.view);
  await waitFor(()=>h.errors.length>0,'missing file');
  const downloads=h.downloads.length;
  h.stream.forget(h.renderer);h.stream.install(fakeRenderer());
  await sleep(20);
  assert.equal(h.downloads.length,downloads);
  assert.ok(!h.runtimeCalls.some(c=>c[0]==='retry_resource'));
});

test('manual retry replaces a stalled download and ignores its late response',async t=>{
  const stalled=deferred();
  let attempts=0,firstSignal;
  const h=harness(t,{pageDownload({signal,bytes}){
    if(++attempts===1){firstSignal=signal;return stalled.promise;}
    return bytes.slice();
  }});
  h.stream.update(h.data.view);
  await h.until(()=>attempts===1,'first page request');
  h.stream.retry();
  assert.equal(firstSignal.aborted,true);
  await h.load();
  stalled.resolve(new Uint8Array());
  await flush();
  assert.equal(attempts,2);
  assert.equal(h.errors.length,0);
  assert.equal(h.stream.stats.pending,0);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {gzipSync} from 'node:zlib';
import {createHash,webcrypto} from 'node:crypto';
import init,* as native from '../dist/pkg/korea_map.js';
import {createNationalStream} from '../dist/beta_3/stream.js';
import {decodePayload,validateDescriptor} from '../dist/beta_3/resources.js';

globalThis.crypto??=webcrypto;
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});
const MIB=1048576,hash=bytes=>createHash('sha256').update(bytes).digest('hex');
const flush=()=>new Promise(resolve=>setImmediate(resolve));
const scaleAt=y=>2*Math.PI*6371008.8/Math.cosh(Math.PI*(1-2*y));

// The fixture is an L-shaped original footprint. Its missing southeast quarter
// detects any accidental bbox render/pick fallback, including the roof LOD.
// Writes src/footprint_codec.rs's format for one registered-height building.
function outlineChunk(origin,building,ring){
  const out=[],varint=v=>{v=BigInt(v);while(v>=0x80n){out.push(Number(v&0x7fn)|0x80);v>>=7n;}out.push(Number(v));};
  const text=t=>{const b=Buffer.from(t);varint(b.length);out.push(...b);};
  const attributes=[];out.length=0;
  out.push(0b1000_0100);// HEIGHT_IS_RENDER | HAS_NAME, source 0 (building register)
  text(building.globalId);text(building.name);varint(Math.round(building.renderHeight*1000)*2);
  varint(Math.round(building.areaMeters2*100));attributes.push(...out.splice(0));
  varint(1);varint(1<<1);varint(ring.length);
  let cursor=[0,0];
  for(const point of ring)for(const axis of [0,1]){
    const q=Math.round(point[axis]*2**30),d=q-cursor[axis];cursor[axis]=q;
    varint(d<0?-2*d-1:2*d);
  }
  const geometry=out.splice(0);
  varint(1);varint(attributes.length);
  return Uint8Array.from([...Buffer.from('WGF1'),...out,...attributes,...geometry]);
}

function fixture({overlap=false,noData=false,minHeight=0,neighbor=false,edge=false,outlines=false}={}) {
  const key='7/110/50',side=1/128,origin=[110/128,0,50/128];
  const bounds=[origin[0],origin[2],origin[0]+side,origin[2]+side];
  const terrainKey=`terrain:${key}`,overviewKey=`overview:${key}:0`,files=new Map();
  const payload=(url,source)=>{
    const raw=Uint8Array.from(source),compressed=Uint8Array.from(gzipSync(raw));
    const descriptor={url,byteLength:raw.byteLength,compressedByteLength:compressed.byteLength,
      sha256:hash(compressed),uncompressedSha256:hash(raw)};
    files.set(url,{raw,compressed});return descriptor;
  };
  const packed=points=>{
    const bytes=new Uint8Array(points.length*28),view=new DataView(bytes.buffer);
    for(const [i,point] of points.entries()){
      [...point.slice(0,3),.7,.8,.9].forEach((value,j)=>view.setFloat32(i*28+j*4,value,true));
      view.setUint32(i*28+24,point[3]??0,true);
    }
    return bytes;
  };
  const terrainPoints=Array.from({length:129*129},(_,i)=>[(i%129)*side/128,1e-6,Math.floor(i/129)*side/128]);
  const terrainFaces=[];
  for(let z=0;z<128;z++)for(let x=0;x<128;x++){
    const nw=z*129+x,sw=nw+129,ne=nw+1,se=sw+1;
    terrainFaces.push(nw,sw,ne,ne,sw,se);
  }
  const vertices=payload('terrain/vertices.gz',packed(terrainPoints));
  const indices=payload('terrain/indices.gz',new Uint8Array(new Uint32Array(terrainFaces).buffer));
  const ground=payload('terrain/ground.gz',new Uint8Array(new Float32Array(129*129).fill(1e-6).buffer));
  const validity=payload('terrain/validity.gz',new Uint8Array(129*129).fill(noData?0:1));
  const peak=items=>items.reduce((sum,d)=>sum+d.byteLength*4+d.compressedByteLength*2,0);
  const terrain={key:terrainKey,origin,bounds,vertices,indices,ground,validity,gridSize:129,
    cpuBytes:2*MIB,gpuBytes:vertices.byteLength+indices.byteLength,
    transientBytes:peak([vertices,indices,ground,validity]),work:terrainFaces.length};
  const ring=[[.45,.45],[.55,.45],[.55,.5],[.5,.5],[.5,.55],[.45,.55]].map(p=>p.map(v=>v*side));
  const points=[],faces=[],buildings=[],instanceBytes=new Uint8Array((overlap?2:1)*56),instance=new DataView(instanceBytes.buffer);
  for(let number=0;number<(overlap?2:1);number++) {
    const id=number+1,height=25+number*5,vstart=points.length,istart=faces.length;
    const roof=(x,z)=>[x,(minHeight+height)/scaleAt(origin[2]+z),z,id];
    const floor=(x,z)=>[x,minHeight/scaleAt(origin[2]+z),z,id];
    points.push(...ring.map(([x,z])=>roof(x,z)));
    faces.push(...[0,1,3,1,2,3,0,3,5,3,4,5].map(i=>vstart+i));
    const roofWork=faces.length-istart;
    for(let edge=0;edge<ring.length;edge++) {
      const [a,b]=[ring[edge],ring[(edge+1)%ring.length]],start=points.length;
      points.push(floor(...a),floor(...b),roof(...b),roof(...a));
      faces.push(start,start+1,start+2,start,start+2,start+3);
    }
    const b=[side*.45,side*.45,side*.55,side*.55];
    const cornerScales=[b[1],b[3],b[1],b[3]].map(z=>scaleAt(origin[2]+z));
    const floorCorners=cornerScales.map(scale=>minHeight/scale);
    const roofCorners=cornerScales.map(scale=>(minHeight+height)/scale);
    [...b,...floorCorners,...roofCorners].forEach((v,j)=>instance.setFloat32(number*56+j*4,v,true));
    instanceBytes.set([180,200,220,255],number*56+48);instance.setUint32(number*56+52,id,true);
    buildings.push({id,globalId:`way/${12345+number}`,name:`L footprint ${id}`,source:'OSM height',
      sourceSlot:id,sourceKey:`way/${12345+number}`,minHeight,renderHeight:minHeight+height,areaMeters2:100,
      terrainKeys:[],detailPieceKeys:[],vertexRange:[vstart,points.length-vstart],indexRange:[istart,faces.length-istart],
      roofIndexCount:roofWork,fullWork:faces.length-istart,roofWork,geometricErrorMeters:height});
  }
  const mesh=payload('overview/mesh.gz',packed(points));
  const footprintIndices=payload('overview/indices.gz',new Uint8Array(new Uint32Array(faces).buffer));
  const instances=payload('overview/instances.gz',instanceBytes);
  const metadata=payload('overview/metadata.gz',Buffer.from(JSON.stringify({key:overviewKey,origin,buildings})));
  const tightBounds=[origin[0]+.45*side,origin[2]+.45*side,origin[0]+.55*side,origin[2]+.55*side];
  const overview={key:overviewKey,origin,bounds:neighbor&&!edge?tightBounds:bounds,buildingRepresentation:'footprint-v3',mesh,indices:footprintIndices,instances,metadata,
    instanceStride:56,instanceCount:buildings.length,vertexStride:28,vertexCount:points.length,indexCount:faces.length,
    cpuBytes:65536,gpuBytes:mesh.byteLength+footprintIndices.byteLength,
    transientBytes:peak([mesh,footprintIndices,instances,metadata])+65536,work:faces.length};
  if(outlines){
    // The same L as one compact file; the browser rebuilds the packed buffers.
    for(const role of ['mesh','indices','instances','metadata'])delete overview[role];
    buildings[0].source='vworld-building-register';
    const bytes=outlineChunk(origin,buildings[0],ring),rebuilt=new native.OutlineChunk(overviewKey,origin,bytes);
    const vertexCount=rebuilt.take_vertices().byteLength/28,indexCount=rebuilt.take_indices().length;rebuilt.free();
    overview.outlines=payload('overview/outlines.gz',bytes);
    Object.assign(overview,{vertexCount,indexCount,work:indexCount,gpuBytes:vertexCount*28+indexCount*4});
  }
  const page={formatVersion:2,datasetId:'footprint-stream-test',buildingRepresentation:'footprint-v3',key,z:7,x:110,y:50,
    origin,bounds,children:[],terrain,overview:[overview],details:[]};
  function pageReference(node){
    const raw=Uint8Array.from(Buffer.from(JSON.stringify(node))),url=`nodes/${node.key}.json`;
    files.set(url,{raw});
    return {key:node.key,origin:node.origin,bounds:node.bounds,url,pageBytes:raw.byteLength,pageSha256:hash(raw)};
  }
  const roots=[pageReference(page)],neighborKey='7/111/50',neighborTerrain=`terrain:${neighborKey}`;
  if(neighbor){
    const eastOrigin=[origin[0]+side,0,origin[2]];
    const eastBounds=[eastOrigin[0],eastOrigin[2],eastOrigin[0]+side,eastOrigin[2]+side];
    const terrainTile={...terrain,key:neighborTerrain,origin:eastOrigin,bounds:eastBounds};
    roots.push(pageReference({...page,key:neighborKey,x:111,origin:eastOrigin,bounds:eastBounds,terrain:terrainTile,overview:[]}));
  }
  const manifest={formatVersion:2,datasetId:page.datasetId,buildingRepresentation:'footprint-v3',
    bounds:neighbor?[bounds[0],bounds[1],bounds[2]+side,bounds[3]]:bounds,roots};
  const matrix=[2/side,0,0,0,0,-2/side,0,0,0,0,-50000,0,
    -1-2*origin[0]/side,1+2*origin[2]/side,0,1];
  const view={bounds,zoom:15,matrix,width:800,height:800,buildings:true,ground:true,subway:false};
  return {files,manifest,page,view,origin,side,terrainKey,neighborTerrain,overviewKey,buildings,meshBytes:mesh.byteLength,indexBytes:footprintIndices.byteLength};
}

// Recorder only for GPU calls. CpuMesh import, indexing, ground anchoring,
// pixel error decisions, ownership and triangle picking are the shipped WASM.
function fakeRenderer() {
  const events=[],layers=new Map();let view;
  const has=id=>assert.ok(layers.has(id),`Layer ${id} must exist before configuration`);
  return {
    events,layers,setView(next){view=next;},
    upload_cpu_layer(id,owner){events.push(['terrain',id,owner.index_count()]);layers.set(id,{owner});},
    update_cpu_footprints(id,owner,_opacity,maxVertices,maxIndices){
      events.push(['footprint',id,owner.vertex_count(),owner.index_count(),owner.cpu_bytes()]);
      assert.ok(owner.byte_length()<=maxVertices+maxIndices,'admitted geometry is bounded by its immutable source');
      // Like the WebGPU renderer, remember which mesh was uploaded, not the mesh.
      if(owner.vertex_count())layers.set(id,{...layers.get(id),resource:owner.layer_resource()});else layers.delete(id);
    },
    update_cpu_instances_v2(){assert.fail('original polygon mode must never render a bounding box');},
    remove_layer(id){events.push(['remove',id]);layers.delete(id);},
    set_layer_origin(id,x,z){has(id);layers.get(id).origin=[x,z];},
    set_layer_group(id){has(id);},set_layer_visible(id,value){has(id);layers.get(id).visible=value;},
    set_layer_opacity(id){has(id);},set_layer_occluder(id,value){has(id);layers.get(id).occluder=value;},set_layer_surface_style(id){has(id);},
    set_layer_selected_features(id,ids){has(id);events.push(['selected',id,Array.from(ids)]);},
    pick_occluder_depth(){return undefined;},
    layer_may_pick(id){return Boolean(layers.get(id)?.visible);},
    pick_layer_cpu(id,owner,x,y,width,height){
      const layer=layers.get(id);if(!layer?.visible)return new Float64Array();
      if(layer.resource!==undefined&&layer.resource!==owner.layer_resource())return new Float64Array();
      const m=view.matrix,[ox,oz]=layer.origin,result=new Float32Array(16);
      for(let row=0;row<4;row++){
        result[row]=m[row];result[4+row]=m[8+row];result[8+row]=m[4+row];
        result[12+row]=m[row]*ox+m[4+row]*oz+m[12+row];
      }
      // The SDK matrix is OpenGL clip space; native CpuMesh uses WebGPU depth.
      for(let col=0;col<4;col++)result[col*4+2]=(result[col*4+2]+result[col*4+3])*.5;
      return this.lastPick=owner.pick(result,x,y,width,height);
    }
  };
}

function harness(t,options={}) {
  const data=fixture(options),owners=[],compacts=[],picks=[],downloads=[],errors=[],calls=[],changes=[];
  const runtimeOwner=new native.KoreaRuntime(),atlasOwner=new native.GroundAtlas();
  runtimeOwner.register_manifest_json(JSON.stringify(data.manifest));
  const runtime=new Proxy(runtimeOwner,{get(target,key){const value=target[key];return typeof value==='function'?
    (...args)=>{calls.push([key,...args]);return value.apply(target,args);}:value;}});
  const track=(owner,kind,list=owners)=>{
    const record={owner,kind,freed:0};list.push(record);const release=owner.free.bind(owner);
    owner.free=()=>{assert.equal(++record.freed,1,`${kind} must be freed exactly once`);release();};return owner;
  };
  const module={...native,FootprintMesh:{from_packed(...args){return track(native.FootprintMesh.from_packed(...args),'original footprint');}},CpuMesh:{
    from_indexed_surface(...args){return track(native.CpuMesh.from_indexed_surface(...args),'terrain');},
    from_indexed_packed(...args){return track(native.CpuMesh.from_indexed_packed(...args),'terrain');}
  }};
  const atlas={insert(...args){return atlasOwner.insert(...args);},remove(...args){return atlasOwner.remove(...args);},
    set_active(...args){return atlasOwner.set_active(...args);},generation(){return atlasOwner.generation();},
    set_terrain_enabled(value){atlasOwner.set_terrain_enabled(value);},
    anchor_footprints(...args){return track(atlasOwner.anchor_footprints(...args),'anchored footprint',compacts);},
    anchor_generation(){return atlasOwner.anchor_generation();},
    reanchor_footprints(...args){return track(atlasOwner.reanchor_footprints(...args),'picking footprint',picks);}};
  const direct={async fetchPageBytes(_base,path,signal){signal.throwIfAborted();downloads.push(path);return data.files.get(path).raw.slice();},
    async fetchCompressed(_base,descriptor,signal){signal.throwIfAborted();validateDescriptor(descriptor);downloads.push(descriptor.url);return data.files.get(descriptor.url).compressed.slice();},decodePayload};
  const transport=options.wrapTransport?.(direct)??direct;
  let renderer=fakeRenderer();renderer.setView(data.view);
  const stream=createNationalStream({module,runtime,atlas,base:'http://localhost/data/korea/footprint-stream-test/',footprints:true,
    transport,onError:(error,request)=>errors.push({error,request}),onChange:()=>changes.push(stream.hasPlan)});
  stream.install(renderer);
  t.after(()=>{stream.dispose();atlasOwner.free();runtimeOwner.free();});
  async function until(predicate,label) {
    const end=Date.now()+8000;
    while(!predicate()){
      if(errors.length)assert.fail(`${label}: ${String(errors[0].error)}`);
      if(Date.now()>end)assert.fail(`${label}: ${JSON.stringify(stream.stats)}`);
      await flush();
    }
  }
  const update=view=>{renderer.setView(view);stream.update(view);};
  async function load(view=data.view){update(view);await until(()=>stream.stats.pending===0&&
    stream.stats.plan?.renderResources.includes(data.overviewKey)&&stream.stats.overviewCount+stream.stats.detailCount===(options.noData&&view.ground?0:data.buildings.length),'original footprint load');}
  function recover(configure){
    stream.forget(renderer);
    renderer=fakeRenderer();renderer.setView(data.view);
    configure?.(renderer);
    stream.install(renderer);return renderer;
  }
  function assertBudget(){
    const usage=JSON.parse(runtimeOwner.usage_json());
    const actual=[...owners,...compacts].filter(o=>o.freed===0).reduce((bytes,o)=>bytes+o.owner.cpu_bytes(),0)+atlasOwner.cpu_bytes();
    assert.ok(actual<=usage.cpuBytes,'charged ownership includes cached originals, compact picking owners and ground grids');
    assert.ok(usage.cpuBytes+usage.reservedCpuBytes<=128*MIB);assert.ok(usage.gpuBytes+usage.reservedGpuBytes<=96*MIB);
    assert.ok(usage.transientBytes<=32*MIB);return usage;
  }
  return {data,stream,runtime:runtimeOwner,atlas:atlasOwner,owners,compacts,picks,downloads,errors,calls,changes,until,load,update,recover,assertBudget,get renderer(){return renderer;}};
}

test('roof and full LOD retain the original L silhouette and never issue instance-box rendering',async t=>{
  const h=harness(t);await h.load();
  assert.equal(h.stream.stats.overviewCount,1);assert.equal(h.stream.stats.detailCount,0);
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').at(-1)[3],12,'roof submits original polygon triangles');
  assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
  assert.deepEqual(h.stream.pick(420,420,800,800),[],'the missing L quarter must remain empty');
  const usage=h.assertBudget();assert.ok(usage.groundBytes>0,'runtime SSE owns actual active terrain grids');
  assert.equal(h.errors.length,0);
});

test('a compact outline chunk rebuilds the same L footprint, roof and picking',async t=>{
  const h=harness(t,{outlines:true});await h.load();
  assert.deepEqual(h.downloads.filter(path=>path.startsWith('overview/')),['overview/outlines.gz'],'one file per chunk');
  assert.equal(h.stream.stats.overviewCount,1);
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').at(-1)[3],12,'roof submits the original polygon triangles');
  assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
  assert.deepEqual(h.stream.pick(420,420,800,800),[],'the missing L quarter must remain empty');
  h.assertBudget();
  assert.equal(h.errors.length,0);
});

test('the payloads of one chunk bundle are fetched together instead of one round trip each',async t=>{
  let active=0,peak=0;
  const h=harness(t,{wrapTransport:base=>({...base,async fetchCompressed(...args){
    active++;peak=Math.max(peak,active);
    try{await new Promise(resolve=>setTimeout(resolve,5));return await base.fetchCompressed(...args);}finally{active--;}
  }})});
  await h.load();
  assert.ok(peak>=3,`overview instances, metadata, mesh and indices overlap (peak ${peak})`);
  assert.equal(h.errors.length,0);
});

test('terrain starts off and toggling it moves the building base without changing its height',async t=>{
  const html=readFileSync(new URL('../dist/beta_3/index.html',import.meta.url),'utf8');
  const groundInput=html.match(/<input\b[^>]*\bid="ground"[^>]*>/)?.[0];
  assert.ok(groundInput);
  const ground=/\schecked(?:[\s=>]|$)/.test(groundInput);
  assert.equal(ground,false);

  const h=harness(t,{minHeight:5}),flat={...h.data.view,ground};await h.load(flat);
  assert.ok(h.downloads.every(path=>!path.startsWith('terrain/')),'flat startup loads buildings without terrain');
  const terrain=()=>h.renderer.layers.get(100);
  function roofDepth(){
    const [,layer]=[...h.renderer.layers].find(([id])=>id>=1000000);
    assert.equal(layer.visible,true);
    // The stream rebuilds the freed mesh it drew; read the renderer's answer.
    h.renderer.lastPick=null;
    assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
    const [feature,depth]=h.renderer.lastPick;
    assert.equal(feature,1);
    return depth;
  }
  const {renderHeight,minHeight}=h.data.buildings[0],scale=scaleAt(h.data.origin[2]+.525*h.data.side);
  const expectedRoof=(renderHeight-minHeight)/scale;
  const flatDepth=roofDepth();
  assert.ok(Math.abs(flatDepth-(.5-25000*expectedRoof))<1e-7,'flat roof retains its source height');
  assert.equal(terrain(),undefined);

  h.update(h.data.view);
  await h.until(()=>terrain()?.visible&&h.stream.stats.pending===0,'terrain loads when enabled');
  const downloads=h.downloads.length;
  assert.ok(Math.abs(roofDepth()-(flatDepth-25000*(1e-6+minHeight/scale)))<1e-7,
    'terrain-enabled geometry includes sampled ground and its original minimum height');
  assert.equal(terrain().visible,true);assert.equal(terrain().occluder,true);

  h.update(flat);
  assert.equal(roofDepth(),flatDepth);
  assert.equal(terrain().visible,false);assert.equal(terrain().occluder,false);

  const orbit={...flat,matrix:[...flat.matrix]};orbit.matrix[9]=100000;
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  h.update(orbit);
  assert.equal(h.stream.pick(380,438,800,800)[0]?.globalId,'way/12345','flat walls reach the base plane');
  h.update({...orbit,ground:true});
  assert.deepEqual(h.stream.pick(380,438,800,800),[],'anchored walls start above the flat base plane');
  assert.equal(h.downloads.length,downloads);
  assert.equal(h.errors.length,0);
});

for(const edge of [false,true])test(edge?'a terrain tile sharing a footprint boundary invalidates its ground anchor':
  'panning across an unrelated terrain tile reuses the footprint and retained terrain GPU layers',async t=>{
  const h=harness(t,{neighbor:true,edge});
  const {origin:[x,,z],side,view,terrainKey,neighborTerrain}=h.data;
  const inside={...view,bounds:[x+.25*side,z+.25*side,x+.75*side,z+.75*side]};
  const pan={...inside,bounds:[x+.4*side,z+.25*side,x+1.05*side,z+.75*side]};
  const tiles=()=>h.stream.terrainTiles.map(tile=>tile.key);
  const terrainUploads=()=>h.renderer.events.filter(([event])=>event==='terrain').length;
  const footprintUploads=()=>h.renderer.events.filter(([event])=>event==='footprint').length;
  await h.load(inside);
  assert.deepEqual(tiles(),[terrainKey]);
  assert.equal(terrainUploads(),1);
  const anchored=h.compacts.length;
  const initialUploads=footprintUploads();

  h.update(pan);
  await h.until(()=>h.stream.stats.pending===0&&tiles().includes(neighborTerrain),'neighbor uploads');
  assert.equal(terrainUploads(),2,'the retained terrain stays in the same GPU buffer');
  assert.equal(footprintUploads(),initialUploads+Number(edge));
  assert.equal(h.compacts.length,anchored+Number(edge),'an unrelated terrain tile must not re-anchor the footprint');
  assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');

  h.update(inside);
  assert.deepEqual(tiles(),[terrainKey]);
  assert.equal(h.stream.residentTerrain(neighborTerrain.slice('terrain:'.length))?.key,neighborTerrain);
  assert.equal(h.stream.residentTerrain('7/112/50'),undefined);
  assert.equal(footprintUploads(),initialUploads+2*Number(edge));
  h.update(pan);
  assert.equal(terrainUploads(),2,'re-entering a cached terrain tile never re-uploads it');
  assert.equal(footprintUploads(),initialUploads+3*Number(edge));
  assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
  assert.deepEqual(h.errors,[]);
});

test('a resident footprint leaving the screen keeps its upload without counting, picking or re-anchoring it',async t=>{
  const h=harness(t);await h.load();
  const {view,overviewKey}=h.data,anchored=h.compacts.length,uploads=h.renderer.events.filter(e=>e[0]==='footprint').length;
  assert.ok(h.compacts.every(c=>c.freed===1),'the anchored mesh is freed once uploaded');
  const away={...view,matrix:[...view.matrix]};away.matrix[12]+=3;
  for(let i=0;i<10;i++){
    h.update(away);
    assert.ok(h.stream.stats.plan.renderResources.includes(overviewKey));
    assert.equal(h.stream.stats.overviewCount+h.stream.stats.detailCount,0);
    assert.deepEqual(h.stream.pick(380,420,800,800),[]);
    h.update(view);
    assert.equal(h.stream.stats.overviewCount,1);
    assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
  }
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').length,uploads);
  assert.equal(h.compacts.length,anchored);
  assert.ok(h.picks.length>0&&h.picks.every(c=>c.freed===1),'each click-time rebuild is freed');
  h.assertBudget();
  h.update(away);
  h.update({...away,buildings:false});
  h.update(view);
  assert.equal(h.compacts.length,anchored+1,'disabled buildings drop the hidden admission');
  assert.deepEqual(h.errors,[]);
});

test('a shape just beside the screen stays drawn and uncounted, so panning back rebuilds nothing',async t=>{
  const h=harness(t);await h.load();
  const {view}=h.data,anchored=h.compacts.length,uploads=h.renderer.events.filter(e=>e[0]==='footprint').length;
  // The L now sits 5% of a screen width past the right edge.
  const beside={...view,matrix:[...view.matrix]};beside.matrix[12]+=1.2;
  const layer=()=>[...h.renderer.layers].find(([id])=>id>=1000000)?.[1];
  for(let i=0;i<5;i++){
    h.update(beside);
    assert.equal(layer()?.visible,true,'kept shapes stay on the GPU and drawn');
    assert.equal(h.stream.stats.overviewCount+h.stream.stats.detailCount,0,'only on-screen shapes are counted');
    assert.deepEqual(h.stream.pick(380,420,800,800),[]);
    h.update(view);
    assert.equal(h.stream.stats.overviewCount,1);
  }
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').length,uploads,'no re-upload');
  assert.equal(h.compacts.length,anchored,'no re-anchoring');
  h.assertBudget();
  assert.deepEqual(h.errors,[]);
});

test('a hidden compact is replaced when terrain or selected LOD changes before re-entry',async t=>{
  const h=harness(t);await h.load();
  const {view}=h.data,initial=h.compacts.at(-1);
  const away={...view,matrix:[...view.matrix]};away.matrix[12]+=3;
  h.update(away);
  h.update({...away,ground:false});
  h.update({...view,ground:false});
  assert.equal(initial.freed,1);
  const flat=h.compacts.at(-1);
  assert.equal(h.stream.stats.overviewCount,1);
  h.update({...away,ground:false});
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  h.update({...view,ground:false});
  assert.equal(flat.freed,1);
  assert.equal(h.stream.stats.detailCount,1);
  assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
  h.assertBudget();assert.deepEqual(h.errors,[]);
});

test('footprint selection writes only changed local flags and restores them after GPU recovery',async t=>{
  const h=harness(t);await h.load();
  const writes=()=>h.renderer.events.filter(([event])=>event==='selected').map(([, ,ids])=>ids);
  assert.deepEqual(writes(),[]);
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  h.stream.syncSelection();
  h.runtime.toggle_selection('way/99999');h.stream.syncSelection();
  assert.deepEqual(writes(),[[1]],'unrelated IDs leave this layer untouched');
  h.runtime.clear_selection();h.stream.syncSelection();h.stream.syncSelection();
  assert.deepEqual(writes(),[[1],[]]);
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  assert.deepEqual(writes(),[[1],[],[1]]);
  h.recover();
  await h.until(()=>h.stream.stats.pending===0&&h.stream.stats.detailCount===1,'selected footprint recovery');
  h.stream.syncSelection();
  assert.deepEqual(writes(),[[1]],'a new device needs the current selection exactly once');
  assert.deepEqual(h.errors,[]);
});

test('selection redraw and canonical clear survive a lost GPU during mask update',async t=>{
  const h=harness(t);await h.load();
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  const lost=new Error('device lost');
  h.renderer.set_layer_selected_features=()=>{throw lost;};
  h.runtime.clear_selection();
  const changes=h.changes.length;
  assert.doesNotThrow(()=>h.stream.syncSelection());
  assert.equal(h.errors.shift()?.error,lost);
  assert.equal(h.changes.length,changes+1,'selection clear still notifies the UI');
  assert.deepEqual(JSON.parse(h.runtime.selection_json()),[]);

  h.recover();
  await h.until(()=>h.stream.stats.pending===0&&h.stream.stats.overviewCount===1,'cleared footprint recovery');
  assert.ok(h.renderer.events.every(([type])=>type!=='selected'),'replacement buffers start unselected');
  assert.deepEqual(h.errors,[]);
});

test('terrain depth filters a hidden building and preserves nearer building hits',async t=>{
  const h=harness(t,{overlap:true});await h.load();
  const renderer=h.renderer;
  renderer.pick_layer_cpu=()=>Float64Array.of(1,.25,2,.7);
  renderer.pick_occluder_depth=(id,owner)=>{
    assert.equal(renderer.layers.get(id)?.owner,owner);
    return .4;
  };
  assert.deepEqual(h.stream.pick(380,420,800,800).map(building=>building.id),[1]);
  renderer.pick_occluder_depth=()=>.25-1e-7;
  assert.deepEqual(h.stream.pick(380,420,800,800).map(building=>building.id),[1]);
  renderer.pick_occluder_depth=()=>undefined;
  assert.deepEqual(h.stream.pick(380,420,800,800).map(building=>building.id),[1,2]);
});

test('selection changes an unchanged camera from roof to complete extrusion and back',async t=>{
  const h=harness(t);await h.load();const downloads=h.downloads.length;
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  assert.equal(h.stream.stats.overviewCount,0);assert.equal(h.stream.stats.detailCount,1);
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').at(-1)[3],48);
  h.assertBudget();
  assert.deepEqual(h.stream.pick(420,420,800,800),[],'full geometry preserves the concave silhouette');
  assert.ok(h.renderer.events.some(e=>e[0]==='selected'&&e[2].includes(1)));
  h.runtime.toggle_selection('way/12345');h.stream.syncSelection();
  assert.equal(h.stream.stats.overviewCount,1);assert.equal(h.stream.stats.detailCount,0);
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').at(-1)[3],12);
  assert.equal(h.downloads.length,downloads,'per-feature LOD shares its cached source');
  h.assertBudget();
  assert.equal(h.errors.length,0);
});

test('fixed zoom orbit follows projected wall error while preserving polygon picking',async t=>{
  const h=harness(t);await h.load();const downloads=h.downloads.length;
  const orbit={...h.data.view,matrix:[...h.data.view.matrix]};orbit.matrix[9]=10000;
  h.update(orbit);assert.equal(h.stream.stats.detailCount,1);assert.equal(h.stream.stats.overviewCount,0);
  assert.equal(h.stream.stats.admission.transitions[0].lod,'full');
  h.update(h.data.view);assert.equal(h.stream.stats.overviewCount,1);
  assert.equal(h.stream.stats.admission.transitions[0].lod,'roof');
  assert.deepEqual(h.stream.pick(420,420,800,800),[]);
  assert.equal(h.downloads.length,downloads);assert.equal(h.errors.length,0);
});

for(const stage of ['anchor','upload','configure'])test(`failed footprint ${stage} drops the unusable layer and retries with the current LOD`,async t=>{
  const h=harness(t);await h.load();
  const before=h.compacts.at(-1),downloads=h.downloads.length;
  const orbit={...h.data.view,matrix:[...h.data.view.matrix]};orbit.matrix[9]=10000;
  let restore;
  if(stage==='anchor'){
    const original=h.atlas.anchor_footprints;
    h.atlas.anchor_footprints=()=>{throw new Error('Injected footprint anchor failure');};
    restore=()=>{h.atlas.anchor_footprints=original;};
  }else if(stage==='upload'){
    const original=h.renderer.update_cpu_footprints;
    h.renderer.update_cpu_footprints=()=>{throw new Error('Injected footprint upload failure');};
    restore=()=>{h.renderer.update_cpu_footprints=original;};
  }else{
    h.recover(renderer=>{
      const original=renderer.set_layer_origin;
      renderer.set_layer_origin=(id,...args)=>{if(id>=1000000)throw new Error('Injected footprint configure failure');return original(id,...args);};
      restore=()=>{renderer.set_layer_origin=original;};
    });
  }
  h.update(orbit);
  assert.match(String(h.errors.at(-1)?.error),new RegExp(`footprint ${stage} failure`));
  assert.equal(before.freed,1,'old picking owner must be released without retaining two compacts');
  assert.equal(h.stream.stats.overviewCount+h.stream.stats.detailCount,0);
  assert.deepEqual(h.stream.pick(380,420,800,800),[],'a raw FootprintMesh must never be passed to the CpuMesh picker');
  assert.ok(h.compacts.every(owner=>owner.freed===1),'failed replacement compacts are released exactly once');
  assert.ok(![...h.renderer.layers.keys()].some(id=>id>=1000000),'failed geometry must not remain visible');
  restore();h.errors.length=0;h.update(orbit);
  assert.equal(h.stream.stats.detailCount,1,'retry must recalculate full LOD rather than reuse old roof admission');
  assert.equal(h.stream.stats.overviewCount,0);
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').at(-1)[3],48);
  assert.equal(h.downloads.length,downloads);assert.equal(h.errors.length,0);h.assertBudget();
});

test('a camera near plane crossing selects the complete polygon conservatively at the same zoom',async t=>{
  const h=harness(t);await h.load();const downloads=h.downloads.length;
  const near={...h.data.view,matrix:[...h.data.view.matrix]};
  near.matrix[10]=1000000;near.matrix[14]=-2.1;
  h.update(near);
  assert.equal(h.stream.stats.detailCount,1);assert.equal(h.stream.stats.overviewCount,0);
  assert.equal(h.stream.stats.admission.transitions[0].lod,'full');
  assert.equal(h.stream.stats.admission.transitions[0].errorPixels,null,'near-plane error is not assigned a falsely finite bound');
  assert.equal(h.renderer.events.filter(e=>e[0]==='footprint').at(-1)[3],48);
  h.update(h.data.view);assert.equal(h.stream.stats.overviewCount,1);
  assert.deepEqual(h.stream.pick(420,420,800,800),[]);
  assert.equal(h.downloads.length,downloads);h.assertBudget();assert.equal(h.errors.length,0);
});

test('indexed original polygons preserve overlapping selections and GPU recovery without downloads',async t=>{
  const h=harness(t,{overlap:true});await h.load();
  const hits=h.stream.pick(380,420,800,800);
  assert.deepEqual(new Set(hits.map(b=>b.globalId)),new Set(['way/12345','way/12346']));
  assert.deepEqual(h.stream.pick(420,420,800,800),[]);
  for(const b of hits)h.runtime.toggle_selection(b.globalId);h.stream.syncSelection();
  const downloads=h.downloads.length,owners=h.owners.length;h.recover();
  await h.until(()=>h.stream.stats.pending===0&&h.stream.stats.detailCount===2,'cached polygon recovery');
  assert.equal(h.downloads.length,downloads);assert.equal(h.owners.length,owners);
  assert.deepEqual(JSON.parse(h.runtime.selection_json()),['way/12345','way/12346']);
  assert.equal(h.stream.pick(380,420,800,800).length,2);
  h.assertBudget();
  h.stream.dispose();h.stream.dispose();
  assert.ok(h.owners.every(o=>o.freed===1));assert.ok(h.compacts.every(o=>o.freed===1));
  assert.equal(JSON.parse(h.runtime.usage_json()).candidateBytes,0);assert.equal(h.errors.length,0);
});

test('missing active ground omits a complete canonical polygon instead of drawing a partial shape or box',async t=>{
  const h=harness(t,{noData:true});await h.load();
  assert.equal(h.stream.stats.overviewCount,0);assert.equal(h.stream.stats.detailCount,0);
  assert.ok(h.renderer.events.some(e=>e[0]==='footprint'&&e[2]===0&&e[3]===0));
  h.assertBudget();
  assert.deepEqual(h.stream.pick(380,420,800,800),[]);
  h.update({...h.data.view,ground:false});
  assert.equal(h.stream.stats.overviewCount+h.stream.stats.detailCount,1);
  assert.equal(h.stream.pick(380,420,800,800)[0]?.globalId,'way/12345');
  assert.equal(h.errors.length,0);
});

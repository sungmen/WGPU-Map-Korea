import {MIB,fetchPageBytes,fetchCompressed,decodePayload,verifyPageBytes,createSerialDecoder,importMesh} from './resources.js?v=retry-limits';
import {createDataCache} from './data-cache.js?v=stream-validation';
import {applyEstimatedBuildingHeights} from './estimated-buildings.js?v=building-estimates';
// The native runtime makes coverage, LOD, admission and budget decisions. This
// bridge owns asynchronous browser requests and the corresponding WASM handles.
export const DEFAULT_TERRAIN_OPACITY=.78;
const EMPTY=Object.freeze([]);
// Include shared edges and the rounding margin of tile-relative Float32 vertices.
const GROUND_EDGE_MARGIN=1e-7;
// Allow a few Float32 clip-depth ULPs at shared ground/building edges.
const PICK_DEPTH_MARGIN=2e-7;
// A request that failed for a reason a later request can fix (network, time
// limit, HTTP 408/429/5xx, a GPU upload) is tried again on its own after these
// waits, then left for the manual retry: about 16 s in all. They stay short
// because finer levels wait for coarser ones to load first. Missing files and
// bytes that do not match their descriptor are reported at once instead.
export const RETRY_DELAYS=Object.freeze([200,500,1000,2000,4000,8000]);
// Marked by the transport (resources.js); read as a property so a cached older
// transport module still loads, and only loses the automatic retry.
const transientFailure=error=>error?.transient===true||error?.name==='TimeoutError';
function sameList(a,b) {
  if(a===b)return true;
  if(!a||!b||a.length!==b.length)return false;
  for(let index=0;index<a.length;index++)if(a[index]!==b[index])return false;
  return true;
}
function touchesGround(bounds,tile) {
  return bounds[0]<=tile[2]+GROUND_EDGE_MARGIN&&bounds[2]+GROUND_EDGE_MARGIN>=tile[0]&&
    bounds[1]<=tile[3]+GROUND_EDGE_MARGIN&&bounds[3]+GROUND_EDGE_MARGIN>=tile[1];
}
function changedGroundBounds(previous,next) {
  const remaining=new Map(previous.map(tile=>[tile.key,tile]));
  const changed=[];
  for(const tile of next){
    const old=remaining.get(tile.key);
    remaining.delete(tile.key);
    if(old!==tile&&(!tile.signature||old?.signature!==tile.signature))changed.push(tile.bounds);
  }
  for(const tile of remaining.values())changed.push(tile.bounds);
  return changed;
}
function footprintDetails(buildings) {
  // Retain just the fields used by a click or selection. Offsets avoid keeping
  // hundreds of parsed geometry metadata objects in each resident tile.
  const ids=new Uint32Array(buildings.length);
  const offsets=new Uint32Array(buildings.length+1);
  const records=[],globalIds=[];
  let length=0,idBytes=0;
  for(let i=0;i<buildings.length;i++){
    const {id,globalId,name,source,height,levels,areaMeters2}=buildings[i];
    ids[i]=id;
    globalIds.push(globalId);idBytes+=32+globalId.length*2;
    const record=JSON.stringify({name,source,height,levels,areaMeters2});
    records.push(record);length+=record.length;offsets[i+1]=length;
  }
  const data=records.join('');
  return {ids,globalIds,bytes:ids.byteLength+offsets.byteLength+data.length*2+idBytes+256,
    get(i){return {id:ids[i],globalId:globalIds[i],...JSON.parse(data.slice(offsets[i],offsets[i+1]))};}};
}
export function createNationalStream({module,runtime,atlas,base,onChange=()=>{},onError=()=>{},metrics,footprints=false,isApartment,
  transport={fetchPageBytes,fetchCompressed,decodePayload},cache=createDataCache({namespace:base}),retryDelays=RETRY_DELAYS}) {
  const resources=new Map(),pending=new Map(),decoder=createSerialDecoder();
  // key -> {attempt, timer, transient}: consecutive failures, the pending
  // automatic retry and whether the last failure may heal on its own.
  const retries=new Map();
  const nextId={terrain:100,overview:1000000,detail:2000000,subway:3000000};
  let renderer=null,closed=false,view=null,lastPlan=null,lastAdmission=null,admissionSignature=null,pumping=false,again=false;
  let terrainTiles=EMPTY,terrainEnabled,terrainAnchorVersion,terrainCacheRevision=0;
  let renderKeys=EMPTY,visibleKeys=new Set(),admittedChunks=new Map();
  let selectedJson,selectedIds=new Set();
  let ioUpdateQueued=false,ioChangePending=false;
  const ownsRequest=item=>!closed&&pending.get(item.request.key)===item;

  function selection() {
    const json=runtime.selection_json();
    if(json!==selectedJson){selectedIds=new Set(JSON.parse(json));selectedJson=json;}
    return json;
  }
  function removeLayer(target,id) {
    try{target?.remove_layer(id);}catch{}
  }
  function release(resource) {
    if(resource.terrain)terrainCacheRevision++;
    if(resource.installedRenderer===renderer)removeLayer(renderer,resource.gpuId);
    try{atlas.remove(resource.key);}finally{
      try{resource.owner.free();}finally{runtime.unregister_candidates(resource.key);}
    }
  }
  function syncLayerSelection(resource,fresh=false) {
    // A newly uploaded layer starts with no selected features, even after
    // device recovery. In-place geometry updates keep its existing flags.
    const previous=fresh?EMPTY:resource.layerSelection;
    const ids=selectedIds.size?[]:EMPTY;
    if(selectedIds.size){
      const details=resource.footprintDetails;
      if(details){
        for(let i=0;i<details.ids.length;i++)if(selectedIds.has(details.globalIds[i]))ids.push(details.ids[i]);
      }else for(const building of resource.metadata?.buildings??[]){
        if(selectedIds.has(building.globalId))ids.push(building.id);
      }
    }
    if(!sameList(previous,ids))renderer.set_layer_selected_features(resource.gpuId,new Uint32Array(ids));
    resource.layerSelection=ids.length?ids:EMPTY;
  }
  function opacityFor(kind,currentView) {
    if(kind==='terrain')return currentView?.groundOpacity??DEFAULT_TERRAIN_OPACITY;
    if(kind==='subway')return currentView?.subwayOpacity??1;
    return currentView?.buildingOpacity??.92;
  }
  function layerVisibility(resource,visible) {
    if(resource.layerVisible===visible)return;
    renderer.set_layer_visible(resource.gpuId,visible);
    resource.layerVisible=visible;
  }
  function layerOpacity(resource,opacity) {
    if(resource.layerOpacity===opacity)return;
    renderer.set_layer_opacity(resource.gpuId,opacity);
    resource.layerOpacity=opacity;
  }
  function markReady(resource) {
    if(resource.kind==='overview'){
      runtime.mark_resource_ready(resource.key,resource.cpuBytes,resource.gpuBytes);
      return;
    }
    const target=renderer;
    try {
      if(target){
        const opacity=opacityFor(resource.kind,view);
        target.upload_cpu_layer(resource.gpuId,resource.owner,opacity,resource.kind==='subway');
        target.set_layer_origin(resource.gpuId,resource.origin[0],resource.origin[2]);
        target.set_layer_group(resource.gpuId,resource.kind==='subway'?20:0);
        target.set_layer_visible(resource.gpuId,false);
        resource.layerVisible=false;
        resource.layerOpacity=opacity;
        resource.layerOccluder=false;
        resource.layerSlope=undefined;
        if(resource.kind==='detail'){selection();syncLayerSelection(resource,true);}
      }
      runtime.mark_resource_ready(resource.key,resource.cpuBytes,resource.gpuBytes);
      resource.installedRenderer=target;
    } catch(error) {
      removeLayer(target,resource.gpuId);
      resource.installedRenderer=null;
      throw error;
    }
  }
  function updateAfterIo(changed=false) {
    ioChangePending ||= changed;
    if(ioUpdateQueued)return;
    ioUpdateQueued=true;
    // Batch completions from the same turn without delaying new transfers to a frame.
    queueMicrotask(()=>{
      ioUpdateQueued=false;
      const notify=ioChangePending;
      ioChangePending=false;
      if(closed)return;
      try {
        update(view);
        if(notify&&!closed)onChange();
      } catch(error){report(error);}
    });
  }
  async function download(item) {
    const {request,controller}=item;
    try {
      if(request.kind==='page') {
        const d=request.payloads[0].payload;
        // Pages already seen come from the local cache; only a miss is counted as a transfer.
        const bytes=await cache.load(d.sha256,async()=>{
          const fresh=await transport.fetchPageBytes(base,d.url,controller.signal,Math.min(4*MIB,d.byteLength));
          await verifyPageBytes(fresh,d.byteLength,d.sha256,controller.signal);
          metrics?.transfer(fresh.byteLength);
          return fresh;
        },controller.signal);
        if(!ownsRequest(item))return;
        await verifyPageBytes(bytes,d.byteLength,d.sha256,controller.signal);
        if(!ownsRequest(item))return;
        item.compressed={page:bytes};
      } else {
        item.compressed={};
        // Each bundle is one reserved runtime request. Its few small payloads
        // are fetched together, so a chunk costs one round trip instead of one
        // per file; the planner still starts at most `network` bundles at once.
        // Files seen before are read from the local cache instead of the network.
        const fetched=await Promise.all(request.payloads.map(({payload})=>cache.load(payload.sha256,async()=>{
          const fresh=await transport.fetchCompressed(base,payload,controller.signal);
          metrics?.transfer(payload.compressedByteLength);
          return fresh;
        },controller.signal)));
        if(!ownsRequest(item))return;
        request.payloads.forEach(({role},index)=>{item.compressed[role]=fetched[index];});
      }
      if(!ownsRequest(item))return;
      item.downloaded=true;
      runtime.mark_downloaded(request.key);updateAfterIo();
    }catch(error){fail(item,error);}
  }
  // Errors raised by callbacks the stream calls from its own timers or
  // promise handlers have no caller to reach; hand them to onError instead.
  function report(error,request,retry) {
    try{onError(error,request,retry);}catch(reported){console.error(reported);}
  }
  function notifyChange() {
    if(closed)return;
    try{onChange();}catch(error){report(error);}
  }
  function fail(item,error,gpu=false) {
    if(!ownsRequest(item))return;
    const key=item.request.key;
    pending.delete(key);item.controller.abort();item.compressed=null;
    try{runtime.mark_resource_failed(key,String(error?.message??error));}catch{}
    const retry=retries.get(key)??{attempt:0,timer:null,transient:false};
    retry.transient=gpu||transientFailure(error);
    retry.attempt++;clearTimeout(retry.timer);
    const retryIn=retry.transient?retryDelays[retry.attempt-1]:undefined;
    retry.timer=closed||retryIn===undefined?null:setTimeout(()=>{
      retry.timer=null;
      if(closed)return;
      try{runtime.retry_resource(key);}catch(error){report(error,item.request);return;}
      update(view);notifyChange();
    },retryIn);
    retry.timer?.unref?.();
    retries.set(key,retry);
    update(view);
    report(error,item.request,{attempt:retry.attempt,retryIn,transient:retry.transient,
      exhausted:retry.transient&&retryIn===undefined});
    notifyChange();
  }
  function forgetRetry(key) {
    const retry=retries.get(key);
    if(retry){clearTimeout(retry.timer);retries.delete(key);}
  }
  function clearRetries() {
    for(const {timer} of retries.values())clearTimeout(timer);
    retries.clear();
  }
  async function decode(item) {
    const {request,controller}=item;let owner=null,groundInserted=false,uploading=false;
    try {
      if(!ownsRequest(item))return;
      if(!runtime.begin_decode(request.key))return;
      if(request.kind==='page') {
        const text=new TextDecoder('utf-8',{fatal:true}).decode(item.compressed.page);
        // A deferred page drops this buffer and lets the planner retry after eviction.
        runtime.register_node_json(text);
      } else {
        const decoded={};
        for(const {role,payload} of request.payloads){
          decoded[role]=await transport.decodePayload(item.compressed[role],payload,controller.signal);
          if(!ownsRequest(item))return;
          controller.signal.throwIfAborted();
        }
        let metadataText=decoded.metadata?new TextDecoder('utf-8',{fatal:true}).decode(decoded.metadata):null;
        if(decoded.outlines){
          // One compact outline file; Rust rebuilds the packed chunk buffers.
          const chunk=new module.OutlineChunk(request.key,request.origin,decoded.outlines);
          try{
            decoded.mesh=chunk.take_vertices();decoded.indices=chunk.take_indices();
            decoded.instances=chunk.take_instances();metadataText=chunk.take_metadata();
          }finally{chunk.free();}
          decoded.outlines=null;
        }
        const metadata=metadataText?JSON.parse(metadataText):null;
        let groundBytes=0,terrain;
        const footprint=request.kind==='overview'&&!!decoded.mesh;
        if(request.kind==='overview') {
          const bytes=decoded.instances;
          if(footprint) {
            if(applyEstimatedBuildingHeights(metadata,decoded.mesh,bytes,isApartment))metadataText=JSON.stringify(metadata);
            owner=module.FootprintMesh.from_packed(decoded.mesh,new Uint32Array(decoded.indices.buffer,decoded.indices.byteOffset,decoded.indices.byteLength/4),metadataText,4*MIB);
          }else owner=new module.CpuInstancesV2(bytes,bytes.byteLength,bytes.byteLength/56,4*MIB);
          runtime.register_candidates_json(metadataText,bytes);
        } else {
          const bytes=decoded.vertices??decoded.mesh;
          if(request.kind==='terrain'){
            const values=new Float32Array(decoded.ground.buffer,decoded.ground.byteOffset,decoded.ground.byteLength/4);
            if(bytes){
              if(!decoded.indices||decoded.indices.byteLength%4)throw new Error('지형 인덱스 용량이 유효하지 않습니다.');
              const indices=new Uint32Array(decoded.indices.buffer,decoded.indices.byteOffset,decoded.indices.byteLength/4);
              owner=module.CpuMesh.from_indexed_surface(bytes,bytes.byteLength,bytes.byteLength/28,4*MIB,new Uint32Array(),indices,129*129,request.origin[2]);
            }else{
              owner=module.CpuMesh.from_terrain_grid(values,decoded.validity,request.origin[2],
                request.bounds[2]-request.bounds[0],request.work,request.gpuBytes);
            }
            groundBytes=atlas.insert(request.key,values,decoded.validity,request.origin[0],request.origin[2],request.bounds[2]-request.bounds[0]);
            groundInserted=true;
            if(footprints)runtime.register_ground(request.key,request.origin,request.bounds,values,decoded.validity);
            const checksums=request.payloads.filter(({role})=>role==='ground'||role==='validity')
              .map(({payload})=>payload.uncompressedSha256);
            const signature=checksums.length===2&&checksums.every(Boolean)?checksums.join(':'):undefined;
            terrain={key:request.key,bounds:request.bounds,heights:values,validity:decoded.validity,signature};
            // The runtime reserves this browser-owned grid from the payload lengths.
            groundBytes+=values.byteLength+decoded.validity.byteLength;
          }else owner=importMesh(module,bytes,decoded.indices,metadata,{byteLength:bytes.byteLength,vertexCount:bytes.byteLength/28});
        }
        const ownerBytes=owner.cpu_bytes(),metadataBytes=decoded.metadata?.byteLength??0;
        // Native candidate strings/catalogs are charged separately by Rust.
        const resource={key:request.key,kind:request.kind,gpuId:nextId[request.kind]++,origin:request.origin,bounds:request.bounds,owner,metadata,terrain,footprint,layerResource:null,
          ownerBytes,cpuBytes:ownerBytes+groundBytes+metadataBytes*2,
          gpuBytes:request.gpuBytes,maxInstanceBytes:decoded.instances?.byteLength??0,
          maxVertexBytes:decoded.mesh?.byteLength??0,maxIndexBytes:decoded.indices?.byteLength??0,
          minHeights:request.kind==='overview'&&!footprint?new Float64Array(metadata.buildings.map(b=>b.minHeight??0)):null,
          roofHeights:request.kind==='overview'&&!footprint?new Float64Array(metadata.buildings.map(b=>b.renderHeight)):null,
          admitted:null,visibleCount:0,screenCount:0,screenRoofCount:0,installedRenderer:null};
        resource.cpuBytes+=(resource.minHeights?.byteLength??0)+(resource.roofHeights?.byteLength??0);
        // Only the source mesh stays resident. The anchored mesh drawn from it
        // is freed after upload; the runtime charges one shared slot for it.
        if(footprint){
          resource.footprintDetails=footprintDetails(metadata.buildings);
          resource.metadata=null;
          resource.cpuBytes=ownerBytes+resource.footprintDetails.bytes;
        }
        // An upload can fail with the device; that heals with recovery.
        uploading=request.kind!=='overview'&&!!renderer;
        markReady(resource);uploading=false;
        if(terrain)terrainCacheRevision++;
        resources.set(request.key,resource);owner=null;
      }
      pending.delete(request.key);item.compressed=null;
      forgetRetry(request.key);
      updateAfterIo(true);
    }catch(error){
      // A rejected await may resume after disposal or eviction. Its local owner
      // still belongs here, but runtime/atlas may already be freed or replaced.
      if(owner)owner.free();
      if(!ownsRequest(item))return;
      if(groundInserted)atlas.remove(request.key);
      runtime.unregister_candidates(request.key);fail(item,error,uploading);
    }finally{item.queued=false;}
  }
  function clearOverview(resource) {
    resource.layerResource=null;
    resource.admitted=null;
    resource.visibleCount=0;
    resource.shownIds=null;
    resource.countedChunk=null;
    resource.screenCount=0;
    resource.screenRoofCount=0;
  }
  // Shapes kept beside the screen stay drawn; the status counts on-screen ones.
  function countOnScreen(resource,chunk) {
    if(resource.countedChunk===chunk)return;
    let shown=0,roof=0;
    chunk.indices.forEach((index,i)=>{
      if(chunk.onScreen&&!chunk.onScreen[i])return;
      if(resource.shownIds&&!resource.shownIds.has(resource.footprintDetails.ids[index]))return;
      shown++;if(chunk.roofOnly?.[i])roof++;
    });
    resource.screenCount=shown;resource.screenRoofCount=roof;resource.countedChunk=chunk;
  }
  function applyOverview(resource,chunk,ground,opacity,inPlan) {
    const indices=inPlan&&chunk?.indices;
    if(!indices?.length) {
      if(resource.installedRenderer===renderer)layerVisibility(resource,false);
      // A resident chunk can briefly leave the screen during a pan. Keep its
      // admission and revalidate it below on re-entry.
      if(resource.admitted&&(!inPlan||!resource.footprint))clearOverview(resource);
      resource.countedChunk=null;resource.screenCount=0;resource.screenRoofCount=0;
      return;
    }
    const roofOnly=chunk.roofOnly;
    const previous=resource.admitted;
    // Current footprint descriptors bound the complete polygons. Legacy
    // instance boxes may extend beyond their containing tile descriptor.
    const changedGround=previous?.groundVersion!==ground.version&&
      (previous?.groundVersion!==ground.previousVersion||!ground.enabled||
        ground.previousVersion==='flat'||!resource.footprint||
        ground.changedBounds.some(bounds=>touchesGround(resource.bounds,bounds)));
    if(!previous||changedGround||!sameList(previous.indices,indices)||!sameList(previous.roofOnly,roofOnly)){
      clearOverview(resource);
      const installed=resource.installedRenderer===renderer;
      let compact=null;
      try {
        const selectedIndices=new Uint32Array(indices);
        compact=resource.footprint?
          atlas.anchor_footprints(resource.owner,selectedIndices,new Uint8Array(roofOnly??indices.length),resource.origin[0],resource.origin[2]):
          atlas.anchor_selected(resource.owner,selectedIndices,resource.minHeights,resource.roofHeights,resource.origin[0],resource.origin[2]);
        if(resource.footprint){
          renderer.update_cpu_footprints(resource.gpuId,compact,opacity,resource.maxVertexBytes,resource.maxIndexBytes);
          const shown=compact.feature_ids();
          resource.visibleCount=shown.length;
          resource.shownIds=new Set(shown);
          // Keep only the uploaded mesh's identity; a click rebuilds the mesh.
          resource.layerResource=compact.layer_resource();
        }else{
          renderer.update_cpu_instances_v2(resource.gpuId,compact,opacity,resource.maxInstanceBytes);
          resource.visibleCount=compact.count();
        }
        resource.installedRenderer=resource.visibleCount?renderer:null;
        resource.layerOpacity=opacity;
        if(resource.visibleCount&&!installed){
          resource.layerVisible=undefined;
          renderer.set_layer_origin(resource.gpuId,resource.origin[0],resource.origin[2]);
          renderer.set_layer_group(resource.gpuId,0);
          if(resource.footprint)syncLayerSelection(resource,true);
        }
        resource.admitted={indices,roofOnly,groundVersion:ground.version};
      }catch(error){
        // Drop the failed replacement and its picking owner together.
        removeLayer(renderer,resource.gpuId);
        resource.installedRenderer=null;
        clearOverview(resource);
        throw error;
      }finally{compact?.free();}
    }else previous.groundVersion=ground.version;
    if(resource.visibleCount)countOnScreen(resource,chunk);
    if(resource.visibleCount){
      layerVisibility(resource,true);
      layerOpacity(resource,opacity);
    }
  }
  function applyFrame(plan,currentView) {
    const ground=currentView.ground??true,buildings=currentView.buildings??true;
    if(terrainEnabled!==ground){
      atlas.set_terrain_enabled(ground);
      terrainEnabled=ground;
    }
    if(!sameList(renderKeys,plan.renderResources)){
      renderKeys=plan.renderResources;
      visibleKeys=new Set(renderKeys);
    }
    const visibleTerrain=ground?renderKeys.flatMap(key=>resources.get(key)?.terrain??[]):EMPTY;
    let changedBounds=EMPTY;
    if(!sameList(visibleTerrain,terrainTiles)){
      atlas.set_active(visibleTerrain.map(tile=>tile.key));
      changedBounds=changedGroundBounds(terrainTiles,visibleTerrain);
      terrainTiles=visibleTerrain;
    }
    const anchoring={enabled:ground,version:ground?atlas.generation():'flat',previousVersion:terrainAnchorVersion,changedBounds};
    // A chunk skipped by a failed frame catches up on the next one. A chunk
    // that observed the last frame only needs to inspect its own surroundings.
    terrainAnchorVersion=anchoring.version;
    // I/O notifications can reuse admission if camera, visible resources,
    // terrain settings, building visibility and selection stayed the same.
    const signature=JSON.stringify([currentView.bounds,currentView.zoom,currentView.matrix,
      currentView.width,currentView.height,buildings,anchoring.version,plan.baseWork,renderKeys,selection()]);
    const reused=signature===admissionSignature&&lastAdmission;
    const admission=reused?lastAdmission:JSON.parse(runtime.admit_overview_json(JSON.stringify(currentView),plan.baseWork));
    const chunks=reused?admittedChunks:new Map(admission.chunks.map(chunk=>[chunk.key,chunk]));
    const buildingOpacity=opacityFor('overview',currentView);
    for(const resource of resources.values()) {
      const visible=visibleKeys.has(resource.key);
      if(resource.kind==='overview') {
        applyOverview(resource,chunks.get(resource.key),anchoring,buildingOpacity,visible&&buildings);
        continue;
      }
      if(resource.installedRenderer!==renderer)continue;
      const isTerrain=resource.kind==='terrain';
      const show=Boolean(visible&&(isTerrain?ground:resource.kind==='subway'?currentView.subway:buildings));
      layerVisibility(resource,show);
      layerOpacity(resource,opacityFor(resource.kind,currentView));
      if(isTerrain){
        const occluder=show&&buildings;
        if(resource.layerOccluder!==occluder){
          renderer.set_layer_occluder(resource.gpuId,occluder);
          resource.layerOccluder=occluder;
        }
        const slope=currentView.slope??false;
        if(resource.layerSlope!==slope){
          renderer.set_layer_surface_style(resource.gpuId,resource.owner.index_count(),slope);
          resource.layerSlope=slope;
        }
      }
    }
    lastAdmission=admission;
    admittedChunks=chunks;
    admissionSignature=signature;
  }
  function scheduleTransfers(plan) {
    // Native planning already marks these transfers requested. Hand them to
    // the browser before frame application, which can fail on a lost device.
    for(const request of plan.requests)if(!pending.has(request.key)) {
      const item={request,controller:new AbortController(),compressed:null,queued:false};
      pending.set(request.key,item);
      void download(item);
    }
    for(const key of plan.decodeReady) {
      const item=pending.get(key);
      if(item?.compressed&&!item.queued){item.queued=true;void decoder.run(()=>decode(item)).catch(error=>fail(item,error));}
    }
  }
  function update(currentView) {
    if(closed||!currentView)return;
    view=currentView;
    if(!renderer)return;
    if(pumping){again=true;return;}
    pumping=true;const started=performance.now();
    try {
      do {
        again=false;
        const frameView=view;
        const plan=JSON.parse(runtime.plan_view_json(JSON.stringify(frameView)));
        for(const key of plan.evictions) {
          const item=pending.get(key);
          if(item){pending.delete(key);item.controller.abort();item.compressed=null;}
          // A tile left behind starts over when it is wanted again.
          forgetRetry(key);
          const resource=resources.get(key);
          if(resource){release(resource);resources.delete(key);}
          // Reserved siblings can own budget before a browser request exists.
          // Every native eviction must release that reservation, even when
          // neither browser map has an owner yet.
          runtime.evict_resource(key);
          again=true;
        }
        scheduleTransfers(plan);
        applyFrame(plan,frameView);lastPlan=plan;
        for(const key of plan.decodeReady) {
          const existing=resources.get(key);
          if(existing){markReady(existing);again=true;}
        }
      }while(again&&!closed);
    }catch(error){report(error);}
    finally{pumping=false;metrics?.stream?.(performance.now()-started);}
  }
  return {
    update,
    install(next){
      if(closed)return;
      renderer=next;admissionSignature=null;runtime.gpu_reset();
      // A new device heals failures that may have come from the old one, even
      // when their automatic retries are used up. Data errors stay failed.
      for(const [key,retry] of retries)if(retry.transient){forgetRetry(key);runtime.retry_resource(key);}
      for(const resource of resources.values()){
        if(resource.kind==='overview')clearOverview(resource);
        resource.installedRenderer=null;
      }
      update(view);
    },
    forget(old){if(renderer===old)renderer=null;},
    retry(){
      if(closed)return;
      for(const [key,item] of pending){
        if(item.downloaded)continue;
        pending.delete(key);
        item.controller.abort();
        item.compressed=null;
        runtime.cancel_resource(key);
      }
      clearRetries();runtime.retry_failed();
      update(view);
    },
    syncSelection(){
      if(closed)return;
      selection();
      try {
        if(renderer)for(const resource of resources.values()){
          if((resource.kind==='detail'||resource.footprint)&&resource.installedRenderer===renderer)
            syncLayerSelection(resource);
        }
        update(view);
      }catch(error){
        // Canonical selection already changed. Let device recovery rebuild
        // the flags and let the caller redraw its list from that selection.
        report(error);
      }finally{
        if(!closed)onChange();
      }
    },
    pick(x,y,width,height){
      const hits=[];if(!renderer||!lastPlan)return hits;
      for(const key of lastPlan.renderResources){
        const r=resources.get(key);
        if(!r?.layerVisible||r.installedRenderer!==renderer||!(r.kind==='detail'||r.footprint&&r.layerResource))continue;
        let mesh=r.owner,rebuilt=null,pairs;
        if(r.footprint){
          // The drawn mesh was freed after upload. Rebuild it, one chunk at a
          // time, from the inputs it was drawn with. Until the next frame
          // re-anchors it, a chunk whose ground changed cannot be picked.
          const {indices,roofOnly,groundVersion}=r.admitted,generation=groundVersion==='flat'?-1:groundVersion;
          if(generation!==atlas.anchor_generation()||!renderer.layer_may_pick(r.gpuId,x,y,width,height))continue;
          rebuilt=mesh=atlas.reanchor_footprints(r.owner,new Uint32Array(indices),new Uint8Array(roofOnly??indices.length),
            r.origin[0],r.origin[2],generation,r.layerResource);
        }
        try{pairs=renderer.pick_layer_cpu(r.gpuId,mesh,x,y,width,height);}finally{rebuilt?.free();}
        if(!pairs.length)continue;
        const byId=r.footprintDetails?null:new Map(r.metadata.buildings.map(building=>[building.id,building]));
        for(let i=0;i<pairs.length;i+=2){
          const index=r.footprintDetails?.ids.indexOf(pairs[i]);
          const building=byId?byId.get(pairs[i]):index>=0?r.footprintDetails.get(index):null;
          if(building)hits.push({building,depth:pairs[i+1]});
        }
      }
      if(!hits.length)return hits;
      let terrainDepth=Infinity;
      for(const resource of resources.values()){
        if(resource.kind!=='terrain'||resource.installedRenderer!==renderer)continue;
        // The renderer checks what was actually presented. A newly planned
        // terrain tile has no occlusion effect until its first drawn frame.
        const depth=renderer.pick_occluder_depth(resource.gpuId,resource.owner,x,y,width,height);
        if(Number.isFinite(depth))terrainDepth=Math.min(terrainDepth,depth);
      }
      hits.sort((a,b)=>a.depth-b.depth);
      const nearest=new Map();
      for(const {building,depth} of hits){
        if(depth>terrainDepth+PICK_DEPTH_MARGIN)break;
        if(!nearest.has(building.globalId))nearest.set(building.globalId,building);
      }
      return [...nearest.values()];
    },
    get hasPlan(){return lastPlan!==null;},
    get terrainTiles(){return terrainTiles;},
    get terrainCacheRevision(){return terrainCacheRevision;},
    residentTerrain(key){return resources.get('terrain:'+key)?.terrain;},
    get stats(){
      let footprintCpuOwnedBytes=0,overviewCount=0,detailCount=0;
      for(const resource of resources.values())if(resource.footprint)
        footprintCpuOwnedBytes+=resource.ownerBytes;
      const legacyDetails=new Set();
      for(const key of lastPlan?.renderResources??EMPTY){
        const resource=resources.get(key);
        if(!resource?.layerVisible)continue;
        if(resource?.kind==='overview'){
          overviewCount+=resource.footprint?resource.screenRoofCount:resource.screenCount;
          if(resource.footprint)detailCount+=resource.screenCount-resource.screenRoofCount;
        }
        else if(resource?.kind==='detail')for(const building of resource.metadata.buildings)legacyDetails.add(building.globalId);
      }
      let retrying=0;for(const {timer} of retries.values())if(timer)retrying++;
      return {plan:lastPlan,admission:lastAdmission,pending:pending.size,retrying,resourceCount:resources.size,
        footprintCpuOwnedBytes,overviewCount,detailCount:detailCount+legacyDetails.size};
    },
    dispose(){if(closed)return;closed=true;clearRetries();decoder.close();for(const item of pending.values()){item.controller.abort();item.compressed=null;}pending.clear();for(const resource of resources.values())try{release(resource);}catch{}resources.clear();terrainTiles=EMPTY;renderer=null;}
  };
}

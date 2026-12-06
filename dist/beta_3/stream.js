import {MIB,fetchPageBytes,fetchCompressed,decodePayload,verifyPageBytes,createSerialDecoder,importMesh} from './resources.js?v=stream-validation';
import {applyEstimatedBuildingHeights} from './estimated-buildings.js?v=building-estimates';
// The native runtime makes coverage, LOD, admission and budget decisions. This
// bridge owns asynchronous browser requests and the corresponding WASM handles.
export const DEFAULT_TERRAIN_OPACITY=.78;
const NO_TERRAIN=Object.freeze([]);
export function createNationalStream({module,runtime,atlas,base,onChange=()=>{},onError=()=>{},metrics,footprints=false,isApartment,
  transport={fetchPageBytes,fetchCompressed,decodePayload}}) {
  const resources=new Map(),pending=new Map(),decoder=createSerialDecoder();
  const nextId={terrain:100,overview:1000000,detail:2000000,subway:3000000};
  let renderer=null,closed=false,view=null,lastPlan=null,lastAdmission=null,admissionSignature=null,pumping=false,again=false;
  let terrainTiles=NO_TERRAIN;
  let ioUpdateQueued=false,ioChangePending=false;
  const ownsRequest=item=>!closed&&pending.get(item.request.key)===item;
  const selected=()=>new Set(JSON.parse(runtime.selection_json()));
  function removeLayer(target,id) {
    try{target?.remove_layer(id);}catch{}
  }
  function release(resource) {
    if(resource.installedRenderer===renderer)removeLayer(renderer,resource.gpuId);
    try{atlas.remove(resource.key);}finally{
      try{resource.compact?.free();}finally{try{resource.owner.free();}finally{runtime.unregister_candidates(resource.key);}}
    }
  }
  function flags(resource) {const ids=selected();return new Uint32Array((resource.metadata?.buildings??[]).filter(b=>ids.has(b.globalId)).map(b=>b.id));}
  function markReady(resource) {
    if(resource.kind==='overview'){
      resource.admissionKey=null;
      runtime.mark_resource_ready(resource.key,resource.cpuBytes,resource.gpuBytes);
      return;
    }
    const target=renderer;
    try {
      if(target){
        const opacity=resource.kind==='terrain'?view?.groundOpacity??DEFAULT_TERRAIN_OPACITY:resource.kind==='subway'?view?.subwayOpacity??1:view?.buildingOpacity??.92;
        target.upload_cpu_layer(resource.gpuId,resource.owner,opacity,resource.kind==='subway');
        target.set_layer_origin(resource.gpuId,resource.origin[0],resource.origin[2]);
        target.set_layer_group(resource.gpuId,resource.kind==='subway'?20:0);
        target.set_layer_visible(resource.gpuId,false);
        if(resource.kind==='detail')target.set_layer_selected_features(resource.gpuId,flags(resource));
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
      } catch(error){onError(error);}
    });
  }
  async function download(item) {
    const {request,controller}=item;
    try {
      if(request.kind==='page') {
        const d=request.payloads[0].payload;
        const bytes=await transport.fetchPageBytes(base,d.url,controller.signal,Math.min(4*MIB,d.byteLength));
        if(!ownsRequest(item))return;
        await verifyPageBytes(bytes,d.byteLength,d.sha256,controller.signal);
        if(!ownsRequest(item))return;
        item.compressed={page:bytes};metrics?.transfer(bytes.byteLength);
      } else {
        item.compressed={};
        // Each bundle is one reserved runtime request; sequential payloads keep
        // four bundles from opening more than four network transfers at once.
        for(const {role,payload} of request.payloads){
          const bytes=await transport.fetchCompressed(base,payload,controller.signal);
          if(!ownsRequest(item))return;
          item.compressed[role]=bytes;metrics?.transfer(payload.compressedByteLength);
        }
      }
      if(!ownsRequest(item))return;
      item.downloaded=true;
      runtime.mark_downloaded(request.key);updateAfterIo();
    }catch(error){fail(item,error);}
  }
  function fail(item,error) {
    if(!ownsRequest(item))return;
    pending.delete(item.request.key);item.controller.abort();item.compressed=null;
    try{runtime.mark_resource_failed(item.request.key,String(error?.message??error));}catch{}
    update(view);onError(error,item.request);if(!closed)onChange();
  }
  async function decode(item) {
    const {request,controller}=item;let owner=null,groundInserted=false;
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
          const vertexCount=bytes.byteLength/28;
          if(request.kind==='terrain'){
            if(!decoded.indices||decoded.indices.byteLength%4)throw new Error('지형 인덱스 용량이 유효하지 않습니다.');
            const indices=new Uint32Array(decoded.indices.buffer,decoded.indices.byteOffset,decoded.indices.byteLength/4);
            owner=module.CpuMesh.from_indexed_surface(bytes,bytes.byteLength,vertexCount,4*MIB,new Uint32Array(),indices,129*129,request.origin[2]);
            const values=new Float32Array(decoded.ground.buffer,decoded.ground.byteOffset,decoded.ground.byteLength/4);
            groundBytes=atlas.insert(request.key,values,decoded.validity,request.origin[0],request.origin[2],request.bounds[2]-request.bounds[0]);
            groundInserted=true;
            if(footprints)runtime.register_ground(request.key,request.origin,request.bounds,values,decoded.validity);
            terrain={key:request.key,bounds:request.bounds,heights:values,validity:decoded.validity};
            // The runtime reserves this browser-owned grid from the payload lengths.
            groundBytes+=values.byteLength+decoded.validity.byteLength;
          }else owner=importMesh(module,bytes,decoded.indices,metadata,{byteLength:bytes.byteLength,vertexCount});
        }
        const resource={key:request.key,kind:request.kind,gpuId:nextId[request.kind]++,origin:request.origin,bounds:request.bounds,owner,metadata,terrain,footprint,compact:null,
          // Native candidate strings/catalogs are charged separately by Rust.
          cpuBytes:owner.cpu_bytes()+groundBytes+(decoded.metadata?.byteLength??0)*2,
          gpuBytes:request.gpuBytes,work:request.work,maxInstanceBytes:decoded.instances?.byteLength??0,
          maxVertexBytes:decoded.mesh?.byteLength??0,maxIndexBytes:decoded.indices?.byteLength??0,
          minHeights:request.kind==='overview'&&!footprint?new Float64Array(metadata.buildings.map(b=>b.minHeight??0)):null,
          roofHeights:request.kind==='overview'&&!footprint?new Float64Array(metadata.buildings.map(b=>b.renderHeight)):null,
          admissionKey:null,visibleCount:0,roofCount:0,installedRenderer:null};
        resource.cpuBytes+=(resource.minHeights?.byteLength??0)+(resource.roofHeights?.byteLength??0);
        // Source + worst-case compact picking mesh stay resident. One shared
        // workspace in the manifest covers serial anchor scratch, rather than
        // reserving that temporary peak again for every cached chunk.
        if(footprint)resource.cpuBytes=owner.cpu_bytes()+owner.byte_length()+(decoded.metadata?.byteLength??0)*3+metadata.buildings.length*512;
        markReady(resource);
        resources.set(request.key,resource);owner=null;
      }
      pending.delete(request.key);item.compressed=null;updateAfterIo(true);
    }catch(error){
      // A rejected await may resume after disposal or eviction. Its local owner
      // still belongs here, but runtime/atlas may already be freed or replaced.
      if(owner)owner.free();
      if(!ownsRequest(item))return;
      if(groundInserted)atlas.remove(request.key);
      runtime.unregister_candidates(request.key);fail(item,error);
    }finally{item.queued=false;}
  }
  function applyFrame(plan,currentView) {
    const keys=new Set(plan.renderResources);
    const terrainEnabled=currentView.ground??true;
    atlas.set_terrain_enabled(terrainEnabled);
    const visibleTerrain=terrainEnabled?plan.renderResources.flatMap(key=>resources.get(key)?.terrain??[]):NO_TERRAIN;
    atlas.set_active(visibleTerrain.map(tile=>tile.key));
    if(visibleTerrain.length!==terrainTiles.length||visibleTerrain.some((tile,i)=>tile!==terrainTiles[i]))terrainTiles=visibleTerrain;
    // Download/decode callbacks can change request state without changing the
    // actual frame. Reuse the native admission until projection or submitted
    // resource coverage or selection changes. Opacity alone reuses admission.
    const signature=JSON.stringify([currentView.bounds,currentView.zoom,currentView.matrix,
      currentView.width,currentView.height,currentView.buildings,terrainEnabled,plan.baseWork,plan.renderResources,runtime.selection_json()]);
    const admission=signature===admissionSignature&&lastAdmission?lastAdmission:
      JSON.parse(runtime.admit_overview_json(JSON.stringify(currentView),plan.baseWork));
    const byChunk=new Map(admission.chunks.map(chunk=>[chunk.key,chunk]));
    const groundVersion=terrainEnabled?atlas.generation():'flat';
    for(const resource of resources.values()) {
      const visible=keys.has(resource.key);
      if(resource.kind==='overview') {
        const indices=byChunk.get(resource.key)?.indices??[];
        if(!visible||!indices.length) {
          if(resource.installedRenderer===renderer)renderer.set_layer_visible(resource.gpuId,false);
          resource.visibleCount=0;resource.roofCount=0;resource.admissionKey='empty';
          continue;
        }
        const roofOnly=byChunk.get(resource.key)?.roofOnly??indices.map(()=>false);
        const admissionKey=groundVersion+':'+indices.join(',')+':'+roofOnly.map(Number).join('');
        if(resource.admissionKey!==admissionKey) {
          resource.compact?.free();resource.compact=null;
          resource.visibleCount=0;resource.roofCount=0;resource.admissionKey=null;
          let compact=null;
          try {
            compact=resource.footprint?
              atlas.anchor_footprints(resource.owner,new Uint32Array(indices),new Uint8Array(roofOnly.map(Number)),resource.origin[0],resource.origin[2]):
              atlas.anchor_selected(resource.owner,new Uint32Array(indices),resource.minHeights,resource.roofHeights,resource.origin[0],resource.origin[2]);
            if(resource.footprint){
              renderer.update_cpu_footprints(resource.gpuId,compact,currentView.buildingOpacity??.92,resource.maxVertexBytes,resource.maxIndexBytes);
              const shown=new Set(compact.feature_ids());
              resource.visibleCount=shown.size;
              resource.roofCount=indices.reduce((n,index,i)=>n+(roofOnly[i]&&shown.has(resource.metadata.buildings[index].id)?1:0),0);
              resource.compact=compact;
            }else{
              renderer.update_cpu_instances_v2(resource.gpuId,compact,currentView.buildingOpacity??.92,resource.maxInstanceBytes);
              resource.visibleCount=compact.count();
            }
            resource.installedRenderer=resource.visibleCount?renderer:null;
            if(resource.visibleCount){renderer.set_layer_origin(resource.gpuId,resource.origin[0],resource.origin[2]);renderer.set_layer_group(resource.gpuId,0);if(resource.footprint)renderer.set_layer_selected_features(resource.gpuId,flags(resource));}
            resource.admissionKey=admissionKey;
          }catch(error){
            // Do not retain a visible GPU layer with a freed picking owner.
            // Drop the failed replacement instead of doubling cached meshes.
            removeLayer(renderer,resource.gpuId);
            resource.installedRenderer=null;resource.visibleCount=0;resource.roofCount=0;resource.compact=null;
            throw error;
          }finally{if(compact&&resource.compact!==compact)compact.free();}
        }
        if(resource.visibleCount){renderer.set_layer_visible(resource.gpuId,visible&&currentView.buildings);renderer.set_layer_opacity(resource.gpuId,currentView.buildingOpacity??.92);}
      } else {
        if(resource.installedRenderer!==renderer)continue;
        renderer.set_layer_visible(resource.gpuId,visible&&(resource.kind==='terrain'?terrainEnabled:resource.kind==='subway'?currentView.subway:currentView.buildings));
        renderer.set_layer_opacity(resource.gpuId,resource.kind==='terrain'?currentView.groundOpacity??DEFAULT_TERRAIN_OPACITY:resource.kind==='subway'?currentView.subwayOpacity??1:currentView.buildingOpacity??.92);
        if(resource.kind==='terrain'){renderer.set_layer_occluder(resource.gpuId,visible&&terrainEnabled&&currentView.buildings);renderer.set_layer_surface_style(resource.gpuId,resource.owner.index_count(),currentView.slope??false);}
      }
    }
    admissionSignature=signature;lastAdmission=admission;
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
    }catch(error){onError(error);}
    finally{pumping=false;metrics?.stream?.(performance.now()-started);}
  }
  return {
    update,
    install(next){if(closed)return;renderer=next;admissionSignature=null;runtime.gpu_reset();for(const resource of resources.values()){resource.admissionKey=null;resource.visibleCount=0;}update(view);},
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
      runtime.retry_failed();
      update(view);
    },
    syncSelection(){for(const resource of resources.values())if((resource.kind==='detail'||resource.footprint)&&resource.installedRenderer===renderer)renderer?.set_layer_selected_features(resource.gpuId,flags(resource));update(view);onChange();},
    pick(x,y,width,height){
      const hits=[];if(!renderer||!lastPlan)return hits;
      for(const key of lastPlan.renderResources){const r=resources.get(key);if((r?.kind!=='detail'&&!r?.footprint)||r.installedRenderer!==renderer||r.footprint&&(!r.visibleCount||!r.compact))continue;
        const pairs=renderer.pick_layer_cpu(r.gpuId,r.compact??r.owner,x,y,width,height);
        if(!pairs.length)continue;
        const byId=new Map(r.metadata.buildings.map(building=>[building.id,building]));
        for(let i=0;i<pairs.length;i+=2){
          const building=byId.get(pairs[i]);
          if(building)hits.push({building,depth:pairs[i+1]});
        }
      }
      hits.sort((a,b)=>a.depth-b.depth);return [...new Map(hits.map(h=>[h.building.globalId,h.building])).values()];
    },
    get hasPlan(){return lastPlan!==null;},
    get terrainTiles(){return terrainTiles;},
    get stats(){return {plan:lastPlan,admission:lastAdmission,pending:pending.size,resourceCount:resources.size,
      footprintCpuOwnedBytes:Array.from(resources.values()).reduce((n,r)=>n+(r.footprint?r.owner.cpu_bytes()+(r.compact?.cpu_bytes()??0):0),0),
      overviewCount:Array.from(resources.values()).reduce((n,r)=>n+(lastPlan?.renderResources.includes(r.key)?r.footprint?r.roofCount:r.visibleCount:0),0),
      detailCount:Array.from(new Set(lastPlan?.renderResources.flatMap(key=>resources.get(key)?.kind==='detail'?resources.get(key).metadata.buildings.map(b=>b.globalId):[])??[])).length+
        Array.from(resources.values()).reduce((n,r)=>n+(lastPlan?.renderResources.includes(r.key)&&r.footprint?r.visibleCount-r.roofCount:0),0)};},
    dispose(){if(closed)return;closed=true;decoder.close();for(const item of pending.values()){item.controller.abort();item.compressed=null;}pending.clear();for(const resource of resources.values())try{release(resource);}catch{}resources.clear();terrainTiles=NO_TERRAIN;renderer=null;}
  };
}

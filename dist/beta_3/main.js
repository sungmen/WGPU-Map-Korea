import {deployment} from './deployment.js?v=gunpo-light';
import * as maplibre from '../vendor/maplibre-gl.mjs';
import {skyAt} from '../sky.js';
import {QUALITY_PRESETS,qualityDimensions} from '../quality.js';
import {createRendererLifecycle} from '../renderer-lifecycle.js';
import {createNationalStream,DEFAULT_TERRAIN_OPACITY} from './stream.js?v=cache-keep';
import {fetchPage,loadApartmentIds} from './resources.js?v=retry-limits';
import {createNationalMetrics} from './performance.js';
import {createFrameCamera,createPlanScheduler} from './camera-frame.js?v=rest-plan';
import {connectNationalStartup,createReadyFrameHandler,disposeNationalDataset,prepareNationalDataset} from './startup.js?v=gis-osm';
import {createMapControlSync,mapLayerIds,syncTerrainLegends} from './control-sync.js?v=terrain-elevation';
import {connectPlaceSearch,createPlaceSearch} from './place-search.js?v=search-labels';
import {MAP_VIEW_LIMITS,createMapClickMode,inMapBounds,makeViewLink,readViewLink} from './map-view-link.js';
import {buildingDetails,createDetailList} from './feature-details.js?v=registered-height';
import {connectMeasurement} from './measurement.js?v=urban-terrain';
import {createMetroNetworkLoader} from './metro-network.js';
import {connectDirections,routingBase} from './directions.js?v=cancel-stale';
import {connectFavorites} from './favorites.js';
import {installMetroOverlay} from './metro-overlay.js?v=map-tools';
import {WebGpuUnsupportedError,detectWebGpu,isWebGpuUnsupported} from './webgpu-support.js';
const $=s=>document.querySelector(s),scope=new AbortController(),listen=(target,type,fn)=>target.addEventListener(type,fn,{signal:scope.signal});
const PLACES={
  korea:{center:[127.6,35.95],zoom:7.2,pitch:40,bearing:0},
  seoul:{center:[126.978,37.5665],zoom:15.5,pitch:60,bearing:-20},
  local:{center:[126.97797,37.56630],zoom:15.7,pitch:40,bearing:-20},
  busan:{center:[129.0756,35.1796],zoom:15.4,pitch:60,bearing:-20},
  daejeon:{center:[127.3845,36.3504],zoom:15.3,pitch:60,bearing:-20},
  gwangju:{center:[126.8526,35.1595],zoom:15.3,pitch:60,bearing:-20},
  jeju:{center:[126.5312,33.4996],zoom:14.8,pitch:60,bearing:-20},
  ulleung:{center:[130.9028,37.4845],zoom:14,pitch:60,bearing:-20},
  dokdo:{center:[131.867,37.242],zoom:15,pitch:60,bearing:-20},
  baengnyeong:{center:[124.718,37.966],zoom:14,pitch:60,bearing:-20}
};
const params=new URLSearchParams(location.search),requestedDataset=params.get('dataset')??deployment.defaultDataset;
const requestedPlace=params.get('place'),initialPlace=Object.hasOwn(PLACES,requestedPlace)?requestedPlace:'korea';
const sharedView=readViewLink(params),mapClickMode=createMapClickMode();
const dataset=/^[a-zA-Z0-9_-]{1,80}$/.test(requestedDataset)?requestedDataset:deployment.defaultDataset;
const base=new URL(dataset+'/',new URL(deployment.dataBase,import.meta.url)).href,canvas=$('#overlays'),metrics=createNationalMetrics(),selectedInfo=new Map();
const opacity={ground:DEFAULT_TERRAIN_OPACITY,buildings:.92,subway:1};
const layerVisibility=Object.fromEntries(mapLayerIds.map(id=>[id,$('#'+id).checked]));
if(sharedView.layers){
  for(const id of ['ground','buildings'])layerVisibility[id]=$('#'+id).checked=sharedView.layers[id];
  $('#slope').checked=sharedView.layers.slope;
}
const subwayLayer=$('#subway-layer');
const layerToggle=$('#layers-toggle'),layerPanel=$('#layer-controls');
const placeToggle=$('#place-toggle'),regionPicker=$('#region-picker');
const placeButtons=[...regionPicker.querySelectorAll('[data-place]')];
let module,wasmReady,runtime,atlas,stream,renderer,manifest,loadPromise,loadController,dataError,quality='balanced',matrix=null,noticeTimer;
let closed=false,mapReady=false,candidates=[],renderMisses=0,background='normal',slope=$('#slope').checked;
syncTerrainLegends($,layerVisibility.ground,slope);
let coverageModule;
let terrainDrape,terrainDrapeLoad;
let selectionReturnFocus;
const renderSize={width:0,height:0,quality:null,renderer:null};
const viewTrace=[];
const camera=createFrameCamera();
const plans=createPlanScheduler({camera,isMoving:()=>map.isMoving(),plan:updateStreams,repaint:()=>map.triggerRepaint()});
const reduced=matchMedia('(prefers-reduced-motion: reduce)').matches;
const osmCredit='© <a href="https://www.openstreetmap.org/copyright">OpenStreetMap contributors</a>';
const noTerrainTiles=Object.freeze([]);
const sources={
  normal:{type:'raster',tiles:['https://tile.openstreetmap.org/{z}/{x}/{y}.png'],tileSize:256,maxzoom:19,attribution:osmCredit}
};
const satellite=deployment.satellite;
if(satellite?.tileUrl && satellite.attribution){
  sources.satellite={type:'raster',tiles:[satellite.tileUrl],tileSize:256,maxzoom:19,attribution:satellite.attribution};
}
$('#satellite').disabled=!sources.satellite;
$('#satellite').title=sources.satellite?'위성지도':'이 배포에서는 위성지도를 제공하지 않습니다.';
$('#background-controls').hidden=!sources.satellite;
const map=new maplibre.Map({
  container:'basemap',...(sharedView.camera??PLACES[initialPlace]),...MAP_VIEW_LIMITS,
  pixelRatio:Math.min(devicePixelRatio||1,2),renderWorldCopies:false,fadeDuration:0,attributionControl:false,
  style:{version:8,projection:{type:'mercator'},sky:skyAt(),sources,
    layers:Object.keys(sources).map(id=>({id,type:'raster',source:id,layout:{visibility:id==='normal'?'visible':'none'},paint:{'raster-fade-duration':0}}))}
});
// The fixed national zoom crops the mainland on a phone. Zoom out there until
// the mainland corners project inside the map; this uses the real pitched
// camera, so wide screens, where it already fits, keep the preset view.
const KOREA_MAINLAND=[[126.05,38.62],[129.6,38.62],[126.05,34.3],[129.6,34.3]];
function placeCamera(id){
  const place=PLACES[id];
  if(id!=='korea')return place;
  const previous={center:map.getCenter(),zoom:map.getZoom(),pitch:map.getPitch(),bearing:map.getBearing()};
  const {clientWidth:width,clientHeight:height}=map.getContainer();
  const fits=()=>KOREA_MAINLAND.every(corner=>{const {x,y}=map.project(corner);return x>=0&&x<=width&&y>=0&&y<=height-24;});
  let zoom=place.zoom;
  map.jumpTo(place);
  while(!fits()&&zoom>MAP_VIEW_LIMITS.minZoom){zoom=Math.max(MAP_VIEW_LIMITS.minZoom,zoom-.1);map.jumpTo({zoom});}
  map.jumpTo(previous);
  return {...place,zoom};
}
if(!sharedView.camera&&initialPlace==='korea')map.jumpTo(placeCamera('korea'));
map.addControl(new maplibre.ScaleControl({maxWidth:100,unit:'metric'}),'bottom-left');
map.addControl(new maplibre.AttributionControl({compact:false,customAttribution:osmCredit}),'bottom-right');
function syncTerrainDrape(){
  if(closed||!mapReady)return;
  const enabled=Boolean(layerVisibility.ground&&manifest);
  if(terrainDrape){
    terrainDrape.setEnabled(enabled,lifecycle.state==='failed'?null:stream?.terrainTiles??noTerrainTiles,stream?.terrainCacheRevision);
  }else if(enabled&&!terrainDrapeLoad){
    terrainDrapeLoad=import('./terrain-drape.js?v=stable-refresh').then(({createTerrainDrape})=>{
      if(closed)return;
      terrainDrape=createTerrainDrape({map,maplibre,base,dataset,getManifest:()=>manifest,
        getResidentTerrain:key=>stream?.residentTerrain(key),signal:scope.signal});
      syncTerrainDrape();
    }).catch(error=>{if(!closed)console.error('Korea terrain background:',error);})
      .finally(()=>{terrainDrapeLoad=null;});
  }
}
const coverageControls=$('#coverage-controls'),coveragePanelStatus=$('#coverage-panel-status');
listen(coverageControls,'change',()=>{
  if(coverageModule||!coverageControls.querySelector('input:checked'))return;
  coveragePanelStatus.textContent='3D 자료 범위를 준비하는 중';
  coverageModule=import('./coverage.js?v=stream-validation').then(({connectCoverage})=>{
    if(closed)return;
    connectCoverage({map,controls:coverageControls,legend:$('#coverage-legend'),status:$('#coverage-status'),
      panelStatus:coveragePanelStatus,key:$('#coverage-key'),retry:$('#coverage-retry'),base,dataset,
      getManifest:()=>manifest,isMapReady:()=>mapReady,signal:scope.signal});
  }).catch(error=>{
    if(closed)return;
    coveragePanelStatus.textContent='3D 범위 도구를 열지 못했습니다.';
    coverageModule=null;
    console.error('3D dataset coverage:',error);
  });
});
function notice(text){if(closed)return;clearTimeout(noticeTimer);$('#message').textContent=text;$('#message').hidden=false;noticeTimer=setTimeout(()=>{$('#message').hidden=true;},8000);}
function resize(){
  if(closed)return;
  const {width,height}=map.getCanvas();
  if(renderSize.width===width&&renderSize.height===height&&renderSize.quality===quality&&renderSize.renderer===renderer)return;
  const size=qualityDimensions(width,height,QUALITY_PRESETS[quality].scale,renderer?.max_texture_dimension()??8192);
  if(canvas.width!==size.width||canvas.height!==size.height){
    canvas.width=size.width;canvas.height=size.height;
    renderer?.resize(size.width,size.height);
  }
  Object.assign(renderSize,{width,height,quality,renderer});
}
async function ensureWasm(){
  module??=await import('../pkg/korea_map.js?v=exact-yield');
  wasmReady??=module.default({module_or_path:new URL('../pkg/korea_map_bg.wasm?v=exact-yield',import.meta.url)}).catch(error=>{wasmReady=null;throw error;});
  await wasmReady;scope.signal.throwIfAborted();return module;
}
function ready(){if(!renderer||lifecycle.state!=='ready')return false;if(renderer.is_device_lost()){void lifecycle.recover().catch(()=>{});return false;}return true;}
function view(){
  const frame=camera.current();if(!frame)return null;
  return {...frame,...layerVisibility,subway:!subwayLayer.hidden&&layerVisibility.subway,
    groundOpacity:opacity.ground,buildingOpacity:opacity.buildings,subwayOpacity:opacity.subway,slope};
}
function captureCamera(){
  if(!matrix||!module)return;
  const target=map.getCanvas(),width=target.clientWidth,height=target.clientHeight;
  if(!camera.needsCapture(matrix,width,height))return;
  const bounds=map.getBounds();
  const nw=module.mercator_from_lng_lat(bounds.getWest(),bounds.getNorth()),se=module.mercator_from_lng_lat(bounds.getEast(),bounds.getSouth());
  camera.capture({bounds:[nw[0],nw[1],se[0],se[1]],zoom:map.getZoom(),matrix,width,height});
}
function refreshStreamDisplay(){
  if(closed)return;
  syncTerrainDrape();updateStatus();map.triggerRepaint();
}
function updateStreams(){
  plans.cancel();
  if(closed||!ready()||!stream)return;
  const current=view();
  if(current){
    viewTrace.push(current);
    if(viewTrace.length>32)viewTrace.shift();
    stream.update(current);
    camera.markPlanned(current.cameraRevision);
  }
  refreshStreamDisplay();
}
function scheduleStreams(){if(!closed)plans.schedule();}
// The stream tries a request that failed for a passing reason (network,
// time limit, HTTP 408/429/5xx) again on its own, a few times. The quick
// retries of the first ~4 s stay quiet; a longer outage is announced once per
// resource. Missing or mismatched files, and used-up retries, need the
// manual retry in the display settings.
const QUIET_RETRIES=4;
function onStreamError(error,request,retry){
  if(closed||error?.name==='AbortError')return;
  const retrying=request&&retry?.retryIn!==undefined;
  (retrying&&retry.attempt<QUIET_RETRIES?console.warn:console.error)('Korea 3D',request?.key??'',error);
  if(renderer?.is_device_lost())void lifecycle.recover().catch(()=>{});
  else if(retrying){if(retry.attempt===QUIET_RETRIES)notice('일부 입체 자료를 아직 불러오지 못해 자동으로 다시 시도하고 있습니다.');}
  else if(retry?.exhausted)notice('일부 입체 자료를 자동으로 여러 번 다시 요청했지만 불러오지 못했습니다. 표시 설정의 "자료 다시 불러오기"로 다시 시도해 주세요.');
  else notice(request?'일부 입체 자료가 없거나 명세와 달라 불러오지 못했습니다. 표시 설정에서 다시 불러올 수 있습니다.':'입체 자료 처리에 문제가 있습니다. 표시 설정에서 다시 불러와 주세요.');
  updateStatus();
}
async function loadData(restart=false){
  if(loadPromise && !restart)return loadPromise;
  loadController?.abort();
  const controller=new AbortController();
  loadController=controller;
  const signal=AbortSignal.any([scope.signal,controller.signal]);
  dataError=null;
  loadPromise=(async()=>{
    // The manifest download does not need WASM, so both travel at once.
    const page=fetchPage(base,'manifest.json',signal,256*1024);
    page.catch(()=>{});
    await ensureWasm();signal.throwIfAborted();
    const {value:next}=await page;signal.throwIfAborted();
    const isApartment=await loadApartmentIds(base,next.apartmentIds,signal).catch(error=>{
      signal.throwIfAborted();
      console.warn('아파트 분류 자료를 불러오지 못했습니다.',error);
      return ()=>false;
    });
    signal.throwIfAborted();
    const prepared=prepareNationalDataset({module,manifest:next,dataset,base,renderer,allowSubway:deployment.subway,
      createStream:(runtime,atlas)=>createNationalStream({module,runtime,atlas,base,metrics,
        footprints:next.buildingRepresentation==='footprint-v3',isApartment,
        onChange:refreshStreamDisplay,onError:onStreamError})});
    const previous={stream,runtime,atlas};
    ({stream,runtime,atlas}=prepared);
    manifest=next;
    disposeNationalDataset(previous);
    const filesLink=$('#data-files');
    filesLink.hidden=prepared.filesHref===null;
    if(prepared.filesHref===null)filesLink.removeAttribute('href');
    else filesLink.href=prepared.filesHref;
    $('#data-license').href=next.licenseUrl==='DATA-LICENSE.txt'?new URL(next.licenseUrl,base).href:'./DATA-LICENSE.txt';
    $('#building-snapshot').textContent=/^\d{4}-\d{2}-\d{2}$/.test(next.snapshot)?`(${next.snapshot})`:'';
    subwayLayer.hidden=$('#subway-source').hidden=!prepared.subwayAvailable;
    $('#building-detail').textContent=prepared.buildingDetail;
    syncTerrainDrape();
    updateStreams();
  })().catch(error=>{if(!signal.aborted){dataError=error;console.error(error);notice('전국 자료를 불러오지 못했습니다. 자료 연결을 확인하고 다시 불러와 주세요.');}throw error;})
    .finally(()=>{if(loadController===controller){loadController=null;loadPromise=null;updateStatus();}});return loadPromise;
}
const lifecycle=createRendererLifecycle({
  async create(){const support=await detectWebGpu();if(!support.supported)throw new WebGpuUnsupportedError(support.reason);await ensureWasm();resize();return module.MapRenderer.create(canvas);},
  install(next){renderer=next;next.set_sample_count(QUALITY_PRESETS[quality].samples);resize();stream?.install(next);},
  dispose(old){stream?.forget(old);try{old.dispose();}finally{if(renderer===old)renderer=null;old.free();}},
  onState(state,error){if(closed)return;canvas.hidden=state!=='ready';$('#restart').disabled=state==='recovering';if(state==='ready'){renderMisses=0;map.triggerRepaint();scheduleStreams();}if(state==='failed'){if(isWebGpuUnsupported(error))showWebGpuFallback();else{notice('3D 표시를 초기화하지 못했습니다. 표시 설정에서 다시 초기화해 주세요.');console.error(error);}}syncTerrainDrape();updateStatus();}
});
// Without WebGPU the basemap, search and metro tools still work; say so once
// and hide the reinitialize button that cannot help in this browser.
function showWebGpuFallback(){const panel=$('#webgpu-fallback');$('#restart').hidden=true;if(panel.dataset.dismissed)return;panel.hidden=false;}
listen($('#webgpu-fallback-close'),'click',()=>{const panel=$('#webgpu-fallback');panel.hidden=true;panel.dataset.dismissed='true';});
const settingsPanel=$('#settings'),diagnostics=$('#diagnostics');
const statusText=$('#status'),streamState=$('#stream-state'),streamDetail=$('#stream-detail');
const gpuStats=$('#gpu-stats'),performanceStats=$('#performance-stats'),streamDiagnostics=$('#stream-diagnostics');
const groundReadout=$('#ground-readout'),groundHeight=$('#ground-height');
function updateText(element,value){if(element.textContent!==value)element.textContent=value;}
function updateStatus(){
  if(closed)return;
  const stats=stream?.stats,plan=stats?.plan,pending=stats?.pending??0;
  const rendererFailed=lifecycle.state==='failed',unsupported=rendererFailed&&isWebGpuUnsupported(lifecycle.error);
  const roof=stats?.overviewCount??0,detail=stats?.detailCount??0;
  const blocked=Object.values(plan?.blocked??{});
  updateText(statusText,unsupported?'배경지도만 표시 · 이 브라우저는 WebGPU 미지원':dataError?'전국 자료 연결 확인 필요':rendererFailed?'배경지도 사용 가능 · 3D 복원 필요':manifest?'대한민국 · 지형과 건물 · 화면별 자료 불러오기':'전국 지도 · 3D 준비 중');
  updateText(streamState,unsupported?'3D 표시 안 함 (WebGPU 미지원)':dataError?'지도 데이터 연결 확인':rendererFailed?'3D 복원 필요':
    blocked.some(reason=>reason.startsWith('failed'))?(stats.retrying?'일부 타일 자동 재시도 중':'일부 타일 재시도 필요'):pending||!manifest?'지도 데이터 불러오는 중':
    blocked.includes('budget')?'넓은 지역의 형상 유지 중':'지도 표시 중');
  const counts=`타일 ${plan?.renderNodes.length??0}개 · 건물 ${(roof+detail).toLocaleString()}개 · 요청 ${pending}개`;
  updateText(streamDetail,stats?counts+` · 지붕 ${roof.toLocaleString()} / 입체 ${detail.toLocaleString()}`:counts);
  const hideGround=!layerVisibility.ground;
  if(groundReadout.hidden!==hideGround)groundReadout.hidden=hideGround;
  let height;
  if(!hideGround&&atlas){
    const center=map.getCenter();
    height=atlas.sample_ground(center.lng,center.lat);
  }
  updateText(groundHeight,height==null?'—':Math.round(height)+' m');
  if(renderer&&lifecycle.state==='ready'&&!settingsPanel.hidden&&layerPanel.matches(':popover-open')){
    const gpu=renderer.stats(),usage=runtime?JSON.parse(runtime.usage_json()):null;
    updateText(gpuStats,`${gpu[5]}× MSAA · ${canvas.width} × ${canvas.height}\n제출 작업 ${gpu[2].toLocaleString()} / 2,000,000\nGPU 형상·인덱스 ${(gpu[0]/1048576).toFixed(1)} MiB\n활성 ${gpu[4]} / 보관 ${gpu[3]}타일\n동시 요청 ${usage?.network??0}/8 · 디코딩 ${usage?.decode??0}/1\n선택·LOD·자원 예산: Rust`);
    updateText(performanceStats,metrics.describe({gpu,usage,wasm:module.wasm_memory_bytes()}));
    // Build diagnostic text only when its controls can be seen.
    updateText(streamDiagnostics,diagnostics.open?
      JSON.stringify({view:view(),renderNodes:plan?.renderNodes,blocked:plan?.blocked,usage,
        submittedWork:stats?.admission?.submittedWork,footprintCpuOwnedBytes:stats?.footprintCpuOwnedBytes,
        lodTransitions:stats?.admission?.transitions,lodTransitionCount:stats?.admission?.transitionCount,viewTrace},null,2):'');
  }
}
function setPressed(button,active){
  button.classList.toggle('active',active);
  const state=active?'true':'false';
  if(button.getAttribute('aria-pressed')!==state)button.setAttribute('aria-pressed',state);
}
function setSelectionOpen(open){
  $('#selection').hidden=!open;
  $('#selection-open').setAttribute('aria-expanded',String(open));
}
function showSelection(focusedId){
  const selected=new Set(runtime?JSON.parse(runtime.selection_json()):[]),combined=new Map(candidates.map(b=>[b.globalId,b]));
  for(const id of selected)if(!combined.has(id)&&selectedInfo.has(id))combined.set(id,selectedInfo.get(id));
  $('#selection-count').textContent=`선택한 건물 ${selected.size}개`;
  $('#selection-open').textContent=`건물 선택 목록 (${selected.size})`;
  const rows=document.createDocumentFragment();
  let nextFocus;
  for(const building of combined.values()){
    const {name,fields}=buildingDetails(building);
    const row=document.createElement('article');
    row.className='building-choice';
    row.dataset.buildingId=building.globalId;
    const label=document.createElement('label');
    const input=document.createElement('input');
    input.type='checkbox';
    input.checked=selected.has(building.globalId);
    input.setAttribute('aria-label',name+' 선택');
    const title=document.createElement('span');
    title.textContent=name;
    label.append(input,title);
    row.append(label,createDetailList(document,fields));
    rows.append(row);
    if(building.globalId===focusedId)nextFocus=input;
    listen(input,'change',()=>{
      if(runtime.toggle_selection(building.globalId))selectedInfo.set(building.globalId,building);
      else selectedInfo.delete(building.globalId);
      stream.syncSelection();
      showSelection(building.globalId);
      map.triggerRepaint();
    });
  }
  $('#candidates').replaceChildren(rows);
  $('#clear-selection').disabled=!selected.size;
  if(focusedId!==undefined)(nextFocus??$('#selection-close')).focus({preventScroll:true});
}
const renderFrame=createReadyFrameHandler({isClosed:()=>closed,isReady:ready,
  // The draw uses MapLibre's projection in the same callback. Camera snapshots copy it for later planning.
  capture(_gl,args){matrix=args.defaultProjectionData.mainMatrix;captureCamera();},
  draw(){resize();const started=performance.now();if(renderer.render_view(matrix)){
      metrics.frame(performance.now()-started,renderer.has_submitted_work(),map.isMoving());renderMisses=0;lifecycle.confirmFrame();
      if(stream&&(!stream.hasPlan||camera.needsPlan))scheduleStreams();
    }else if(++renderMisses<4)map.triggerRepaint();},
  onError(error){void lifecycle.recover(error).catch(()=>{});}
});
const startup=connectNationalStartup({map,isClosed:()=>closed,
  install(){
    if(!map.getLayer('wgpu-overlays'))map.addLayer({id:'wgpu-overlays',type:'custom',renderingMode:'3d',render:renderFrame});
    mapReady=true;applyBackground(background);syncTerrainDrape();
  },
  start:()=>Promise.allSettled([lifecycle.start(),loadData()]),
  complete(){updateStreams();map.triggerRepaint();},
  onError(error){notice('입체 지도 레이어를 준비하지 못했습니다. 페이지를 다시 열어 주세요.');console.error('Korea startup:',error);}
});
function setActivePlace(place){
  for(const button of placeButtons)setPressed(button,button.dataset.place===place);
}
setActivePlace(sharedView.camera?null:initialPlace);
for(const [picker,trigger] of [[regionPicker,placeToggle],[layerPanel,layerToggle]]){
  listen(picker,'beforetoggle',event=>trigger.setAttribute('aria-expanded',String(event.newState==='open')));
}
listen(layerPanel,'toggle',event=>{if(event.newState==='open')updateStatus();});
const pinToggle=$('#pin-toggle'),pinClear=$('#pin-clear'),mapShell=$('#map-shell');
let pin,pinMarker,pinPlacement=false,directions;
function setMapPin(result){
  const {name,lng,lat}=result;
  if(!inMapBounds(lng,lat))return false;
  if(!pinMarker){
    const dot=document.createElement('div');
    dot.id='map-pin';
    dot.className='place-search-marker';
    dot.setAttribute('role','img');
    pinMarker=new maplibre.Marker({element:dot}).setLngLat([lng,lat]).addTo(map);
  }else pinMarker.setLngLat([lng,lat]);
  const dot=pinMarker.getElement();
  dot.setAttribute('aria-label',name);
  dot.title=name;
  pin=result;
  pinClear.hidden=false;
  directions?.pinChanged();
  return true;
}
function placePinAt({lng,lat}){
  return setMapPin({type:'pin',id:'map-pin',name:'지도 핀',lng,lat});
}
function handlePinClick(event){
  if(!placePinAt(event.lngLat)){
    notice('지도 범위 안에서 핀을 놓을 위치를 선택해 주세요.');
    return;
  }
  setPinPlacement(false);
  notice('지도에 핀을 놓았습니다.');
}
function setPinPlacement(active){
  if(pinPlacement===active)return;
  pinPlacement=active;
  mapClickMode.set(active?handlePinClick:null);
  pinToggle.setAttribute('aria-pressed',String(active));
  mapShell.classList.toggle('pin-placement',active);
}
function cancelPinPlacement(){
  setPinPlacement(false);
  notice('핀 놓기를 취소했습니다.');
}
if(sharedView.pin)placePinAt(sharedView.pin);
const measurement=connectMeasurement({map,panel:$('#measure-panel'),toggle:$('#measure-toggle'),
  crosshair:$('#measure-crosshair'),route:$('#measure-route'),base,dataset,getManifest:()=>manifest,
  getModule:async()=>{await ensureWasm();return module;},signal:scope.signal,
  onStart(handler){directions?.close({restoreFocus:false});setPinPlacement(false);mapClickMode.set(handler);mapShell.classList.add('measurement-active');setSelectionOpen(false);},
  onExit(){mapClickMode.set(null);mapShell.classList.remove('measurement-active');}});
if(deployment.routingUrl){
  try{
    directions=connectDirections({map,panel:$('#route-panel'),toggle:$('#route-toggle'),shape:$('#directions-line'),
      base:routingBase(deployment.routingUrl,location.href),signal:scope.signal,getPin:()=>pin,reduced,
      onPickMode(handler){
        if(handler){measurement.exit();setPinPlacement(false);setSelectionOpen(false);}
        mapClickMode.set(handler);
        mapShell.classList.toggle('route-picking',Boolean(handler));
      }});
  }catch(error){console.error('Korea routing:',error);}
}
listen(pinToggle,'click',()=>{
  if(pinPlacement)cancelPinPlacement();
  else{
    directions?.close({restoreFocus:false});
    measurement.exit();
    setPinPlacement(true);
    notice('지도에서 핀을 놓을 위치를 누르세요. 핀 버튼이나 Esc로 취소할 수 있습니다.');
  }
});
listen(window,'keydown',event=>{
  if(event.key!=='Escape'||event.defaultPrevented)return;
  if(!mapClickMode.active){
    if(!document.querySelector(':popover-open:not(#route-panel)')&&directions?.close())event.preventDefault();
    return;
  }
  event.preventDefault();
  if(measurement.active)measurement.exit(true);
  else if(pinPlacement){cancelPinPlacement();pinToggle.focus({preventScroll:true});}
  else if(directions?.picking)directions.cancelPick();
});
listen(pinClear,'click',()=>{
  setPinPlacement(false);
  pinMarker?.remove();
  pinMarker=pin=null;
  pinClear.hidden=true;
  directions?.pinChanged();
  pinToggle.focus({preventScroll:true});
  notice('지도 핀을 지웠습니다.');
});

function showPlaceSearchResult(result){
  const {type,id,lng,lat}=result;
  if(!setMapPin(result)){
    notice('검색 위치가 지도 이동 범위 밖에 있습니다.');
    return;
  }
  setPinPlacement(false);
  const preset=type==='place'?PLACES[id]:null;
  setActivePlace(preset?id:null);
  regionPicker.hidePopover();
  setSelectionOpen(false);
  map.easeTo({...preset,center:[lng,lat],zoom:preset?.zoom??Math.max(16,map.getZoom()),duration:reduced?0:650});
  placeToggle.focus({preventScroll:true});
}
let metroLoader,inspectMetroStation;
if(deployment.metro){
  try{
    metroLoader=createMetroNetworkLoader(new URL('../',import.meta.url),deployment.metro,scope.signal);
    inspectMetroStation=installMetroOverlay({map,maplibre,picker:$('#metro-picker'),trigger:$('#metro-toggle'),attribution:osmCredit,
      loader:metroLoader,params,canInspect:mapClickMode.canInspect,signal:scope.signal});
    $('#place-search').placeholder='장소 · 역 · 도로명 주소';
    $('#metro-source').hidden=false;
    $('#metro-data').href=metroLoader.networkHref;
    $('#metro-data').hidden=false;
    if(metroLoader.licenseHref){
      $('#metro-license').href=metroLoader.licenseHref;
      $('#metro-license').hidden=false;
    }
  }catch(error){console.error('Korea metro:',error);}
}
const searchBase=deployment.searchBase?new URL(deployment.searchBase,import.meta.url):base;
if(deployment.searchBase){
  for(const [id,file] of [['search-index','search/index.json'],['search-license','DATA-LICENSE.txt']]){
    const link=$('#'+id);
    link.href=new URL(file,searchBase);
    link.hidden=false;
  }
}
const search=createPlaceSearch({base:searchBase,stationRecords:metroLoader?.stationRecords,
  presets:placeButtons.map(button=>{
    const id=button.dataset.place,[lng,lat]=PLACES[id].center;
    return {type:'place',id,name:button.textContent.trim(),lng,lat,detail:button.dataset.region??''};
  })});
connectPlaceSearch({panel:regionPicker,input:$('#place-search'),results:$('#place-search-results'),
  status:$('#place-search-status'),search,getCenter:()=>map.getCenter(),onSelect:showPlaceSearchResult,
  onDismiss:()=>placeToggle.focus({preventScroll:true}),signal:scope.signal});
connectFavorites({panel:regionPicker,getPin:()=>pin,getCenter:()=>map.getCenter(),
  onSelect:showPlaceSearchResult,signal:scope.signal});
const pitchInput=$('#pitch'),pitchValue=$('#pitch-value'),flatButton=$('#flat'),tiltButton=$('#tilt');
function syncCameraControls(){
  const pitch=Math.round(map.getPitch()),value=String(pitch),degrees=value+'°';
  if(pitchInput.value!==value)pitchInput.value=value;
  if(pitchValue.value!==degrees)pitchValue.value=degrees;
  setPressed(flatButton,pitch<1);
  setPressed(tiltButton,pitch>=1);
}
syncCameraControls();
map.on('move',()=>{if(closed)return;camera.invalidate();syncCameraControls();scheduleStreams();});
map.on('moveend',()=>{metrics.resetMovement();camera.invalidate();scheduleStreams();});map.on('resize',()=>{camera.invalidate();resize();scheduleStreams();});
map.on('click',event=>{
  if(mapClickMode.handle(event))return;
  if(!mapClickMode.canInspect(event))return;
  if(inspectMetroStation?.(event))return;
  if(!ready()||!stream||!layerVisibility.buildings)return;
  const mapCanvas=map.getCanvas();
  candidates=stream.pick(event.point.x,event.point.y,mapCanvas.clientWidth,mapCanvas.clientHeight);
  if(!candidates.length){
    notice('입체 건물을 누르면 선택할 수 있습니다. 지붕 형태가 보이면 조금 더 확대해 주세요.');
    return;
  }
  const first=candidates[0];
  if(runtime.toggle_selection(first.globalId))selectedInfo.set(first.globalId,first);
  else selectedInfo.delete(first.globalId);
  stream.syncSelection();
  selectionReturnFocus=mapCanvas;
  setSelectionOpen(true);
  showSelection();
  map.triggerRepaint();
});
map.on('error',event=>{if(!closed)console.error('Korea map:',event.error);});
for(const id of mapLayerIds){
  listen($('#'+id),'change',event=>{
    layerVisibility[id]=event.target.checked;
    if(id==='ground'){
      syncTerrainLegends($,layerVisibility.ground,slope);
      syncTerrainDrape();
    }
    updateStreams();
  });
  listen($('#'+id+'-opacity'),'input',event=>{setTransparency(id,Number(event.target.value));updateStreams();});
}
function setTransparency(id,value){opacity[id]=1-value/100;$('#'+id+'-opacity-value').value=value+'%';}
listen($('#slope'),'change',event=>{slope=event.target.checked;syncTerrainLegends($,layerVisibility.ground,slope);updateStreams();});
function applyBackground(type){
  background=type;
  for(const id of ['normal','satellite']){
    const active=id===type;
    if(mapReady&&sources[id]){
      const visibility=active?'visible':'none';
      if(map.getLayoutProperty(id,'visibility')!==visibility)map.setLayoutProperty(id,'visibility',visibility);
    }
    setPressed($('#'+id),active);
  }
}
for(const type of ['normal','satellite'])listen($('#'+type),'click',()=>applyBackground(type));
for(const button of placeButtons)listen(button,'click',()=>{
  const place=button.dataset.place;
  setActivePlace(place);
  regionPicker.hidePopover();
  setSelectionOpen(false);
  map.easeTo({...placeCamera(place),duration:reduced?0:800});
});
listen(pitchInput,'input',event=>map.setPitch(Number(event.target.value)));listen(flatButton,'click',()=>map.easeTo({pitch:0,bearing:0,duration:reduced?0:400}));listen(tiltButton,'click',()=>map.easeTo({pitch:60,duration:reduced?0:400}));
listen($('#zoom-in'),'click',()=>map.zoomIn({duration:reduced?0:200}));listen($('#zoom-out'),'click',()=>map.zoomOut({duration:reduced?0:200}));listen($('#north'),'click',()=>map.easeTo({bearing:0,duration:reduced?0:400}));
const shareToggle=$('#share-toggle'),sharePanel=$('#share-panel'),shareLink=$('#share-link');
let shareAttempt=0;
listen(sharePanel,'beforetoggle',event=>shareToggle.setAttribute('aria-expanded',String(event.newState==='open')));
listen(shareToggle,'click',async()=>{
  if(pinPlacement)cancelPinPlacement();
  const attempt=++shareAttempt;
  const href=makeViewLink(location.href,{center:map.getCenter(),zoom:map.getZoom(),
    bearing:map.getBearing(),pitch:map.getPitch()},pin,{...layerVisibility,slope});
  if(window.isSecureContext){
    try{
      if(navigator.clipboard?.writeText){
        await navigator.clipboard.writeText(href);
        if(!closed&&attempt===shareAttempt){
          if(sharePanel.matches(':popover-open'))sharePanel.hidePopover();
          notice('현재 지도 링크를 복사했습니다.');
        }
        return;
      }
    }catch{
      // The user can copy the same link from the fallback field.
    }
  }
  if(closed||attempt!==shareAttempt)return;
  shareLink.value=href;
  if(!sharePanel.matches(':popover-open'))sharePanel.showPopover();
  shareLink.focus({preventScroll:true});
  shareLink.select();
});
const locateButton = $('#locate');
const locationErrors = {
  1: '위치 접근이 거부됐습니다. 브라우저의 사이트 설정에서 위치를 허용해 주세요.',
  2: '현재 위치를 확인할 수 없습니다. 기기의 위치 서비스가 켜져 있는지 확인해 주세요.',
  3: '위치 확인 시간이 초과됐습니다. 다시 시도해 주세요.'
};
let locationMarker;

async function locateUser() {
  if (locateButton.disabled) return;
  if (!window.isSecureContext || !navigator.geolocation) {
    notice('위치 확인을 지원하는 브라우저에서 HTTPS 또는 로컬 주소로 열어 주세요.');
    return;
  }

  locateButton.disabled = true;
  locateButton.setAttribute('aria-busy', 'true');
  notice('내 위치를 확인하는 중입니다.');
  try {
    const {coords} = await new Promise((resolve, reject) => {
      navigator.geolocation.getCurrentPosition(resolve, reject, {
        enableHighAccuracy: true,
        maximumAge: 0,
        timeout: 10000
      });
    });
    if (closed) return;

    const {longitude, latitude, accuracy} = coords;
    const center = new maplibre.LngLat(longitude, latitude);
    const mapBounds = map.getMaxBounds();
    if (mapBounds && !mapBounds.contains(center)) {
      notice('현재 위치가 지도 이동 범위 밖에 있습니다.');
      return;
    }

    if (!locationMarker) {
      const dot = document.createElement('div');
      dot.className = 'my-location-dot';
      dot.setAttribute('role', 'img');
      dot.setAttribute('aria-label', '내 위치');
      locationMarker = new maplibre.Marker({element: dot}).setLngLat(center).addTo(map);
    } else {
      locationMarker.setLngLat(center);
    }

    setActivePlace(null);
    const accuracyBounds = maplibre.LngLatBounds.fromLngLat(center, Math.max(accuracy, 20));
    map.fitBounds(accuracyBounds, {
      maxZoom: 16,
      bearing: map.getBearing(),
      pitch: map.getPitch(),
      linear: true,
      duration: reduced ? 0 : 700
    });
    notice(`내 위치로 이동했습니다. 정확도 약 ${Math.round(accuracy).toLocaleString('ko-KR')}m`);
  } catch (error) {
    notice(locationErrors[error?.code] ?? '현재 위치를 확인할 수 없습니다.');
  } finally {
    if (!closed) {
      locateButton.disabled = false;
      locateButton.removeAttribute('aria-busy');
    }
  }
}

listen(locateButton, 'click', locateUser);
listen($('#selection-close'),'click',()=>{setSelectionOpen(false);selectionReturnFocus?.focus({preventScroll:true});});
listen($('#selection-open'),'click',()=>{
  layerPanel.hidePopover();
  selectionReturnFocus=layerToggle;
  showSelection();
  setSelectionOpen(true);
  $('#selection-close').focus();
});
listen($('#clear-selection'),'click',()=>{runtime?.clear_selection();selectedInfo.clear();stream?.syncSelection();showSelection();map.triggerRepaint();});
listen($('#settings-toggle'),'click',event=>{const hidden=!settingsPanel.hidden;settingsPanel.hidden=hidden;event.currentTarget.setAttribute('aria-expanded',String(!hidden));updateStatus();});
listen(diagnostics,'toggle',updateStatus);
function applyQuality(value){
  if(!QUALITY_PRESETS[value])return;
  quality=value;
  try{if(ready()){renderer.set_sample_count(QUALITY_PRESETS[quality].samples);resize();}}
  catch(error){void lifecycle.recover(error).catch(()=>{});}
  updateStatus();map.triggerRepaint();
}
listen($('#quality'),'change',event=>applyQuality(event.target.value));
const needsDataset=()=>!manifest||Boolean(dataError);
listen($('#restart'),'click',()=>{void lifecycle.restart().then(()=>{if(needsDataset())return loadData();updateStreams();}).catch(()=>{});});
listen($('#retry'),'click',()=>{if(needsDataset())void loadData(true).catch(()=>{});else{stream.retry();updateStreams();}});
const statusTimer=setInterval(()=>{if(!closed&&!document.hidden){updateStatus();if(renderer?.is_device_lost())void lifecycle.recover().catch(()=>{});}},2000);
const skyTimer=setInterval(()=>{if(mapReady&&!closed&&!document.hidden)map.setSky(skyAt());},60000);
const controlSync=createMapControlSync({query:$,scope:{get disposed(){return closed;}},
  initialOverrides:{pitch:sharedView.camera?.pitch,layers:sharedView.layers,slope:sharedView.layers?.slope},getState:()=>({
  layers:layerVisibility,opacity,slope,quality,pitch:map.getPitch(),background}),
  apply(settings){
    Object.assign(layerVisibility,settings.layers);
    slope=settings.slope;
    syncTerrainDrape();
    for(const [id,value]of Object.entries(settings.transparency))setTransparency(id,value);
    applyQuality(settings.quality);map.setPitch(settings.pitch);updateStreams();
  }});
listen(window,'pageshow',event=>controlSync.pageshow(event));
listen(document,'visibilitychange',()=>{if(!document.hidden&&mapReady){map.setSky(skyAt());updateStreams();}});
listen(window,'pagehide',event=>{
  if(event.persisted)return;
  closed=true;scope.abort();startup.dispose();controlSync.dispose();
  clearInterval(statusTimer);clearInterval(skyTimer);plans.cancel();clearTimeout(noticeTimer);
  try{disposeNationalDataset({stream,runtime,atlas});}
  finally{void lifecycle.dispose();locationMarker?.remove();pinMarker?.remove();map.remove();}
});

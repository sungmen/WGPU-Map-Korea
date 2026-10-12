import * as maplibre from './vendor/maplibre-gl.mjs';
import {overlayMatrix,localToLngLat} from './projection.js';
import {skyAt} from './sky.js';
import {createLayerStates,selectLayer} from './layers.js';
import {createTerrainSampler} from './terrain.js';
import {syncSurfaceLayers} from './surface-layers.js';
import {pickBuildings} from './picking.js';
import {readLayerData} from './mesh-data.js';
import {surfaceVertexCount,SLOPE_STOPS} from './surface-style.js';
import {QUALITY_PRESETS,qualityDimensions} from './quality.js';
import {createRendererLifecycle} from './renderer-lifecycle.js';
import {measurementMesh,pathDistance,formatDistance} from './measurement.js';
import {createMeshSurfaceSampler} from './mesh-surface.js';
import {urbanWeight,cityCoordinates,urbanHeight} from './city.js';
const $=s=>document.querySelector(s);
const CENTER={lon:126.9779692,lat:37.5662952};
const canvas=$('#overlays');
const layers=createLayerStates();
const reducedMotion=window.matchMedia('(prefers-reduced-motion: reduce)').matches;
let renderer=null,overlayFailed=false,mapReady=false,basemap='normal',data=null;
let terrainSampler=null,citySampler=null,cityMetadata=null,focusedPeak=null;
let cityDemKeys=new Set(),activeTerrainSource=null;
let renderRetries=0,noticeTimer,lastCamera=null,heightPopup=null;
let selectionPanelOpen=false,buildingCandidates=[];
let contoursVisible=true,slopeVisible=false;
let renderQuality='balanced',frameStamps=[],submitTimes=[],lastStatsUpdate=0;
let rendererModule,wasmReady,rendererLifecycle,rendererInitialized=false;
const RIBBON_ID=30,MAX_RIBBON_POINTS=128;
let drawing=false,ribbonVisible=true,ribbonPoints=[],ribbonMesh=null,ribbonRenderer=null,ribbonDirty=true;
const surfaceSamplers=new WeakMap();
const selectedBuildings=new Set();
const tileErrors=new Map();
function notice(text,persistent=false) {
  clearTimeout(noticeTimer);$('#message').textContent=text;$('#message').hidden=false;
  if(!persistent)noticeTimer=setTimeout(()=>{$('#message').hidden=true;},6000);
}
function status(text,ready=false) {
  $('#status').textContent=text;$('#status-dot').classList.toggle('ready',ready);
}
function updateStatus() {
  if(!mapReady)return;
  if(overlayFailed){status('일반·위성 지도 사용 가능 · 3D 표시 불가');return;}
  if(!renderer){status('지도 준비 완료 · 3D 레이어를 불러오는 중');return;}
  const visible=layers.filter(layer=>layer.selected&&layer.state==='ready');
  if(!visible.length){status(layers.some(layer=>layer.state==='loading')?'3D 레이어를 불러오는 중':'배경지도만 표시 중',true);return;}
  const [lon,lat]=[map.getCenter().lng,map.getCenter().lat];
  const extent=Math.max(...visible.map(layer=>layer.metadata.extent_m));
  const outside=Math.abs(lon-CENTER.lon)*111320*Math.cos(CENTER.lat*Math.PI/180)>extent||Math.abs(lat-CENTER.lat)*111320>extent;
  status(outside?'3D 레이어는 기준역 주변에 제공됩니다':visible.map(layer=>layer.label).join(' + ')+' 표시 중',true);
}
function updateLayerControl(layer) {
  const input=$('#layer-'+layer.id),row=input.closest('label');
  input.checked=layer.selected;input.disabled=layer.state!=='ready'||overlayFailed;
  row.classList.toggle('active',layer.selected&&layer.state==='ready'&&!overlayFailed);
  row.querySelector('small').textContent=overlayFailed?'3D 표시 불가':layer.state==='loading'?'불러오는 중':layer.state==='error'?'불러오기 실패':layer.detail;
  $('#retry-'+layer.id).hidden=layer.state!=='error'||overlayFailed;
  $('#opacity-'+layer.id).disabled=layer.state!=='ready'||overlayFailed;
}
for(const layer of layers) {
  const container=document.createElement('div');container.className='layer-row';
  const row=document.createElement('label');row.className='layer-choice';
  const input=document.createElement('input');input.type='checkbox';input.id='layer-'+layer.id;
  input.setAttribute('aria-label',layer.label);
  input.checked=layer.selected;input.disabled=true;
  const icon=document.createElement('span');icon.className='layer-icon';icon.textContent=layer.icon;icon.style.backgroundColor=layer.color;
  icon.setAttribute('aria-hidden','true');
  const text=document.createElement('span');text.className='layer-name';text.append(document.createTextNode(layer.label),document.createElement('small'));
  const retry=document.createElement('button');retry.type='button';retry.id='retry-'+layer.id;
  retry.className='layer-retry';retry.textContent='다시 불러오기';retry.hidden=true;
  retry.setAttribute('aria-label',layer.label+' 다시 불러오기');
  retry.addEventListener('click',()=>loadLayer(layer));
  const opacity=document.createElement('label');opacity.className='layer-opacity';opacity.textContent='투명도 ';
  const range=document.createElement('input');range.type='range';range.min=0;range.max=100;range.step=1;
  range.id='opacity-'+layer.id;range.value=Math.round((1-layer.opacity)*100);range.setAttribute('aria-label',layer.label+' 투명도');
  const output=document.createElement('output');output.id='opacity-value-'+layer.id;output.textContent=range.value+'%';
  range.addEventListener('input',()=>setLayerTransparency(layer,Number(range.value)));
  opacity.append(range,output);
  row.append(input,icon,text);container.append(row,opacity,retry);$('#layer-list').append(container);updateLayerControl(layer);
  input.addEventListener('change',()=>{
    selectLayer(layers,layer.id,input.checked);
    syncTerrain();
    updateLayerControl(layer);updateBuildingSelection();updateStatus();map.triggerRepaint();
  });
}
function setLayerTransparency(layer,value) {
  layer.opacity=1-value/100;$('#opacity-'+layer.id).value=value;$('#opacity-value-'+layer.id).value=value+'%';
  if(layer.state==='ready'&&gpuReady())renderer.set_layer_opacity(layer.gpuId,layer.opacity);
  if(layer.id==='buildings'){$('#transparency').value=value;$('#transparency-value').value=value+'%';}
  map.triggerRepaint();
}
function applySurfaceStyles() {
  if(!gpuReady())return;
  for(const layer of layers.filter(layer=>layer.state==='ready'&&layer.meshUploaded)) {
    const terrain=layer.id==='terrain'||layer.id==='city';
    renderer.set_layer_surface_style(layer.gpuId,surfaceVertexCount(layer,contoursVisible),terrain&&slopeVisible);
  }
}
for(const stop of SLOPE_STOPS) {
  const label=document.createElement('span');label.textContent=stop.degrees+'°'+(stop.degrees===45?'+':'');
  label.style.borderColor='rgb('+stop.color.map(value=>Math.round(value*255)).join(',')+')';$('#slope-legend').append(label);
}
$('#show-contours').addEventListener('change',event=>{contoursVisible=event.target.checked;applySurfaceStyles();updateTerrainInfo();map.triggerRepaint();});
$('#show-slope').addEventListener('change',event=>{slopeVisible=event.target.checked;$('#slope-legend').hidden=!slopeVisible;applySurfaceStyles();map.triggerRepaint();});
function buildingName(building) {return (building.name||'이름 없는 건물')+' #'+building.id;}
function buildingHeightInfo(building) {
  if(!Number.isFinite(building.height))return '높이 자료 없음 · 낮은 외곽선';
  const source=building.source==='OSM height'?'OSM 높이 태그':'층수에서 추정';
  return '약 '+Math.round(building.height)+'m · '+source;
}
function buildingChoice(building) {
  const row=document.createElement('label');row.className='building-choice';
  const input=document.createElement('input');input.type='checkbox';input.checked=selectedBuildings.has(building.id);
  input.setAttribute('aria-label',buildingName(building)+' 선택');
  const text=document.createElement('span');text.textContent=buildingName(building);
  const detail=document.createElement('small');detail.textContent=buildingHeightInfo(building);text.append(detail);
  input.addEventListener('change',()=>{
    if(input.checked)selectedBuildings.add(building.id);else selectedBuildings.delete(building.id);
    updateBuildingSelection();
  });
  row.append(input,text);return row;
}
function updateBuildingSelection() {
  if(gpuReady())renderer.set_selected_features(new Uint32Array([...selectedBuildings]));
  const buildingLayer=layers.find(layer=>layer.id==='buildings');
  const open=selectionPanelOpen&&buildingLayer.selected&&buildingLayer.state==='ready'&&!overlayFailed;
  $('#selection-card').hidden=!open;
  $('#terrain-card').hidden=open||(!terrainSampler&&!citySampler);
  $('#selection-summary').textContent='선택한 건물 '+selectedBuildings.size+'개';
  $('#selection-clear').disabled=selectedBuildings.size===0;
  $('#building-candidates').replaceChildren();$('#selected-buildings').replaceChildren();
  if(data) {
    const byId=new Map(data.buildings.map(building=>[building.id,building]));
    for(const id of buildingCandidates)if(byId.has(id))$('#building-candidates').append(buildingChoice(byId.get(id)));
    const others=[...selectedBuildings].filter(id=>!buildingCandidates.includes(id)&&byId.has(id));
    if(others.length){const heading=document.createElement('p');heading.className='selected-heading';heading.textContent='이전에 선택한 건물';$('#selected-buildings').append(heading);}
    for(const id of others)$('#selected-buildings').append(buildingChoice(byId.get(id)));
  }
  map.triggerRepaint();
}
$('#selection-close').addEventListener('click',()=>{selectionPanelOpen=false;updateBuildingSelection();});
$('#selection-clear').addEventListener('click',()=>{selectedBuildings.clear();updateBuildingSelection();});
function failOverlay(error) {
  overlayFailed=true;renderer=null;canvas.hidden=true;lastCamera=null;
  for(const layer of layers)updateLayerControl(layer);
  if(mapReady&&map.getTerrain())map.setTerrain(null);
  activeTerrainSource=null;
  $('#loading').hidden=true;$('#selection-card').hidden=true;updateStatus();
  notice(!navigator.gpu
    ? '3D 레이어는 WebGPU를 지원하는 브라우저에서 사용할 수 있습니다. 배경지도는 계속 사용할 수 있습니다.'
    : '3D 표시를 복원하지 못했습니다. 지도 표시 설정에서 3D를 다시 초기화할 수 있습니다. 배경지도는 계속 사용할 수 있습니다.',true);
  console.error('3D overlays:',error);
}
let map;
try {map=new maplibre.Map({
  container:'basemap',center:[CENTER.lon,CENTER.lat],zoom:16.1,pitch:45,bearing:0,
  minZoom:7,maxZoom:19,maxPitch:80,pixelRatio:Math.min(window.devicePixelRatio||1,2),
  renderWorldCopies:false,attributionControl:false,fadeDuration:0,
  transformRequest(url) {
    const match=url.match(/\/city-dem\/(\d+\/\d+\/\d+)\.png/);
    return {url:match&&!cityDemKeys.has(match[1])?url.replace('/city-dem/','/dem/'):url};
  },
  style:{
    version:8,projection:{type:'mercator'},sky:skyAt(),
    sources:{
      normal:{type:'raster',tiles:['https://tile.openstreetmap.org/{z}/{x}/{y}.png'],tileSize:256,maxzoom:19,
        attribution:'© <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OpenStreetMap contributors</a>'},
      satellite:{type:'raster',tiles:['https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}'],tileSize:256,maxzoom:19,
        attribution:'Imagery © Esri, Vantor, Earthstar Geographics, GIS User Community'}
    },
    layers:[
      {id:'normal',type:'raster',source:'normal',paint:{'raster-fade-duration':0}},
      {id:'satellite',type:'raster',source:'satellite',layout:{visibility:'none'},paint:{'raster-fade-duration':0}}
    ]
  }
});}catch(error){
  $('#loading').hidden=true;status('지도를 표시할 수 없습니다');
  notice('이 브라우저에서 지도를 표시할 수 없습니다. WebGL2를 지원하는 브라우저에서 다시 열어 주세요.',true);
  throw error;
}
map.addControl(new maplibre.ScaleControl({maxWidth:120,unit:'metric'}),'bottom-left');
map.addControl(new maplibre.AttributionControl({compact:false,
  customAttribution:'건물·선로 © <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OSM</a> / Geofabrik · 역 좌표·심도: 서울교통공사 · 고도: <a href="https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM" target="_blank" rel="noopener">Copernicus</a>'}),'bottom-right');
const station=document.createElement('div');station.className='station-marker';
station.innerHTML='<span class="station-line">5</span><span class="station-name">기준역</span>';
new maplibre.Marker({element:station,anchor:'left',offset:[6,0]}).setLngLat([CENTER.lon,CENTER.lat]).addTo(map);
function terrainEnabled() {
  const layer=layers.find(layer=>layer.id==='terrain');
  return layer.selected&&layer.state==='ready'&&!overlayFailed;
}
function cityEnabled() {
  const layer=layers.find(layer=>layer.id==='city');
  return Boolean(citySampler&&layer.selected&&layer.state==='ready'&&!overlayFailed);
}
function syncTerrain() {
  if(!gpuReady())return;
  const regional=terrainEnabled()&&Boolean(terrainSampler),urban=cityEnabled();
  const source=urban?(regional?'city-surface-dem':'city-only-dem'):(regional?'surface-dem':null);
  if(source!==activeTerrainSource){map.setTerrain(source?{source,exaggeration:1}:null);activeTerrainSource=source;}
  syncSurfaceLayers(layers,renderer,{regional,urban,cityMetadata,citySampler,terrainSampler});
  applySurfaceStyles();
  ribbonDirty=true;syncRibbon();
  updateTerrainInfo();updateBuildingSelection();map.triggerRepaint();
}
function heightAt(lon,lat) {
  const raw=terrainSampler?.geographic(lon,lat)??null;
  if(cityEnabled()) {
    const [x,z]=cityCoordinates(lon,lat,cityMetadata);
    if(urbanWeight(x,z,cityMetadata)>0)return {
      value:urbanHeight(x,z,cityMetadata,citySampler,terrainSampler,terrainEnabled()),raw,urban:true};
  }
  return {value:raw,raw,urban:false};
}
function displayedGround(lon,lat) {
  const surfaces=layers.filter(layer=>layer.state==='ready'&&layer.selected&&['city','terrain'].includes(layer.id)).reverse();
  for(const layer of surfaces) {
    const mesh=layer.uploadedMesh;
    if(!mesh)continue;
    if(!surfaceSamplers.has(mesh))surfaceSamplers.set(mesh,createMeshSurfaceSampler({mesh,metadata:layer.metadata}));
    const value=surfaceSamplers.get(mesh).geographic(lon,lat);
    if(value!==null)return value;
  }
  return surfaces.length?null:0;
}
function syncRibbon() {
  updateRibbonControls();
  if(!gpuReady())return;
  if(ribbonPoints.length<2) {
    renderer.remove_layer(RIBBON_ID);ribbonMesh=null;ribbonRenderer=null;updateRenderStats(true);map.triggerRepaint();return;
  }
  if(ribbonDirty) {
    let outside=false;
    ribbonMesh=measurementMesh(ribbonPoints,CENTER,(lon,lat)=>{
      const value=displayedGround(lon,lat);if(value===null)outside=true;return value;
    },{width:5,lift:1.5,step:10});
    if(outside) {
      ribbonMesh=null;renderer.remove_layer(RIBBON_ID);ribbonRenderer=null;
      $('#ribbon-status').textContent='선 일부가 표시 지형 범위 밖입니다. 지점을 되돌리거나 지형 레이어를 켜 주세요.';
      updateRenderStats(true);map.triggerRepaint();return;
    }
    ribbonDirty=false;ribbonRenderer=null;
  }
  if(!ribbonMesh?.length) {
    renderer.remove_layer(RIBBON_ID);ribbonRenderer=null;updateRenderStats(true);map.triggerRepaint();return;
  }
  if(ribbonRenderer!==renderer) {
    renderer.update_layer(RIBBON_ID,ribbonMesh,1,true);ribbonRenderer=renderer;
  }
  renderer.set_layer_visible(RIBBON_ID,ribbonVisible);updateRenderStats(true);map.triggerRepaint();
}
function updateRibbonControls() {
  $('#ribbon-card').hidden=!drawing&&ribbonPoints.length===0;
  $('#ribbon-start').textContent=drawing?'선 그리기 중':'지형 위 3D 선 그리기';
  $('#ribbon-start').setAttribute('aria-pressed',String(drawing));
  $('#basemap').classList.toggle('drawing',drawing);
  $('#ribbon-distance').textContent=formatDistance(pathDistance(ribbonPoints));
  $('#ribbon-points').textContent=ribbonPoints.length+'개 지점 · 수평 직선 거리';
  $('#ribbon-status').textContent=drawing
    ?(ribbonPoints.length?'지도를 클릭하면 다음 지점을 연결합니다.':'지도에서 첫 지점을 클릭하세요.')
    :'그리기를 마쳤습니다. 선은 지형 레이어 변경에 맞춰 다시 연결됩니다.';
  $('#ribbon-undo').disabled=!ribbonPoints.length;
  $('#ribbon-clear').disabled=!ribbonPoints.length;
  $('#ribbon-finish').disabled=!drawing;
  $('#ribbon-visible').checked=ribbonVisible;
}
$('#ribbon-start').addEventListener('click',()=>{
  if(!gpuReady()){notice('3D 표시가 준비된 뒤 선을 그릴 수 있습니다.');return;}
  drawing=true;heightPopup?.remove();heightPopup=null;selectionPanelOpen=false;updateBuildingSelection();
  panel('#settings','#settings-toggle',false);updateRibbonControls();
});
$('#ribbon-finish').addEventListener('click',()=>{drawing=false;updateRibbonControls();});
$('#ribbon-undo').addEventListener('click',()=>{ribbonPoints.pop();ribbonDirty=true;syncRibbon();});
$('#ribbon-clear').addEventListener('click',()=>{ribbonPoints=[];ribbonDirty=true;syncRibbon();});
$('#ribbon-visible').addEventListener('change',event=>{ribbonVisible=event.target.checked;syncRibbon();});
function updateTerrainInfo() {
  if(!terrainSampler&&!citySampler)return;
  const center=map.getCenter(),sample=heightAt(center.lng,center.lat);
  $('#surface-height').textContent=sample.value===null?'제공 범위 밖':'약 '+Math.round(sample.value)+' m';
  $('#height-label').textContent=sample.urban?'지면 추정':'표면 고도';
  $('#raw-surface').hidden=!sample.urban||sample.raw===null;
  $('#raw-surface').textContent='원본 표면 약 '+Math.round(sample.raw)+' m';
  $('#terrain-location').textContent=focusedPeak?focusedPeak.name+' 주변 · 지도 중심':'지도 중심 지점';
  $('#terrain-coordinate').textContent=center.lat.toFixed(5)+'° N, '+center.lng.toFixed(5)+'° E';
  const buildingsVisible=layers.some(layer=>layer.id==='buildings'&&layer.selected&&layer.state==='ready');
  $('#terrain-mode').textContent=sample.urban?(buildingsVisible?'도시 지형 위 건물':'도시 지형')+(contoursVisible?' · 등고선 5m 간격':' · 등고선 꺼짐'):terrainEnabled()?'산·지형 입체 표시 중':'입체 지형 꺼짐';
}
function demSource(id,path,bounds) {
  if(map.getSource(id))return;
  map.addSource(id,{type:'raster-dem',tiles:[new URL('./data/'+path+'/{z}/{x}/{y}.png',location.href).href.replaceAll('%7B','{').replaceAll('%7D','}')],
    tileSize:256,minzoom:10,maxzoom:13,encoding:'mapbox',bounds});
}
function setupCity(metadata,heights) {
  cityMetadata=metadata;citySampler=createTerrainSampler(metadata,heights);cityDemKeys=new Set(metadata.dem_tile_keys);
  demSource('city-surface-dem','city-dem',metadata.combined_bounds);
  demSource('city-only-dem','city-only-dem',metadata.bounds);
  $('#terrain-card').hidden=false;$('#city-view').hidden=false;
  $('#terrain-attribution').textContent=metadata.attribution;
}
function setupTerrain(metadata,heights) {
  terrainSampler=createTerrainSampler(metadata,heights);
  demSource('surface-dem','dem',metadata.bounds);
  $('#terrain-card').hidden=false;
  $('#terrain-attribution').textContent=metadata.attribution;
  $('#mountain-shortcuts').replaceChildren();
  for(const name of ['산1','산2','산3']) {
    const peak=metadata.peaks.find(peak=>peak.name===name);if(!peak)continue;
    const button=document.createElement('button');button.textContent=name;button.type='button';
    button.setAttribute('aria-label',name+' 입체 지형으로 이동');
    button.addEventListener('click',()=>{
      focusedPeak=peak;
      const terrain=layers.find(layer=>layer.id==='terrain');
      if(!terrain.selected){selectLayer(layers,'terrain',true);renderer.set_layer_visible(terrain.gpuId,true);updateLayerControl(terrain);syncTerrain();}
      map.easeTo({center:[peak.lon,peak.lat],zoom:13.6,pitch:65,bearing:-25,duration:reducedMotion?0:900});
      updateTerrainInfo();
    });
    $('#mountain-shortcuts').append(button);
  }
  updateTerrainInfo();
}
function updateSky() {
  if(mapReady&&!document.hidden)map.setSky(skyAt());
}
setInterval(updateSky,60000);
document.addEventListener('visibilitychange',updateSky);
function resizeOverlay() {
  const target=map.getCanvas();
  const {width,height}=qualityDimensions(target.width,target.height,QUALITY_PRESETS[renderQuality].scale,renderer?.max_texture_dimension()??8192);
  if(canvas.width!==width||canvas.height!==height) {
    canvas.width=width;canvas.height=height;renderer?.resize(width,height);
  }
}
function updateRenderStats(force=false) {
  const now=performance.now();
  if(!force&&(now-lastStatsUpdate<300||$('#settings').hidden))return;
  lastStatsUpdate=now;
  if(!renderer||overlayFailed){$('#render-stats').textContent='3D 레이어 준비 중';return;}
  const [bytes,totalVertices,visibleVertices,totalLayers,visibleLayers,samples,allocations,reusedWrites]=renderer.stats();
  const span=frameStamps.at(-1)-frameStamps[0];
  const fps=frameStamps.length>1&&span>0?Math.round((frameStamps.length-1)*1000/span):0;
  const submit=submitTimes.length?submitTimes.reduce((a,b)=>a+b,0)/submitTimes.length:0;
  $('#render-stats').textContent=samples+'× MSAA · '+canvas.width+' × '+canvas.height+'\n'+
    '활성 정점 '+visibleVertices.toLocaleString()+' / '+totalVertices.toLocaleString()+'\n'+
    '정점 버퍼 '+(bytes/1048576).toFixed(1)+' MiB · 레이어 '+visibleLayers+'/'+totalLayers+'\n'+
    '버퍼 생성 '+allocations+'회 · 재사용 갱신 '+reusedWrites+'회\n'+
    (map.isMoving()&&fps?'화면 갱신 약 '+fps+' fps':'화면 요청 시 갱신')+' · 제출 CPU '+submit.toFixed(2)+' ms';
}
function recordFrame(start) {
  const now=performance.now();
  if(now-(frameStamps.at(-1)??0)>500){frameStamps=[];submitTimes=[];}
  frameStamps.push(now);frameStamps=frameStamps.filter(time=>now-time<=1000);
  submitTimes.push(now-start);if(submitTimes.length>90)submitTimes.shift();
  updateRenderStats();
}
$('#render-quality').addEventListener('change',event=>{
  const next=event.target.value;if(!QUALITY_PRESETS[next])return;
  renderQuality=next;
  try{if(renderer&&!overlayFailed){renderer.set_sample_count(QUALITY_PRESETS[next].samples);resizeOverlay();}}
  catch(error){recoverRenderer(error);}
  map.triggerRepaint();updateRenderStats(true);
});
function setBasemap(next) {
  basemap=next;
  map.setLayoutProperty('normal','visibility',next==='normal'?'visible':'none');
  map.setLayoutProperty('satellite','visibility',next==='satellite'?'visible':'none');
  for(const [id,type] of [['#normal-map','normal'],['#satellite-map','satellite']]) {
    $(id).classList.toggle('active',next===type);$(id).setAttribute('aria-pressed',String(next===type));
  }
  $('#message').hidden=true;
  if(tileErrors.get(next))notice('배경지도 연결이 원활하지 않습니다. 잠시 후 다시 전환해 주세요.');
  map.triggerRepaint();
}
function updateViewControls() {
  const tilted=map.getPitch()>1;
  for(const [id,active] of [['#view-2d',!tilted],['#view-3d',tilted]]) {
    $(id).classList.toggle('active',active);$(id).setAttribute('aria-pressed',String(active));
  }
  $('#pitch').value=String(Math.round(map.getPitch()));$('#pitch-value').value=Math.round(map.getPitch())+'°';
  $('#compass').style.transform='rotate('+(-map.getBearing())+'deg)';
}
function coverage() {
  const n=data.extent_m;
  const ring=[[-n,-n],[n,-n],[n,n],[-n,n],[-n,-n]].map(([x,z])=>localToLngLat(x,z,CENTER));
  const feature={type:'Feature',properties:{},geometry:{type:'Polygon',coordinates:[ring]}};
  if(map.getSource('coverage')){map.getSource('coverage').setData(feature);return;}
  map.addSource('coverage',{type:'geojson',data:feature});
  map.addLayer({id:'coverage-outline',type:'line',source:'coverage',layout:{visibility:'none'},
    paint:{'line-color':'#1675ee','line-width':2,'line-dasharray':[3,2],'line-opacity':.75}});
}
function invalidateGroundMeshes() {
  // A retried ground layer may provide a new sampler for every elevated mesh.
  for(const layer of layers)layer.variants=new Map();
}
function loadLayer(layer) {
  if(layer.loadPromise)return layer.loadPromise;
  if(overlayFailed||!renderer)return Promise.resolve();
  layer.state='loading';updateLayerControl(layer);updateStatus();
  layer.loadPromise=(async()=>{
    try {
      const {metadata,mesh,grid}=await readLayerData(layer);
      layer.flatMesh=mesh;layer.metadata=metadata;layer.variants=new Map();
      if(layer.id==='buildings') {
        data=metadata;coverage();
        const known=new Set(data.buildings.map(building=>building.id));
        for(const id of selectedBuildings)if(!known.has(id))selectedBuildings.delete(id);
        buildingCandidates=buildingCandidates.filter(id=>known.has(id));
      }
      if(layer.id==='terrain'){setupTerrain(metadata,grid);invalidateGroundMeshes();}
      if(layer.id==='city'){setupCity(metadata,grid);invalidateGroundMeshes();}
      layer.state='ready';syncTerrain();
    }catch(error){
      layer.state='error';if(layer.meshUploaded&&renderer&&!overlayFailed)renderer.set_layer_visible(layer.gpuId,false);
      if(layer.id==='terrain'){terrainSampler=null;$('#mountain-shortcuts').replaceChildren();invalidateGroundMeshes();}
      if(layer.id==='city'){citySampler=null;$('#city-view').hidden=true;invalidateGroundMeshes();}
      syncTerrain();
      notice(layer.label+' 레이어를 불러오지 못했습니다. 레이어 목록에서 다시 불러올 수 있습니다.');
      console.error('3D layer '+layer.id+':',error);
    }finally{
      layer.loadPromise=null;updateLayerControl(layer);updateStatus();map.triggerRepaint();
    }
  })();
  return layer.loadPromise;
}
rendererLifecycle=createRendererLifecycle({
  async create() {
    if(!navigator.gpu)throw new Error('WebGPU unavailable');
    rendererModule??=await import('./pkg/korea_map.js?v=rust-instances-20261012');
    wasmReady??=rendererModule.default({module_or_path:new URL('./pkg/korea_map_bg.wasm?v=rust-instances-20261012',import.meta.url)}).catch(error=>{wasmReady=undefined;throw error;});await wasmReady;
    resizeOverlay();return rendererModule.MapRenderer.create(canvas);
  },
  install(next) {
    renderer=next;overlayFailed=false;
    renderer.set_sample_count(QUALITY_PRESETS[renderQuality].samples);resizeOverlay();
    syncTerrain();
  },
  dispose(previous) {
    try{previous.dispose();}finally{if(renderer===previous)renderer=null;previous.free();}
  },
  onState(state,error) {
    $('#renderer-restart').disabled=state==='starting'||state==='recovering';
    if(state==='starting'||state==='recovering') {
      renderer=null;overlayFailed=true;canvas.hidden=true;lastCamera=null;
      for(const layer of layers)updateLayerControl(layer);
      if(rendererInitialized)notice('3D 표시를 다시 초기화하는 중입니다.',true);
    }else if(state==='ready') {
      overlayFailed=false;canvas.hidden=false;renderRetries=0;frameStamps=[];submitTimes=[];
      for(const layer of layers)updateLayerControl(layer);
      if(rendererInitialized)notice('3D 표시를 복원했습니다.');
      rendererInitialized=true;
      updateRenderStats(true);updateStatus();map.triggerRepaint();
    }else if(state==='failed')failOverlay(error);
  }
});
function recoverRenderer(error) {
  void rendererLifecycle.recover(error).catch(()=>{});
}
function gpuReady() {
  if(!renderer||overlayFailed)return false;
  if(renderer.is_device_lost()){recoverRenderer(new Error('WebGPU device lost'));return false;}
  return true;
}
$('#renderer-restart').addEventListener('click',async()=>{
  try{await rendererLifecycle.restart();await Promise.all(layers.filter(layer=>layer.state!=='ready').map(loadLayer));}
  catch{/* The lifecycle reports the final failure in the map UI. */}
});
setInterval(()=>{
  if(renderer&&!overlayFailed&&renderer.is_device_lost())recoverRenderer(new Error('WebGPU device lost'));
},2000);
map.on('load',async()=>{
  mapReady=true;$('#loading').hidden=true;updateStatus();updateSky();
  try {
    // The hook supplies the same Mercator camera that draws the raster tiles.
    // Every mesh is drawn by Rust/wgpu, with an independent depth pass per layer.
    map.addLayer({
      id:'wgpu-overlays',type:'custom',renderingMode:'3d',
      render(_gl,args) {
        if(overlayFailed||!renderer)return;
        const uniforms=new Float32Array(20);
        uniforms.set(overlayMatrix(args.defaultProjectionData.mainMatrix,CENTER));
        lastCamera=uniforms.slice(0,16);
        try{
          resizeOverlay();
          const start=performance.now();
          if(renderer.render(uniforms)){renderRetries=0;rendererLifecycle.confirmFrame();recordFrame(start);}
          else if(++renderRetries<4)map.triggerRepaint();
        }catch(error){recoverRenderer(error);}
      }
    });
    await rendererLifecycle.start();
    await Promise.all(layers.map(loadLayer));
  }catch(error){if(!overlayFailed)failOverlay(error);}
});
map.on('error',event=>{
  if(event.sourceId==='normal'||event.sourceId==='satellite') {
    tileErrors.set(event.sourceId,true);
    if(event.sourceId===basemap)notice('배경지도 연결이 원활하지 않습니다. 잠시 후 다시 시도해 주세요.');
  }else console.error('Map:',event.error);
});
map.on('resize',()=>{resizeOverlay();map.triggerRepaint();});
map.on('move',()=>{updateViewControls();updateStatus();updateTerrainInfo();});
map.on('dragstart',()=>{focusedPeak=null;});
map.on('click',event=>{
  heightPopup?.remove();heightPopup=null;
  if(drawing) {
    if(!gpuReady()){notice('3D 표시를 복원한 뒤 계속 그릴 수 있습니다.');return;}
    if(ribbonPoints.length>=MAX_RIBBON_POINTS){notice('한 선은 최대 '+MAX_RIBBON_POINTS+'개 지점까지 연결합니다.');return;}
    if(displayedGround(event.lngLat.lng,event.lngLat.lat)===null){notice('선은 현재 표시 지형의 제공 범위 안에서 그릴 수 있습니다.');return;}
    ribbonPoints.push([event.lngLat.lng,event.lngLat.lat]);ribbonDirty=true;syncRibbon();return;
  }
  const buildingLayer=layers.find(layer=>layer.id==='buildings');
  if(lastCamera&&buildingLayer.selected&&buildingLayer.state==='ready'&&buildingLayer.uploadedMesh) {
    const canvas=map.getCanvas();
    const hits=pickBuildings(buildingLayer.uploadedMesh,lastCamera,event.point,{width:canvas.clientWidth,height:canvas.clientHeight});
    if(hits.length) {
      const byId=new Set(data.buildings.map(building=>building.id));
      buildingCandidates=hits.map(hit=>hit.id).filter(id=>byId.has(id));
      if(buildingCandidates.length) {
        const id=buildingCandidates[0];
        if(selectedBuildings.has(id))selectedBuildings.delete(id);else selectedBuildings.add(id);
        selectionPanelOpen=true;updateBuildingSelection();return;
      }
    }
  }
  if(!terrainSampler&&!citySampler)return;
  const sample=heightAt(event.lngLat.lng,event.lngLat.lat);
  const content=document.createElement('div');content.className='elevation-popup';
  const title=document.createElement('strong');title.textContent=sample.value===null?'고도 제공 범위 밖':(sample.urban?'지면 추정 약 ':'표면 고도 약 ')+Math.round(sample.value)+' m';
  const note=document.createElement('p');note.textContent=sample.urban
    ?'Copernicus GLO-30 기반 지면 추정 · EGM2008\n'+(sample.raw===null?'원본 표면 자료 없음':'원본 표면 약 '+Math.round(sample.raw)+' m')+' · 정밀 측량값 아님'
    :'Copernicus GLO-30 · EGM2008\n나무·건물 표면을 포함한 근사 고도';
  content.append(title,note);
  heightPopup=new maplibre.Popup({closeButton:true,closeOnClick:true,maxWidth:'260px'}).setLngLat(event.lngLat).setDOMContent(content).addTo(map);
});
$('#city-view').addEventListener('click',()=>{
  focusedPeak=null;
  for(const id of ['city','buildings']) {
    const layer=layers.find(layer=>layer.id===id);
    if(layer.state==='ready'){selectLayer(layers,id,true);updateLayerControl(layer);}
  }
  syncTerrain();
  map.easeTo({center:[CENTER.lon,CENTER.lat],zoom:15.3,pitch:65,bearing:-25,duration:reducedMotion?0:700});
});
map.on('idle',()=>{tileErrors.delete(basemap);updateStatus();});
$('#normal-map').addEventListener('click',()=>setBasemap('normal'));
$('#satellite-map').addEventListener('click',()=>setBasemap('satellite'));
const duration=reducedMotion?0:500;
$('#view-2d').addEventListener('click',()=>map.easeTo({pitch:0,bearing:0,duration}));
$('#view-3d').addEventListener('click',()=>map.easeTo({pitch:45,duration}));
$('#zoom-in').addEventListener('click',()=>map.zoomIn({duration:reducedMotion?0:250}));
$('#zoom-out').addEventListener('click',()=>map.zoomOut({duration:reducedMotion?0:250}));
$('#north').addEventListener('click',()=>map.easeTo({bearing:0,duration}));
$('#home').addEventListener('click',()=>{focusedPeak=null;map.easeTo({center:[CENTER.lon,CENTER.lat],zoom:16.1,pitch:45,bearing:0,duration});});
$('#pitch').addEventListener('input',event=>map.setPitch(Number(event.target.value)));
$('#transparency').addEventListener('input',event=>{
  const value=Number(event.target.value),layer=layers.find(layer=>layer.id==='buildings');
  setLayerTransparency(layer,value);
});
$('#show-coverage').addEventListener('change',event=>{
  if(map.getLayer('coverage-outline'))map.setLayoutProperty('coverage-outline','visibility',event.target.checked?'visible':'none');
});
function panel(id,button,open) {$(id).hidden=!open;$(button).setAttribute('aria-expanded',String(open));}
$('#settings-toggle').addEventListener('click',()=>{panel('#settings','#settings-toggle',$('#settings').hidden);updateRenderStats(true);});
$('#settings-close').addEventListener('click',()=>panel('#settings','#settings-toggle',false));
$('#info-toggle').addEventListener('click',()=>panel('#info','#info-toggle',$('#info').hidden));
$('#info-close').addEventListener('click',()=>panel('#info','#info-toggle',false));
document.addEventListener('keydown',event=>{if(event.key==='Escape'){drawing=false;updateRibbonControls();panel('#settings','#settings-toggle',false);panel('#info','#info-toggle',false);selectionPanelOpen=false;updateBuildingSelection();}});

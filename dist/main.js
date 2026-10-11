import * as maplibre from './vendor/maplibre-gl.mjs';
import {overlayMatrix,localToLngLat} from './projection.js';
import {skyAt} from './sky.js';
import {createLayerStates,selectLayer} from './layers.js';
import {createTerrainSampler,elevateMesh} from './terrain.js';
const $=s=>document.querySelector(s);
const CENTER={lon:126.9779692,lat:37.5662952};
const canvas=$('#overlays');
const layers=createLayerStates();
const reducedMotion=window.matchMedia('(prefers-reduced-motion: reduce)').matches;
let renderer=null,overlayFailed=false,mapReady=false,basemap='normal',data=null;
let terrainSampler=null,focusedPeak=null;
let renderRetries=0,noticeTimer;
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
  input.checked=layer.selected;input.disabled=layer.state!=='ready';
  row.classList.toggle('active',layer.selected&&layer.state==='ready');
  row.querySelector('small').textContent=layer.state==='loading'?'불러오는 중':layer.state==='error'?'불러오기 실패':layer.detail;
}
for(const layer of layers) {
  const row=document.createElement('label');row.className='layer-choice';
  const input=document.createElement('input');input.type='checkbox';input.id='layer-'+layer.id;
  input.setAttribute('aria-label',layer.label);
  input.checked=layer.selected;input.disabled=true;
  const icon=document.createElement('span');icon.className='layer-icon';icon.textContent=layer.icon;icon.style.backgroundColor=layer.color;
  icon.setAttribute('aria-hidden','true');
  const text=document.createElement('span');text.className='layer-name';text.append(document.createTextNode(layer.label),document.createElement('small'));
  row.append(input,icon,text);$('#layer-list').append(row);updateLayerControl(layer);
  input.addEventListener('change',()=>{
    selectLayer(layers,layer.id,input.checked);renderer?.set_layer_visible(layer.gpuId,layer.selected);
    if(layer.id==='terrain')syncTerrain();
    updateLayerControl(layer);updateStatus();map.triggerRepaint();
  });
}
function failOverlay(error) {
  overlayFailed=true;canvas.hidden=true;
  for(const layer of layers){layer.state='error';updateLayerControl(layer);}
  if(mapReady&&map.getTerrain())map.setTerrain(null);
  $('#loading').hidden=true;updateStatus();
  notice(!navigator.gpu
    ? '3D 레이어는 WebGPU를 지원하는 브라우저에서 사용할 수 있습니다. 배경지도는 계속 사용할 수 있습니다.'
    : '3D 레이어를 불러오지 못했습니다. 페이지를 새로고침해 주세요. 배경지도는 계속 사용할 수 있습니다.',true);
  console.error('3D overlays:',error);
}
let map;
try {map=new maplibre.Map({
  container:'basemap',center:[CENTER.lon,CENTER.lat],zoom:16.1,pitch:45,bearing:0,
  minZoom:7,maxZoom:19,maxPitch:80,pixelRatio:Math.min(window.devicePixelRatio||1,2),
  renderWorldCopies:false,attributionControl:false,fadeDuration:0,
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
function syncTerrain() {
  if(!terrainSampler)return;
  map.setTerrain(terrainEnabled()?{source:'surface-dem',exaggeration:1}:null);
  for(const layer of layers.filter(layer=>layer.id!=='terrain'&&layer.state==='ready')) {
    if(!layer.elevatedMesh)layer.elevatedMesh=elevateMesh(layer,terrainSampler);
    renderer.upload_layer(layer.gpuId,terrainEnabled()?layer.elevatedMesh:layer.flatMesh,layer.opacity,layer.emissive);
    renderer.set_layer_visible(layer.gpuId,layer.selected);
  }
  updateTerrainInfo();map.triggerRepaint();
}
function updateTerrainInfo() {
  if(!terrainSampler)return;
  const center=map.getCenter(),value=terrainSampler.geographic(center.lng,center.lat);
  $('#surface-height').textContent=value===null?'제공 범위 밖':'약 '+Math.round(value)+' m';
  $('#terrain-location').textContent=focusedPeak?focusedPeak.name+' 주변 · 지도 중심':'지도 중심 지점';
  $('#terrain-coordinate').textContent=center.lat.toFixed(5)+'° N, '+center.lng.toFixed(5)+'° E';
  $('#terrain-mode').textContent=terrainEnabled()?'산·지형 입체 표시 중':'입체 표시 꺼짐 · 고도 정보 사용 가능';
}
function setupTerrain(metadata,heights) {
  terrainSampler=createTerrainSampler(metadata,heights);
  map.addSource('surface-dem',{type:'raster-dem',tiles:[new URL('./data/dem/{z}/{x}/{y}.png',location.href).href.replaceAll('%7B','{').replaceAll('%7D','}')],
    tileSize:256,minzoom:10,maxzoom:13,encoding:'mapbox',bounds:metadata.bounds});
  $('#terrain-card').hidden=false;
  $('#terrain-attribution').textContent=metadata.attribution;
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
  const target=map.getCanvas(),width=target.width,height=target.height;
  if(canvas.width!==width||canvas.height!==height) {
    canvas.width=width;canvas.height=height;renderer?.resize(width,height);
  }
}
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
  map.addSource('coverage',{type:'geojson',data:{type:'Feature',properties:{},geometry:{type:'Polygon',coordinates:[ring]}}});
  map.addLayer({id:'coverage-outline',type:'line',source:'coverage',layout:{visibility:'none'},
    paint:{'line-color':'#1675ee','line-width':2,'line-dasharray':[3,2],'line-opacity':.75}});
}
map.on('load',async()=>{
  mapReady=true;$('#loading').hidden=true;updateStatus();updateSky();
  try {
    if(!navigator.gpu)throw new Error('WebGPU unavailable');
    const module=await import('./pkg/korea_map.js');
    await module.default();resizeOverlay();renderer=await module.MapRenderer.create(canvas);
    // The hook supplies the same Mercator camera that draws the raster tiles.
    // Every mesh is drawn by Rust/wgpu, with an independent depth pass per layer.
    map.addLayer({
      id:'wgpu-overlays',type:'custom',renderingMode:'3d',
      render(_gl,args) {
        if(overlayFailed)return;
        resizeOverlay();
        const uniforms=new Float32Array(20);
        uniforms.set(overlayMatrix(args.defaultProjectionData.mainMatrix,CENTER));
        try{
          if(renderer.render(uniforms)){renderRetries=0;}
          else if(++renderRetries<4)map.triggerRepaint();
          else throw new Error('WebGPU surface unavailable');
        }catch(error){failOverlay(error);}
      }
    });
    await Promise.all(layers.map(async layer=>{
      try {
        const [jsonResponse,meshResponse]=await Promise.all([fetch(layer.metadataUrl),fetch(layer.meshUrl)]);
        if(!jsonResponse.ok||!meshResponse.ok)throw new Error('Layer data unavailable');
        const [metadata,bytes]=await Promise.all([jsonResponse.json(),meshResponse.arrayBuffer()]);
        layer.flatMesh=new Float32Array(bytes);
        renderer.upload_layer(layer.gpuId,layer.flatMesh,layer.opacity,layer.emissive);
        layer.meshUploaded=true;
        renderer.set_layer_visible(layer.gpuId,layer.selected);
        layer.metadata=metadata;layer.state='ready';
        if(layer.id==='buildings'){data=metadata;coverage();}
        if(layer.id==='terrain') {
          const response=await fetch('./data/terrain-grid.bin');
          if(!response.ok)throw new Error('Terrain elevation grid unavailable');
          setupTerrain(metadata,new Float32Array(await response.arrayBuffer()));
        }
        if(terrainSampler)syncTerrain();
      }catch(error){
        layer.state='error';if(layer.meshUploaded)renderer.set_layer_visible(layer.gpuId,false);
        if(layer.id==='terrain'){terrainSampler=null;$('#terrain-card').hidden=true;if(map.getTerrain())map.setTerrain(null);}
        notice(layer.label+' 레이어를 불러오지 못했습니다. 다른 레이어는 계속 사용할 수 있습니다.');
        console.error('3D layer '+layer.id+':',error);
      }
      updateLayerControl(layer);updateStatus();map.triggerRepaint();
    }));
  }catch(error){failOverlay(error);}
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
  if(!terrainSampler)return;
  const height=terrainSampler.geographic(event.lngLat.lng,event.lngLat.lat);
  const content=document.createElement('div');content.className='elevation-popup';
  const title=document.createElement('strong');title.textContent=height===null?'고도 제공 범위 밖':'표면 고도 약 '+Math.round(height)+' m';
  const note=document.createElement('p');note.textContent='Copernicus GLO-30 · EGM2008\n나무·건물 표면을 포함한 근사 고도';
  content.append(title,note);
  new maplibre.Popup({closeButton:true,closeOnClick:true,maxWidth:'260px'}).setLngLat(event.lngLat).setDOMContent(content).addTo(map);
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
  layer.opacity=1-value/100;
  if(layer.state==='ready')renderer.set_layer_opacity(layer.gpuId,layer.opacity);
  $('#transparency-value').value=value+'%';map.triggerRepaint();
});
$('#show-coverage').addEventListener('change',event=>{
  if(map.getLayer('coverage-outline'))map.setLayoutProperty('coverage-outline','visibility',event.target.checked?'visible':'none');
});
function panel(id,button,open) {$(id).hidden=!open;$(button).setAttribute('aria-expanded',String(open));}
$('#settings-toggle').addEventListener('click',()=>panel('#settings','#settings-toggle',$('#settings').hidden));
$('#settings-close').addEventListener('click',()=>panel('#settings','#settings-toggle',false));
$('#info-toggle').addEventListener('click',()=>panel('#info','#info-toggle',$('#info').hidden));
$('#info-close').addEventListener('click',()=>panel('#info','#info-toggle',false));
document.addEventListener('keydown',event=>{if(event.key==='Escape'){panel('#settings','#settings-toggle',false);panel('#info','#info-toggle',false);}});

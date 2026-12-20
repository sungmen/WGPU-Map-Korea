import {datasetUrl} from './resources.js?v=retry-limits';

export function disposeNationalDataset({stream,runtime,atlas}) {
  try{stream?.dispose();}
  finally{try{runtime?.free();}finally{atlas?.free();}}
}

export function prepareNationalDataset({module,manifest,dataset,base,renderer,createStream,allowSubway=true}) {
  if(manifest?.datasetId!==dataset)throw new Error('요청한 데이터와 목록의 식별자가 다릅니다.');
  const subwayAvailable=Boolean(manifest.subway?.length);
  if(!allowSubway&&(subwayAvailable||manifest.subwayStationsUrl!=null))throw new Error('공개판에 지하철이 포함된 데이터 목록을 사용할 수 없습니다.');
  const count=manifest.canonicalBuildings;
  if(!Number.isSafeInteger(count)||count<0)throw new Error('건물 개수 명세가 유효하지 않습니다.');
  const filesHref=manifest.filesUrl?datasetUrl(base,manifest.filesUrl):null;
  const regions=Object.keys(manifest.previewCoverage?.regions??{});
  const sources=manifest.buildingSources;
  if(manifest.buildingCoverage==='gis-osm'&&!(typeof sources?.region==='string'&&/^[\p{L}\p{N} ]{1,20}$/u.test(sources.region)
    &&[sources.gis,sources.osm].every(n=>Number.isSafeInteger(n)&&n>=0)&&sources.gis+sources.osm===count))
    throw new Error('건물 출처 명세가 유효하지 않습니다.');
  const buildingDetail=manifest.buildingCoverage==='seoul-vworld'
    ?`서울 ${count.toLocaleString()}개 · 브이월드 외곽선`
    :manifest.buildingCoverage==='gis-osm'
    ?`${sources.region} ${count.toLocaleString()}개 · GIS ${sources.gis.toLocaleString()} + OSM 보완 ${sources.osm.toLocaleString()} 외곽선`
    :regions.length
      ?`수록 ${count.toLocaleString()}개 · 전국 기본 · ${regions.join('·')} 상세`
      :`전국 ${count.toLocaleString()}개 · 원본 외곽선 · 가까이서 선택`;
  const prepared={filesHref,buildingDetail,subwayAvailable};
  try{
    prepared.runtime=new module.KoreaRuntime();
    prepared.atlas=new module.GroundAtlas();
    prepared.runtime.register_manifest_json(JSON.stringify(manifest));
    prepared.stream=createStream(prepared.runtime,prepared.atlas);
    if(renderer)prepared.stream.install(renderer);
    return prepared;
  }catch(error){
    disposeNationalDataset(prepared);
    throw error;
  }
}

// A style can accept a custom layer before its external raster tiles finish.
// Keep one renderer/data startup, but reinstall the overlay after a style swap.
export function connectNationalStartup({map,install,start,complete=()=>{},isClosed=()=>false,onError=()=>{}}) {
  let disposed=false,operation=null;
  const active=()=>!disposed&&!isClosed();
  function onStyleLoad() {
    if(!active())return;
    try {
      install();
      operation??=Promise.resolve().then(()=>active()?start():undefined)
        .then(()=>{if(active())complete();})
        .catch(error=>{if(active())onError(error);});
    }catch(error){onError(error);}
  }
  map.on('style.load',onStyleLoad);
  return {dispose(){if(disposed)return;disposed=true;map.off('style.load',onStyleLoad);}};
}

// The JS module namespace exists before its asynchronous WASM initialization.
// A ready renderer is the barrier: its creation has already awaited WASM.
export function createReadyFrameHandler({isClosed,isReady,capture,draw,onError}) {
  return (...args)=>{
    if(isClosed())return;
    try {
      if(!isReady())return;
      capture(...args);
      draw();
    }catch(error){onError(error);}
  };
}

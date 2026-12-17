import test from 'node:test';
import assert from 'node:assert/strict';
import {connectNationalStartup,createReadyFrameHandler,disposeNationalDataset,prepareNationalDataset} from '../dist/beta_3/startup.js';
import {createRendererLifecycle} from '../dist/renderer-lifecycle.js';

const deferred=()=>{let resolve,reject;const promise=new Promise((yes,no)=>{resolve=yes;reject=no;});return {promise,resolve,reject};};
const flush=()=>new Promise(resolve=>setImmediate(resolve));
function fakeMap() {
  const events=new Map();
  return {
    rasterReady:false,
    on(name,handler){if(!events.has(name))events.set(name,new Set());events.get(name).add(handler);},
    off(name,handler){events.get(name)?.delete(handler);},
    fire(name){for(const handler of events.get(name)??[])handler();}
  };
}

function fakeDatasetStartup() {
  const events=[],renderer={};
  const options={dataset:'local',base:'https://maps.example.test/data/local/',renderer,
    manifest:{datasetId:'local',canonicalBuildings:12,filesUrl:'files.json'},
    module:{
      KoreaRuntime:class {
        constructor(){events.push('runtime');}
        register_manifest_json(raw){assert.equal(JSON.parse(raw).datasetId,'local');events.push('manifest');}
        free(){events.push('free runtime');}
      },
      GroundAtlas:class {
        constructor(){events.push('atlas');}
        free(){events.push('free atlas');}
      }
    },
    createStream:()=>{
      events.push('stream');
      return {
        install(value){assert.equal(value,renderer);events.push('install');},
        dispose(){events.push('dispose stream');}
      };
    }
  };
  return {events,options};
}

test('a Seoul GIS dataset is described by its building source instead of a national coverage',()=>{
  const {options}=fakeDatasetStartup();
  const ready=prepareNationalDataset({...options,manifest:{...options.manifest,canonicalBuildings:695789,buildingCoverage:'seoul-vworld'}});
  assert.equal(ready.buildingDetail,'서울 695,789개 · 브이월드 외곽선');
  disposeNationalDataset(ready);
});

test('a GIS dataset supplemented from OSM names both sources and its region',()=>{
  const {options}=fakeDatasetStartup();
  const manifest={...options.manifest,canonicalBuildings:705478,buildingCoverage:'gis-osm',
    buildingSources:{region:'서울',gis:695789,osm:9689}};
  const ready=prepareNationalDataset({...options,manifest});
  assert.equal(ready.buildingDetail,'서울 705,478개 · GIS 695,789 + OSM 보완 9,689 외곽선');
  disposeNationalDataset(ready);
  for(const buildingSources of [undefined,{region:'서울',gis:695789,osm:9688},{region:'<b>서울</b>',gis:695789,osm:9689},
    {region:'서울',gis:-1,osm:705479},{region:'서울',gis:695789.5,osm:9688.5}]){
    const {events,options:fresh}=fakeDatasetStartup();
    assert.throws(()=>prepareNationalDataset({...fresh,manifest:{...manifest,buildingSources}}),/건물 출처/);
    assert.deepEqual(events,[]);
  }
});

test('an invalid manifest is rejected before startup reserves any native dataset resources',()=>{
  const {events,options}=fakeDatasetStartup();
  const {manifest}=options;
  assert.throws(()=>prepareNationalDataset({...options,manifest:{...manifest,datasetId:'other'}}),/식별자/);
  assert.throws(()=>prepareNationalDataset({...options,manifest:{...manifest,filesUrl:'../files.json'}}),/자료 경로/);
  assert.throws(()=>prepareNationalDataset({...options,manifest:{...manifest,canonicalBuildings:null}}),/건물 개수/);
  assert.deepEqual(events,[]);
  const ready=prepareNationalDataset(options);
  assert.equal(ready.filesHref,'https://maps.example.test/data/local/files.json');
  assert.match(ready.buildingDetail,/전국 12개/);
  disposeNationalDataset(ready);
  assert.deepEqual(events,['runtime','atlas','manifest','stream','install','dispose stream','free runtime','free atlas']);
});

test('failed renderer installation releases every provisional owner before a dataset retry',()=>{
  const {events,options}=fakeDatasetStartup();
  assert.throws(()=>prepareNationalDataset({...options,createStream:()=>{
    const stream=options.createStream();
    stream.install=()=>{throw new Error('lost renderer');};
    return stream;
  }}),/lost renderer/);
  assert.deepEqual(events,['runtime','atlas','manifest','stream','dispose stream','free runtime','free atlas']);
});

test('public startup rejects previously hosted manifests with subway resources',()=>{
  const {events,options}=fakeDatasetStartup();
  const {manifest}=options;
  for(const fields of [{subway:[{key:'subway:0'}]},{subway:[],subwayStationsUrl:'subway/stations.json'}]) {
    assert.throws(()=>prepareNationalDataset({...options,allowSubway:false,manifest:{...manifest,...fields}}),/공개판에 지하철/);
  }
  assert.deepEqual(events,[]);
  const publicDataset=prepareNationalDataset({...options,allowSubway:false,manifest:{...manifest,subway:[]}});
  assert.equal(publicDataset.subwayAvailable,false);
  disposeNationalDataset(publicDataset);
  const localDataset=prepareNationalDataset({...options,manifest:{...manifest,subway:[{key:'subway:0'}]}});
  assert.equal(localDataset.subwayAvailable,true);
  disposeNationalDataset(localDataset);
});

test('national initialization starts from style readiness while raster sources never finish',async()=>{
  const map=fakeMap(),calls=[];
  const startup=connectNationalStartup({map,install:()=>calls.push('overlay'),
    start:async()=>{calls.push('renderer');calls.push('manifest');},complete:()=>calls.push('repaint')});
  map.fire('sourcedata');await flush();assert.deepEqual(calls,[]);
  map.fire('style.load');await flush();
  assert.equal(map.rasterReady,false);
  assert.deepEqual(calls,['overlay','renderer','manifest','repaint']);
  startup.dispose();
});

test('repeated style readiness reinstalls the overlay without restarting renderer or data',async()=>{
  const map=fakeMap(),loading=deferred();let installs=0,starts=0,completed=0;
  const startup=connectNationalStartup({map,install:()=>installs++,start:()=>{starts++;return loading.promise;},complete:()=>completed++});
  map.fire('style.load');map.fire('style.load');await flush();
  assert.equal(installs,2);assert.equal(starts,1);assert.equal(completed,0);
  loading.resolve();await flush();map.fire('style.load');await flush();
  assert.equal(installs,3);assert.equal(starts,1);assert.equal(completed,1);
  startup.dispose();
});

test('rendering during delayed WASM initialization cannot call exported camera functions',async()=>{
  const wasm=deferred(),module={mercator_from_lng_lat(){if(!initialized)throw new TypeError('WASM is not initialized');coordinates++;}};
  let initialized=false,coordinates=0,draws=0;const errors=[];
  const lifecycle=createRendererLifecycle({create:async()=>{await wasm.promise;initialized=true;return {};}});
  const frame=createReadyFrameHandler({isClosed:()=>false,isReady:()=>lifecycle.state==='ready',
    capture:()=>module.mercator_from_lng_lat(),draw:()=>draws++,onError:error=>errors.push(error)});
  const starting=lifecycle.start();await flush();frame();frame();
  assert.equal(typeof module.mercator_from_lng_lat,'function');
  assert.equal(coordinates,0);assert.equal(draws,0);assert.deepEqual(errors,[]);
  wasm.resolve();await starting;frame();assert.equal(coordinates,1);assert.equal(draws,1);
  await lifecycle.dispose();
});

test('failed initialization does not run camera exports and manual recovery enables drawing',async()=>{
  let broken=true,captures=0,draws=0;const failures=[];
  const lifecycle=createRendererLifecycle({create:()=>{if(broken)throw new Error('WASM download failed');return {};}});
  const frame=createReadyFrameHandler({isClosed:()=>false,isReady:()=>lifecycle.state==='ready',
    capture:()=>captures++,draw:()=>draws++,onError:error=>failures.push(error)});
  await assert.rejects(lifecycle.start(),/WASM download failed/);frame();assert.equal(captures,0);
  broken=false;await lifecycle.restart();frame();assert.equal(captures,1);assert.equal(draws,1);assert.deepEqual(failures,[]);
  await lifecycle.dispose();
});

test('camera or GPU errors enter the same recovery path without escaping the custom render callback',()=>{
  const errors=[];let captureFails=true,draws=0;
  const frame=createReadyFrameHandler({isClosed:()=>false,isReady:()=>true,
    capture:()=>{if(captureFails)throw new Error('camera failed');},draw:()=>{draws++;throw new Error('GPU failed');},onError:error=>errors.push(error.message)});
  assert.doesNotThrow(()=>frame());assert.equal(draws,0);
  captureFails=false;assert.doesNotThrow(()=>frame());assert.equal(draws,1);
  assert.deepEqual(errors,['camera failed','GPU failed']);
});

test('closing during deferred startup ignores completion and all later map and render events',async()=>{
  const map=fakeMap(),loading=deferred();let closed=false,installs=0,starts=0,completed=0,captures=0;
  const startup=connectNationalStartup({map,isClosed:()=>closed,install:()=>installs++,
    start:()=>{starts++;return loading.promise;},complete:()=>completed++});
  const frame=createReadyFrameHandler({isClosed:()=>closed,isReady:()=>true,capture:()=>captures++,draw:()=>{},onError:assert.fail});
  map.fire('style.load');await flush();closed=true;startup.dispose();startup.dispose();
  loading.resolve();await flush();map.fire('style.load');frame();
  assert.equal(installs,1);assert.equal(starts,1);assert.equal(completed,0);assert.equal(captures,0);
});

test('closing before a scheduled startup prevents allocation and late failures are ignored',async()=>{
  const map=fakeMap();let starts=0;const errors=[];
  const startup=connectNationalStartup({map,install:()=>{},start:()=>starts++,onError:error=>errors.push(error)});
  map.fire('style.load');startup.dispose();await flush();assert.equal(starts,0);
  const failure=deferred(),second=connectNationalStartup({map,install:()=>{},start:()=>failure.promise,onError:error=>errors.push(error)});
  map.fire('style.load');await flush();second.dispose();failure.reject(new Error('late shutdown error'));await flush();
  assert.deepEqual(errors,[]);
});

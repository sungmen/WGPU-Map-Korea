// Reproducible browser-only instrumentation. Production assets are never edited.
// PLAYWRIGHT_MODULE may point to an installed playwright-core/index.mjs.
import {readFile,writeFile,mkdir,rename} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {resolve,dirname} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
import os from 'node:os';
import {benchmarkConfig,classifySample,requestIssue,verifyServedAssets,withBenchmarkBrowser} from './lib/national-benchmark-support.mjs';

const root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const config=benchmarkConfig(process.env),{base}=config;
// BENCH_DATASET benchmarks another dataset folder served at /data/korea/<id>/ and opens
// it with ?dataset=; BENCH_MANIFEST is the local manifest the served one must match.
const dataset=process.env.BENCH_DATASET??'korea-261009-footprint-v3';
if(!/^[a-zA-Z0-9_-]{1,80}$/.test(dataset))throw new Error('BENCH_DATASET must be a dataset folder name');
const manifestFile=process.env.BENCH_MANIFEST??`../data/south-korea/derived/beta_3/${dataset}/manifest.json`;
const appUrl=base+'/beta_3/'+(process.env.BENCH_DATASET?'?dataset='+dataset:'');
const isExternalRequest=url=>['http:','https:'].includes(url.protocol)&&url.origin!==base;
const output=resolve(process.env.BENCH_OUTPUT??resolve(root,'reports',`national-movement-${new Date().toISOString().replaceAll(':','-')}`));
const playwright=process.env.PLAYWRIGHT_MODULE??'playwright-core';
const {chromium}=await import(playwright.startsWith('/')?pathToFileURL(playwright).href:playwright);
const read=name=>readFile(resolve(root,name),'utf8');
const probe=await read('scripts/lib/national-movement-probe.js');
const originalMain=await read('dist/beta_3/main.js'),originalStream=await read('dist/beta_3/stream.js');
function replaceOnce(source,needle,replacement){
  if(source.split(needle).length!==2)throw new Error(`Instrumentation anchor must occur once: ${needle.slice(0,80)}`);
  return source.replace(needle,replacement);
}
let main=replaceOnce(originalMain,'await wasmReady;scope.signal.throwIfAborted();return module;',`await wasmReady;scope.signal.throwIfAborted();
  if(!window.__nationalTimed){window.__nationalTimed=true;
    const wrap=(target,name,phase)=>{const original=target[name];if(!original)return;target[name]=function(...args){const startedAt=performance.now();try{return original.apply(this,args);}finally{window.__nationalBenchTimings.push({phase,startedAt,durationMs:performance.now()-startedAt});}};};
    for(const name of ['plan_view_json','admit_overview_json','register_candidates_json','register_node_json','register_ground'])wrap(module.KoreaRuntime.prototype,name,'runtime.'+name);
    wrap(module.GroundAtlas.prototype,'anchor_footprints','ground.anchor_footprints');
    wrap(module.FootprintMesh,'from_packed','mesh.import_footprint');
    for(const name of ['from_indexed_surface','from_indexed_packed','from_packed'])wrap(module.CpuMesh,name,'mesh.'+name);
    for(const name of ['update_cpu_footprints','upload_cpu_layer'])wrap(module.MapRenderer.prototype,name,'gpu.'+name);
  }return module;`);
main=replaceOnce(main,'renderMisses=0;lifecycle.confirmFrame();','renderMisses=0;lifecycle.confirmFrame();window.__nationalBench?.frame();');
// Remove configured raster sources before map creation for every run.
main=replaceOnce(main,'const map=new maplibre.Map({',
  'for(const id of Object.keys(sources))delete sources[id];\nconst map=new maplibre.Map({');
main+=`\n${probe.replace('export function installNationalMovementProbe','function installNationalMovementProbe')}\nwindow.__nationalBenchTimings=[];\ninstallNationalMovementProbe({map,getStream:()=>stream,getRuntime:()=>runtime,getCamera:()=>camera,getRenderer:()=>renderer,metrics,places:PLACES,getModule:()=>module});\nwindow.__nationalMap=map;window.__nationalPlaces=PLACES;\n`;
let stream=replaceOnce(originalStream,'function applyFrame(plan,currentView) {','let benchDisplayed=null,benchRevision=0;\n  function applyFrame(plan,currentView) {\n    benchDisplayed=null;benchRevision++;');
stream=replaceOnce(stream,'transport={fetchPageBytes,fetchCompressed,decodePayload}',`transport=Object.fromEntries(Object.entries({fetchPageBytes,fetchCompressed,decodePayload}).map(([name,original])=>[name,async(...args)=>{const startedAt=performance.now();try{return await original(...args);}finally{window.__nationalBenchTimings.push({phase:'transport.'+name+'Elapsed',startedAt,durationMs:performance.now()-startedAt});}}]))`);
stream=replaceOnce(stream,'    get hasPlan(){return lastPlan!==null;},',`    benchmarkState(){return {revision:benchRevision,pending:pending.size,plan:lastPlan,admission:lastAdmission};},
    displayedBuildings(){
      if(benchDisplayed)return benchDisplayed;
      const shown=new Map();
      for(const key of lastPlan?.renderResources??[]){
        const resource=resources.get(key);if(!resource?.footprint||!resource.layerVisible||!resource.visibleCount||resource.installedRenderer!==renderer||!resource.shownIds)continue;
        // The anchored mesh and parsed metadata are freed after upload; read the drawn ids and their details.
        const actual=resource.shownIds,{ids,globalIds}=resource.footprintDetails,chunk=lastAdmission?.chunks.find(item=>item.key===key);
        const roofIds=new Set((chunk?.indices??[]).filter((_,i)=>chunk.roofOnly[i]).map(i=>ids[i]));
        for(let i=0;i<ids.length;i++)if(actual.has(ids[i])){const lod=roofIds.has(ids[i])?'roof':'full';if(shown.get(globalIds[i])!=='full')shown.set(globalIds[i],lod);}
      }
      return benchDisplayed=Array.from(shown,([globalId,lod])=>({globalId,lod}));
    },
    get hasPlan(){return lastPlan!==null;},`);

const errors=[],failedRequests=[],httpFailures=[],events=[],rows=[];
const report={createdAt:new Date().toISOString(),host:{platform:os.platform(),release:os.release(),arch:os.arch(),cpu:os.cpus()[0]?.model,memoryBytes:os.totalmem()},browser:null,viewport:{width:1440,height:1000,deviceScaleFactor:1},base,dataset,appUrl,method:{animationMs:800,quietWindowMs:350,timeoutMs:30000,renderMilestone:'successful CPU submission; not GPU completion or pixel presentation',cache:'fresh browser context; Playwright routing disables browser HTTP cache; app cache retained within a tour; OS cache not flushed',background:'no raster sources; measures the terrain and building pipeline',instrumentation:'test-only routed JS; served originals verified against checkout before run; WASM and dataset unchanged'},sourceSha256:{},rows,errors,failedRequests,httpFailures,events,plannedSamples:process.env.BENCH_SMOKE==='1'?1:config.rounds*15};
const save=async()=>{const temporary=resolve(output,'results.json.tmp');await writeFile(temporary,JSON.stringify(report,null,2)+'\n');await rename(temporary,resolve(output,'results.json'));};
await mkdir(output,{recursive:true});
// Existing evidence must survive an accidental rerun with the same output path.
await writeFile(resolve(output,'results.json'),JSON.stringify({...report,runStatus:'preparing'},null,2)+'\n',{flag:'wx'});
report.probeSha256=createHash('sha256').update(probe).digest('hex');
await withBenchmarkBrowser({report,save,
  async prepare(){
    const files=['dist/beta_3/index.html','dist/beta_3/style.css','dist/beta_3/main.js','dist/beta_3/stream.js','dist/beta_3/resources.js','dist/beta_3/camera-frame.js','dist/beta_3/performance.js','dist/beta_3/startup.js','dist/beta_3/control-sync.js','dist/renderer-lifecycle.js','dist/quality.js','dist/sky.js','dist/vendor/maplibre-gl.css','dist/vendor/maplibre-gl.mjs','dist/pkg/korea_map.js','dist/pkg/korea_map_bg.wasm',manifestFile];
    const assets=[];
    for(const file of files){const sha256=createHash('sha256').update(await readFile(resolve(root,file))).digest('hex');report.sourceSha256[file]=sha256;
      assets.push({file,sha256,path:file.startsWith('dist/')?'/'+file.slice(5):`/data/korea/${dataset}/manifest.json`});}
    report.servedAssets=await verifyServedAssets(assets,base);await save();
  },
  launch:()=>chromium.launch({headless:process.env.BENCH_HEADLESS==='1',executablePath:process.env.CHROME_PATH??'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',args:['--disable-background-timer-throttling','--disable-renderer-backgrounding','--disable-backgrounding-occluded-windows']})
},async browser=>{
  report.browser=browser.version();
  const context=await browser.newContext({viewport:{width:1440,height:1000},deviceScaleFactor:1,reducedMotion:'no-preference',serviceWorkers:'block'});
  await context.route(url=>url.origin===base&&url.pathname==='/beta_3/main.js',route=>route.fulfill({status:200,contentType:'text/javascript',body:main}));
  await context.route(url=>url.origin===base&&url.pathname==='/beta_3/stream.js',route=>route.fulfill({status:200,contentType:'text/javascript',body:stream}));
  await context.route(isExternalRequest,route=>route.abort('blockedbyclient'));
  for(let round=1;round<=config.rounds;round++){
    const page=await context.newPage();
    let action='national-initial',eventCursor=events.length;
    const record=issue=>{const event={round,action,at:new Date().toISOString(),...issue};events.push(event);return event;};
    page.on('request',request=>{const url=new URL(request.url());if(isExternalRequest(url))record({kind:'unexpected-external-request',url:url.href,fatal:true});});
    page.on('pageerror',error=>errors.push(record({kind:'pageerror',fatal:true,message:String(error),stack:error.stack})));
    page.on('console',message=>{if(message.type()==='error')errors.push(record({kind:'console',message:message.text(),fatal:message.text().startsWith('Korea 3D')}));});
    page.on('requestfailed',request=>failedRequests.push(record(requestIssue({kind:'requestfailed',url:request.url(),error:request.failure()?.errorText},base))));
    page.on('response',response=>{if(response.status()>=400)httpFailures.push(record(requestIssue({kind:'http',url:response.url(),status:response.status()},base)));});
    await page.goto(appUrl,{waitUntil:'domcontentloaded',timeout:30000});
    await page.waitForFunction(()=>window.__nationalBench,null,{timeout:15000});
    if(round===1)report.gpu=await page.evaluate(async()=>{const a=await navigator.gpu?.requestAdapter();return a?{...Object.fromEntries(['vendor','architecture','device','description','isFallbackAdapter'].map(k=>[k,a.info?.[k]??a[k]??null])),userAgent:navigator.userAgent}:null;});
    const collect=async(label)=>{
      const result=await page.evaluate(()=>window.__nationalBench.wait({timeoutMs:30000}));
      const issues=events.slice(eventCursor),classification=classifySample(result,issues);
      rows.push({...result,round,label,issues,...classification});await save();
      console.log(JSON.stringify({round,label,timedOut:result.timedOut,sceneReadyMs:result.sceneReadyMs,settledMs:result.settledMs,firstNewMs:result.firstNewMs,firstDestinationMs:result.firstDestinationMs,moveendMs:result.moveendMs,counts:result.counts}));
      if(round===1&&['national-initial','seoul','busan','jeju','seoul-pan-east','national-return'].includes(label))await page.screenshot({path:resolve(output,label+'.png')});
      if(!classification.valid){await page.screenshot({path:resolve(output,`failed-${round}-${label}.png`)});throw new Error(`Invalid sample: round ${round} ${label}: ${classification.validationErrors.join(', ')}; remaining route skipped`);}
    };
    await collect('national-initial');
    if(process.env.BENCH_SMOKE==='1'){await page.close();break;}
    const move=async(label,place,offset)=>{
      action=label;eventCursor=events.length;
      await page.evaluate(({label,place,offset})=>{
        window.__nationalBench.begin(label);
        const map=window.__nationalMap;
        if(offset)map.panBy(offset,{duration:800});
        else map.easeTo({...window.__nationalPlaces[place],duration:800});
      },{label,place,offset});
      await collect(label);
    };
    for(const place of ['seoul','local','busan','daejeon','gwangju','jeju','ulleung','dokdo','baengnyeong'])await move(place,place);
    await move('seoul-revisit','seoul');
    await move('seoul-pan-east',null,[600,0]);
    await move('seoul-pan-south',null,[0,450]);
    await move('seoul-pan-back',null,[-600,-450]);
    await move('national-return','korea');
    await page.close();
  }
  if(events.some(event=>event.fatal))throw new Error('Fatal runtime or local asset error occurred outside the sample collection window');
});

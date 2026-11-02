// Browser regression: external raster requests and WASM initialization are held
// independently. No request is sent to an external tile provider.
import assert from 'node:assert/strict';
import {readFile,mkdir,writeFile} from 'node:fs/promises';
import {dirname,resolve} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';

const root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const base=process.env.BENCH_URL??'http://127.0.0.1:8091';
const output=resolve(process.env.BENCH_OUTPUT??resolve(root,'reports',`national-startup-${new Date().toISOString().replaceAll(':','-')}`));
const modulePath=process.env.PLAYWRIGHT_MODULE??'playwright-core';
const {chromium}=await import(modulePath.startsWith('/')?pathToFileURL(modulePath).href:modulePath);
const original=await readFile(resolve(root,'dist/beta_3/main.js'),'utf8');
const main=original+`\nlet checkMapLoaded=false;map.on('load',()=>{checkMapLoaded=true;});
window.__startupCheck={map,snapshot:()=>({mapLoaded:checkMapLoaded,mapReady,rendererReady:ready(),hasManifest:!!manifest,hasMatrix:!!matrix,
  buildings:(stream?.stats.overviewCount??0)+(stream?.stats.detailCount??0),pending:stream?.stats.pending??null,
  opacity:{...opacity},quality,pitch:map.getPitch(),gpu:renderer?Array.from(renderer.stats()):null})};\n`;
const gate=()=>{let release;const promise=new Promise(resolve=>{release=resolve;});return {promise,release};};
const wasm=gate(),raster=gate();let browser,page,wasmRequested=false,rasterRequests=0;
const errors=[],report={startedAt:new Date().toISOString(),checks:[],errors};
await mkdir(output,{recursive:true});
await writeFile(resolve(output,'startup.json'),JSON.stringify({...report,status:'preparing'},null,2)+'\n',{flag:'wx'});
try{
  browser=await chromium.launch({headless:process.env.BENCH_HEADLESS==='1',executablePath:process.env.CHROME_PATH??'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'});
  const context=await browser.newContext({viewport:{width:1440,height:1000},deviceScaleFactor:1});
  await context.route('https://tile.openstreetmap.org/**',async route=>{rasterRequests++;await raster.promise;await route.abort().catch(()=>{});});
  await context.route('**/beta_3/main.js*',route=>route.fulfill({status:200,contentType:'text/javascript',body:main}));
  await context.route('**/pkg/korea_map_bg.wasm*',async route=>{wasmRequested=true;await wasm.promise;await route.continue().catch(()=>{});});
  page=await context.newPage();
  page.on('pageerror',error=>errors.push({message:String(error),stack:error.stack}));
  await page.goto(base+'/beta_3/',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>window.__startupCheck?.snapshot().mapReady,null,{timeout:10000});
  const deadline=Date.now()+10000;
  while(!wasmRequested&&Date.now()<deadline)await new Promise(resolve=>setTimeout(resolve,20));
  assert(wasmRequested,'WASM must start while raster requests remain pending');
  assert(rasterRequests>0,'the real raster source must have pending requests');
  await page.evaluate(async()=>{for(let i=0;i<15;i++){window.__startupCheck.map.triggerRepaint();await new Promise(requestAnimationFrame);}});
  const before=await page.evaluate(()=>window.__startupCheck.snapshot());
  assert.equal(before.mapLoaded,false);assert.equal(before.rendererReady,false);assert.equal(before.hasManifest,false);
  assert.equal(errors.length,0,'rendering before WASM is ready must not call native exports');
  report.checks.push({name:'pending-raster-and-wasm',passed:true,snapshot:before});
  wasm.release();
  await page.waitForFunction(()=>{const s=window.__startupCheck.snapshot();return s.rendererReady&&s.hasManifest&&s.buildings>0&&s.pending===0;},null,{timeout:15000});
  const after=await page.evaluate(()=>window.__startupCheck.snapshot());
  assert.equal(after.mapLoaded,false,'3D must render without the full map load event');
  assert.equal(errors.length,0);
  report.checks.push({name:'buildings-with-raster-still-pending',passed:true,snapshot:after});
  await page.evaluate(()=>{
    document.querySelector('#buildings-opacity').value='37';
    document.querySelector('#quality').value='economy';
    document.querySelector('#pitch').value='55';
    window.dispatchEvent(new PageTransitionEvent('pageshow',{persisted:false}));
  });
  await page.waitForFunction(()=>{const s=window.__startupCheck.snapshot();return s.quality==='economy'&&Math.abs(s.opacity.buildings-.63)<1e-6&&Math.abs(s.pitch-55)<1e-6&&s.gpu?.[5]===1;},null,{timeout:5000});
  report.checks.push({name:'restored-controls-match-renderer',passed:true,snapshot:await page.evaluate(()=>window.__startupCheck.snapshot())});
  assert.equal(errors.length,0);
  await page.screenshot({path:resolve(output,'raster-pending-buildings.png')});
  report.rasterRequests=rasterRequests;report.passed=true;
}catch(error){report.passed=false;report.error=String(error);report.lastSnapshot=await page?.evaluate(()=>window.__startupCheck?.snapshot()).catch(()=>null);throw error;}
finally{
  wasm.release();
  // Close pending requests with the context, without resuming external fetches.
  try{await browser?.close();}finally{raster.release();await writeFile(resolve(output,'startup.json'),JSON.stringify(report,null,2)+'\n');}
}
console.log(JSON.stringify({output,passed:report.passed,checks:report.checks.map(x=>x.name),errors:errors.length}));

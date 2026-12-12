// Compare the raster DEM boundary in a real MapLibre render. No external tiles.
// Usage: node scripts/check-national-dem-border.mjs CURRENT_BETA_3_URL [PREVIOUS_BETA_3_URL]
import {mkdir,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';
import {withBenchmarkBrowser} from './lib/national-benchmark-support.mjs';

const urls=process.argv.slice(2).map(raw=>{
  const url=new URL(raw);
  if(!['http:','https:'].includes(url.protocol)||!['127.0.0.1','localhost','[::1]'].includes(url.hostname)||
    url.username||url.password||url.search||url.hash||!url.pathname.endsWith('/beta_3/')){
    throw new Error('Each target must be a local beta_3/ URL');
  }
  return url;
});
if(!urls.length||urls.length>2)throw new Error('Pass the current beta_3/ URL and, optionally, the previous one');
const modulePath=process.env.PLAYWRIGHT_MODULE??'playwright-core';
const {chromium}=await import(modulePath.startsWith('/')?pathToFileURL(modulePath).href:modulePath);
const output=process.env.BENCH_OUTPUT;
if(!output)throw new Error('Set BENCH_OUTPUT to the report directory');
await mkdir(output,{recursive:true});
const report={passed:false,samples:[]};

const fixture=`<!doctype html><meta charset="utf-8">
<style>html,body,#map{margin:0;width:100%;height:100%;background:#dbe2da}</style>
<link rel="stylesheet" href="../vendor/maplibre-gl.css">
<div id="map"></div>
<script type="module">
import * as maplibre from '../vendor/maplibre-gl.mjs';
import {createTerrainDrape} from './terrain-drape.js';
import {GRID_SIZE,tileCoordinates} from './terrain-data.js';
const z=13,x=6984,y=3176;
const center=new maplibre.MercatorCoordinate((x+1)/2**z,(y+.55)/2**z,0).toLngLat();
const map=new maplibre.Map({container:'map',center,zoom:14.1,pitch:46,bearing:0,
  attributionControl:false,renderWorldCopies:false,pixelRatio:1,
  style:{version:8,sources:{},layers:[{id:'ground-color',type:'background',paint:{'background-color':'#b9caae'}}]}});
await map.once('load');
const scope=new AbortController();
const drape=createTerrainDrape({map,maplibre,signal:scope.signal,
  getManifest:()=>({geographicBounds:[124,33,133,40]})});
const grid=(column,offset)=>{
  const {bounds,side}=tileCoordinates(z+'/'+column+'/'+y);
  const heights=new Float32Array(GRID_SIZE**2);
  for(let row=0;row<GRID_SIZE;row++){
    const v=row/(GRID_SIZE-1);
    const mercatorY=bounds[1]+v*side;
    const mercatorScale=Math.cosh(Math.PI*(1-2*mercatorY))/(2*Math.PI*6371008.8);
    for(let col=0;col<GRID_SIZE;col++){
      const u=column-x+col/(GRID_SIZE-1);
      const height=200+offset+130*Math.sin(Math.PI*v)**2+42*Math.cos(Math.PI*u/2);
      heights[row*GRID_SIZE+col]=height*mercatorScale;
    }
  }
  return {bounds,key:'terrain:'+z+'/'+column+'/'+y,heights,validity:new Uint8Array(heights.length).fill(1)};
};
const east=grid(x+1,0);
const sourceId='national-dem';
const loads=[];
map.on('sourcedata',e=>{
  if(e.sourceId!==sourceId||!e.tile?.dem)return;
  const {z,x,y}=e.coord.canonical;
  loads.push([z,x,y]);
});
drape.setEnabled(true,[grid(x,-100),east]);
map.addLayer({id:'relief',type:'hillshade',source:sourceId,paint:{
  'hillshade-exaggeration':.85,'hillshade-shadow-color':'#2b4a42',
  'hillshade-highlight-color':'#fcfcf3','hillshade-accent-color':'#536958'}});
const snapshot=()=>{
  const tiles=map.style.tileManagers[sourceId]?._inViewTiles.getAllTiles()??[];
  const demAt=column=>tiles.find(tile=>{
    const c=tile.tileID.canonical;
    return c.z===z&&c.x===column&&c.y===y&&tile.dem;
  })?.dem;
  const west=demAt(x),east=demAt(x+1);
  if(!west||!east)return null;
  const row=Math.floor(west.dim/2);
  return {westEdge:west.get(west.dim-1,row),eastPadding:east.get(-1,row),
    eastEdge:east.get(0,row),eastLoads:loads.filter(([level,column,line])=>level===z&&column===x+1&&line===y).length,
    center:map.getCenter().toArray(), moving:map.isMoving()};
};
window.demBorder={snapshot,update(){drape.setEnabled(true,[grid(x,0),east]);}};
</script>`;

const macChrome='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
await withBenchmarkBrowser({report,
  save:()=>writeFile(join(output,'dem-border.json'),JSON.stringify(report,null,2)+'\n',{flag:'wx'}),
  launch:()=>chromium.launch({headless:process.env.BENCH_HEADLESS==='1',
    executablePath:process.env.CHROME_PATH??(process.platform==='darwin'?macChrome:undefined)})},
async browser=>{
  report.browser=browser.version();
  for(const [index,target] of urls.entries()){
    const label=index?'previous':'current';
    const page=await browser.newPage({viewport:{width:1120,height:730},deviceScaleFactor:1,serviceWorkers:'block'});
    const errors=[];
    const sample={label,url:target.href,errors,passed:false};
    report.samples.push(sample);
    try{
      const fixtureUrl=new URL('__dem-border-test.html',target);
      page.on('pageerror',error=>errors.push(String(error)));
      await page.route(url=>url.origin!==target.origin,route=>route.abort());
      await page.route(fixtureUrl.href,route=>route.fulfill({contentType:'text/html',body:fixture}));
      await page.goto(fixtureUrl.href);
      await page.waitForFunction(()=>{
        const state=window.demBorder?.snapshot();
        return state&&Math.abs(state.westEdge-state.eastPadding)<.15;
      },null,{timeout:15000});
      sample.initial=await page.evaluate(()=>window.demBorder.snapshot());
      await page.evaluate(()=>window.demBorder.update());
      await page.waitForFunction(before=>{
        const state=window.demBorder.snapshot();
        return state&&state.westEdge>before.westEdge+90;
      },sample.initial,{timeout:15000});
      await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
      sample.final=await page.evaluate(()=>window.demBorder.snapshot());
      sample.screenshot=join(output,'dem-border-'+label+'.png');
      await page.screenshot({path:sample.screenshot});
      const {westEdge,eastPadding,eastEdge,eastLoads,moving,center}=sample.final;
      sample.repaired=Math.abs(westEdge-eastPadding)<.15&&Math.abs(westEdge-eastEdge)<.3;
      sample.passed=errors.length===0&&sample.repaired===(index===0)&&eastLoads===sample.initial.eastLoads&&
        !moving&&center.every((coordinate,axis)=>coordinate===sample.initial.center[axis]);
    }catch(error){sample.error=String(error);}
    finally{await page.close();}
  }
  report.passed=report.samples.every(sample=>sample.passed);
});
if(!report.passed)process.exitCode=1;

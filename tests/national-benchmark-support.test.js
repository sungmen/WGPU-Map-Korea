import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {benchmarkConfig,classifySample,requestIssue,verifyServedAssets,withBenchmarkBrowser,summarizeBenchmark,summaryCsv} from '../scripts/lib/national-benchmark-support.mjs';

const row=overrides=>({label:'cached',round:1,settled:true,timedOut:false,firstNewMs:null,firstDestinationMs:100,
  sceneReadyMs:100,settledMs:450,stableWindowMs:350,pending:0,usage:{network:0,decode:0},
  counts:{displayed:12,full:12,roof:0},blocked:{},phases:{},requestDelta:0,responseBytesDelta:0,...overrides});

test('benchmark options reject zero, invalid, fractional, and unbounded tours before browser launch',()=>{
  for(const value of ['0','-1','1.5','Infinity','nope','9007199254740992'])assert.throws(()=>benchmarkConfig({BENCH_ROUNDS:value}),/positive safe integer/);
  assert.deepEqual(benchmarkConfig({BENCH_ROUNDS:'2',BENCH_URL:'http://localhost:8091/'}),{rounds:2,base:'http://localhost:8091'});
  for(const url of ['file:///tmp/map','https://example.com/path','http://user:pass@localhost/'])assert.throws(()=>benchmarkConfig({BENCH_URL:url}));
  assert.deepEqual(benchmarkConfig({BENCH_BACKGROUND:'off'}),benchmarkConfig());
  for(const value of ['on','false'])assert.throws(()=>benchmarkConfig({BENCH_BACKGROUND:value}),/only BENCH_BACKGROUND=off/);
});

test('cached frames and budget-limited coverage are valid without a new canonical building',()=>{
  assert.equal(classifySample(row()).valid,true);
  assert.equal(classifySample(row({blocked:{tile:'budget'}})).sampleStatus,'budget-limited');
  assert.equal(classifySample(row({counts:{displayed:0}})).valid,false);
});

test('settled missing resources or runtime errors never count as successful timing samples',()=>{
  assert.deepEqual(classifySample(row({blocked:{tile:'failed:404'}})).validationErrors,['failed-resource']);
  assert.equal(classifySample(row(),[{kind:'pageerror',message:'WASM is not ready'}]).valid,false);
  assert.equal(classifySample(row(),[{kind:'http',fatal:true,status:404}]).valid,false);
  assert.equal(classifySample(row({stableWindowMs:undefined})).valid,false);
});

test('local HTTP failures, expected cancellation, icons, and external raster failures are distinct',()=>{
  const base='http://localhost:8091';
  assert.equal(requestIssue({kind:'http',url:base+'/data/korea/tile.gz',status:404},base).fatal,true);
  assert.equal(requestIssue({kind:'requestfailed',url:base+'/data/korea/tile.gz',error:'net::ERR_FAILED'},base).fatal,true);
  assert.equal(requestIssue({kind:'requestfailed',url:base+'/data/korea/tile.gz',error:'net::ERR_ABORTED'},base).fatal,false);
  assert.equal(requestIssue({kind:'http',url:base+'/favicon.ico',status:404},base).scope,'auxiliary');
  const external=requestIssue({kind:'http',url:'https://tile.openstreetmap.org/1/1/1.png',status:429},base);
  assert.equal(external.scope,'background');assert.equal(external.fatal,false);
});

test('served asset preflight detects wrong checkout bytes and records actual response digests',async()=>{
  const bytes=new TextEncoder().encode('expected wasm'),sha256=createHash('sha256').update(bytes).digest('hex');
  const assets=[{file:'dist/pkg/app.wasm',path:'/pkg/app.wasm',sha256}];
  const actual=await verifyServedAssets(assets,'http://localhost:8091',async()=>({ok:true,arrayBuffer:async()=>bytes.buffer}));
  assert.equal(actual['dist/pkg/app.wasm'].sha256,sha256);assert.equal(actual['dist/pkg/app.wasm'].byteLength,bytes.byteLength);
  await assert.rejects(()=>verifyServedAssets(assets,'http://localhost:8091',async()=>({ok:true,arrayBuffer:async()=>new Uint8Array([1]).buffer})),/differs from measured checkout/);
  await assert.rejects(()=>verifyServedAssets(assets,'http://localhost:8091',async()=>({ok:false,status:404})),/HTTP 404/);
});

test('browser closes after setup failure even when writing the failure report also fails',async()=>{
  const report={},calls=[];
  await assert.rejects(()=>withBenchmarkBrowser({report,
    launch:async()=>({close:async()=>calls.push('close')}),save:async()=>{calls.push('save');throw new Error('disk full');}},
    async()=>{throw new Error('context setup failed');}),error=>error instanceof AggregateError&&error.errors.length===2);
  assert.deepEqual(calls,['close','save']);assert.equal(report.runStatus,'incomplete');assert.match(report.runError,/context setup failed/);
});

test('preflight failure is recorded without launching a browser and successful runs close it',async()=>{
  const report={},calls=[];
  await assert.rejects(()=>withBenchmarkBrowser({report,prepare:async()=>{throw new Error('asset mismatch');},
    launch:async()=>{calls.push('launch');},save:async()=>calls.push('save')},async()=>{}),/asset mismatch/);
  assert.deepEqual(calls,['save']);assert.equal(report.runStatus,'incomplete');
  const success={};await withBenchmarkBrowser({report:success,save:async()=>calls.push('save-ok'),
    launch:async()=>({close:async()=>calls.push('close-ok')})},async()=>calls.push('run'));
  assert.equal(success.runStatus,'complete');assert.deepEqual(calls.slice(-3),['run','close-ok','save-ok']);
});

test('a browser close failure is saved as incomplete even after every measurement finished',async()=>{
  const report={};let saved;
  await assert.rejects(()=>withBenchmarkBrowser({report,save:async()=>{saved={...report};},
    launch:async()=>({close:async()=>{throw new Error('close failed');}})},async()=>{}),/close failed/);
  assert.equal(saved.runStatus,'incomplete');assert.equal(saved.cleanupError,'Error: close failed');
});

test('summaries retain incomplete-run evidence, exclude failures, and accept no-new-building samples',()=>{
  const summary=summarizeBenchmark({runStatus:'incomplete',runError:'third page failed',plannedSamples:45,
    rows:[row(),row({round:2,blocked:{tile:'failed:HTTP 404'}}),row({round:3,blocked:{tile:'budget'}})],errors:[],failedRequests:[]},'/tmp/results.json');
  assert.equal(summary.runStatus,'incomplete');assert.equal(summary.plannedSamples,45);
  assert.equal(summary.completed,2);assert.equal(summary.failed,1);
  assert.equal(summary.groups[0].firstNewMs.n,0);assert.equal(summary.groups[0].firstDestinationMs.n,2);
  assert.equal(summary.groups[0].budgetLimitedSamples,1);
  assert.deepEqual(summary.groups[0].invalidSamples,[{round:2,reasons:['failed-resource']}]);
});

test('late action errors still invalidate the matching raw sample and CSV labels are escaped',()=>{
  const sample=row({label:'city,"one"'});
  const summary=summarizeBenchmark({rows:[sample],events:[{round:1,action:sample.label,kind:'pageerror'}]},'report');
  assert.equal(summary.failed,1);assert.equal(summary.completed,0);
  assert.match(summaryCsv(summary),/"city,""one"""/);
});

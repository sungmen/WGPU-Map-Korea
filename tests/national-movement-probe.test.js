import test from 'node:test';
import assert from 'node:assert/strict';
import {installNationalMovementProbe} from '../scripts/lib/national-movement-probe.js';

function fixture() {
  let now=0,moving=false,repaints=0,nextTimer=0,displayReads=0,revision=0,statsReads=0,usageReads=0;
  const timers=new Map(),listeners=new Map(),target={__nationalBenchTimings:[]};
  const current={cameraRevision:1};
  const camera={current:()=>current,needsPlan:false};
  const usage={network:0,decode:0,cpuBytes:100};
  const counters={requests:0,responseBytes:0};
  let displayed=[],stats={plan:{renderNodes:['7/109/49'],blocked:{}},admission:{},pending:0,
    overviewCount:0,detailCount:0,resourceCount:1};
  const stream={get stats(){statsReads++;return stats;},displayedBuildings(){displayReads++;return displayed;},
    benchmarkState(){return {revision,pending:stats.pending,plan:stats.plan,admission:stats.admission};}};
  const map={isMoving:()=>moving,triggerRepaint(){repaints++;},
    on(name,fn){listeners.set(name,fn);},off(name){listeners.delete(name);},
    getCenter:()=>({lng:127,lat:37}),getZoom:()=>15,getPitch:()=>60,getBearing:()=>0};
  const probe=installNationalMovementProbe({map,target,clock:()=>now,
    setTimer(fn,delay){const id=++nextTimer;timers.set(id,{fn,at:now+delay});return id;},
    clearTimer:id=>timers.delete(id),
    getStream:()=>stream,getRuntime:()=>({usage_json:()=>{usageReads++;return JSON.stringify(usage);}}),getCamera:()=>camera,
    getRenderer:()=>({stats:()=>[100,0,40,1,1,4]}),getModule:()=>({wasm_memory_bytes:()=>1000}),
    metrics:{get stats(){return counters;}}});
  return {probe,target,usage,counters,camera,current,
    show(items){revision++;displayed=items;stats={...stats,plan:{...stats.plan},admission:{},
      overviewCount:items.filter(b=>b.lod==='roof').length,detailCount:items.filter(b=>b.lod==='full').length};},
    patch(values){revision++;stats={...stats,...values};},
    move(value){moving=value;listeners.get(value?'movestart':'moveend')?.();},
    tick(to){
      for(;;){const due=[...timers].filter(([,timer])=>timer.at<=to).sort((a,b)=>a[1].at-b[1].at)[0];
        if(!due)break;now=due[1].at;timers.delete(due[0]);due[1].fn();}
      now=to;
    },
    get repaints(){return repaints;},get displayReads(){return displayReads;},get timers(){return timers.size;},
    get listeners(){return listeners.size;},get statsReads(){return statsReads;},get usageReads(){return usageReads;}};
}
const full=id=>({globalId:id,lod:'full'});

test('navigation timing counts actual buildings and requires a final-camera plan',()=>{
  const f=fixture();
  f.tick(10);f.probe.frame();
  assert.equal(f.probe.snapshot().firstNewMs,null,'terrain work is not a building');
  f.show([full('a')]);f.camera.needsPlan=true;f.tick(30);f.probe.frame();
  assert.equal(f.probe.snapshot().firstNewMs,30);
  assert.equal(f.probe.snapshot().firstDestinationMs,null);
  f.camera.needsPlan=false;f.tick(60);f.probe.frame();
  assert.equal(f.probe.snapshot().firstDestinationMs,60);
  f.probe.dispose();
});

test('new building detection compares actual canonical IDs even when counts are unchanged',()=>{
  const f=fixture();f.show([full('old')]);f.tick(100);f.probe.begin('pan');
  f.move(true);f.tick(120);f.probe.frame();
  assert.equal(f.probe.snapshot().firstNewMs,null);
  f.show([full('new')]);f.tick(140);f.probe.frame();
  assert.equal(f.probe.snapshot().firstNewMs,40);
  f.tick(200);f.move(false);f.current.cameraRevision++;f.probe.frame();
  const result=f.probe.snapshot();
  assert.equal(result.firstDestinationMs,100);
  assert.equal(result.firstNewAfterMoveendMs,-60,'new buildings can arrive during animation');
  assert.deepEqual(result.counts,{baseline:1,displayed:1,newAtEnd:1,roof:0,full:1,overview:0,detail:1});
  assert.equal(result.movingFrameIntervals.count,2);
  assert.equal(result.maxMovingFrameIntervalMs,60);
  f.probe.dispose();
});

test('quiet-window expiry requests a final frame and does not itself mark rendering complete',async()=>{
  const f=fixture();f.show([full('a')]);f.tick(20);f.probe.frame();
  const pending=f.probe.wait();f.tick(370);
  assert.ok(f.repaints>=2);
  assert.equal(f.probe.snapshot().settled,false,'a timer is not a successful rendered frame');
  f.tick(380);f.probe.frame();
  const result=await pending;
  assert.equal(result.sceneReadyMs,20);
  assert.equal(result.settledMs,380);
  assert.equal(result.timedOut,false);
  assert.equal(f.timers,0);
  f.probe.dispose();assert.equal(f.listeners,0);
});

test('pending work and camera revision changes restart the stable window',()=>{
  const f=fixture();f.show([full('a')]);f.tick(10);f.probe.frame();
  f.tick(300);f.patch({pending:1});f.probe.frame();
  f.tick(400);f.patch({pending:0});f.probe.frame();
  f.tick(700);f.current.cameraRevision++;f.probe.frame();
  f.tick(1049);f.probe.frame();assert.equal(f.probe.snapshot().settled,false);
  f.tick(1050);f.probe.frame();assert.equal(f.probe.snapshot().sceneReadyMs,700);
  f.probe.dispose();
});

test('timeouts preserve failed or budget-limited evidence without claiming completion',async()=>{
  const f=fixture();f.patch({pending:1,plan:{renderNodes:[],blocked:{tile:'failed:missing'}}});
  f.usage.network=1;
  const pending=f.probe.wait({timeoutMs:100});f.tick(100);
  const result=await pending;
  assert.equal(result.timedOut,true);assert.equal(result.settled,false);
  assert.equal(result.firstNewMs,null);assert.equal(result.settledMs,null);
  assert.deepEqual(result.blocked,{tile:'failed:missing'});
  assert.equal(result.pending,1);assert.equal(result.usage.network,1);
  f.probe.dispose();
});

test('phase and transfer deltas belong to the active action and unchanged frames reuse ID scans',()=>{
  const f=fixture();f.show([full('a')]);f.counters.requests=5;f.counters.responseBytes=100;
  f.target.__nationalBenchTimings.push({phase:'plan',durationMs:500});
  f.tick(100);f.probe.begin('cached');const reads=f.displayReads;
  f.tick(110);f.probe.frame();f.tick(120);f.probe.frame();
  assert.equal(f.displayReads,reads);
  f.counters.requests+=2;f.counters.responseBytes+=300;
  f.target.__nationalBenchTimings.push({phase:'plan',durationMs:2},{phase:'plan',durationMs:4},{phase:'anchor',durationMs:3});
  const result=f.probe.snapshot();
  assert.equal(result.requestDelta,2);assert.equal(result.responseBytesDelta,300);
  assert.deepEqual(result.phases.plan,{count:2,total:6,median:2,p95:4,max:4});
  assert.equal(result.phases.anchor.total,3);
  assert.equal(result.wasmBytes,1000);
  f.probe.dispose();
});

test('budget-limited empty scenes can settle while first-building timings remain absent',()=>{
  const f=fixture();f.patch({plan:{renderNodes:['7/109/49'],blocked:{tile:'budget'}}});
  f.probe.frame();f.tick(350);f.probe.frame();
  const result=f.probe.snapshot();
  assert.equal(result.settled,true);assert.equal(result.firstDestinationMs,null);
  assert.equal(result.counts.displayed,0);assert.deepEqual(result.blocked,{tile:'budget'});
  f.probe.dispose();
});

test('steady frames and wait polling avoid stream scans, runtime serialization, and repeated ID scans',async()=>{
  const f=fixture();f.show([full('a')]);f.tick(10);f.probe.frame();
  const reads=f.displayReads;
  const pending=f.probe.wait();
  for(let at=20;at<=300;at+=10){f.tick(at);f.probe.frame();}
  assert.equal(f.displayReads,reads);
  assert.equal(f.statsReads,0);assert.equal(f.usageReads,0);
  f.tick(360);f.probe.frame();
  const result=await pending;
  assert.equal(result.settled,true);assert.equal(result.probeVersion,'revision-3');
  assert.equal(f.statsReads,1);assert.equal(f.usageReads,1);
  f.probe.dispose();
});

test('async work started before an action is reported separately from that action CPU or elapsed totals',()=>{
  const f=fixture();f.tick(100);f.probe.begin('new-action');
  f.target.__nationalBenchTimings.push({phase:'transport.fetchElapsed',startedAt:50,durationMs:80},
    {phase:'transport.fetchElapsed',startedAt:110,durationMs:20},
    {phase:'runtime.plan',startedAt:115,durationMs:2});
  f.tick(140);const result=f.probe.snapshot();
  assert.equal(result.phases['transport.fetchElapsed'].total,20);
  assert.equal(result.carryInPhases['transport.fetchElapsed'].total,80);
  assert.equal(result.phases['runtime.plan'].total,2);
  f.probe.dispose();
});

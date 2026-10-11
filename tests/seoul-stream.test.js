import test from 'node:test';
import assert from 'node:assert/strict';
import {createTileStream,visibleTiles} from '../dist/beta_2/tile-stream.js';
import {loadTogether} from '../dist/beta_2/async-load.js';

const tile=(id,x=0)=>({id,bounds:[x,0,x+10,10]});
const mesh=(triangles=1)=>({mesh:new Float32Array(triangles*30),metadata:{triangles}});
const view=(tiles,extra={})=>({tiles,bounds:[-100,-100,100,100],center:[5,5],...extra});
const flush=()=>new Promise(resolve=>setImmediate(resolve));
function deferred() {let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b;});return {promise,resolve,reject};}
function harness(options={}) {
  const uploads=[],removals=[],errors=[],loads=[];
  const stream=createTileStream({load:async(t,lod,signal)=>{loads.push({t,lod,signal});return mesh();},
    upload:(t,r,lod)=>uploads.push({t,r,lod}),remove:t=>removals.push(t),onError:e=>errors.push(e),...options});
  return {stream,uploads,removals,errors,loads};
}

test('paired download failures keep their real stream slot until the cancelled sibling settles',async()=>{
  const a=deferred(),b=deferred();let calls=0,siblingSignal;
  const {stream}=harness({maxConcurrent:1,load:(_tile,_lod,signal)=>{
    if(++calls>1)return mesh();
    return loadTogether([()=>a.promise,s=>{siblingSignal=s;return b.promise;}],signal).then(()=>mesh());
  }});
  stream.update(view([tile('a'),tile('b',10)]));await flush();a.reject(new Error('metadata missing'));await flush();
  assert.equal(siblingSignal.aborted,true);assert.equal(stream.stats.pending,1);assert.equal(calls,1);
  b.resolve(new Uint8Array(120));await stream.idle();
  assert.equal(calls,2);assert.equal(stream.stats.failed,1);assert.equal(stream.stats.active,1);assert.equal(stream.stats.pending,0);
});
test('terminal stream disposal suppresses late UI callbacks while still disposing resources and resolving idle',async()=>{
  const late=deferred();let freed=0,notifications=0;
  const {stream}=harness({load:()=>late.promise,onChange:()=>notifications++,disposeResource:()=>freed++});
  stream.update(view([tile('a')]));await flush();stream.dispose();const before=notifications;
  const idle=stream.idle();late.resolve(mesh());await idle;
  assert.equal(notifications,before);assert.equal(freed,1);assert.equal(stream.stats.cached,0);
});
test('teardown remove failures cannot notify a closed application or retain cache owners',async()=>{
  let errors=0,freed=0;
  const {stream}=harness({remove:()=>{throw new Error('lost GPU');},onError:()=>errors++,disposeResource:()=>freed++});
  stream.update(view([tile('a')]));await stream.idle();stream.dispose();
  assert.equal(errors,0);assert.equal(freed,1);assert.equal(stream.stats.cached,0);assert.equal(stream.stats.active,0);
});

test('viewport selection includes seams and prioritizes the nearest tiles within its count limit',()=>{
  const a=tile('a',0),b=tile('b',10),c=tile('c',20);
  assert.deepEqual(visibleTiles([c,b,a],[10,0,20,10],[15,5],2),[b,a]);
  assert.deepEqual(visibleTiles([a,b,c],[100,100,101,101],[100,100]),[]);
});

test('malformed and duplicate catalog tiles are rejected before loading',()=>{
  const {stream,loads}=harness();
  assert.throws(()=>stream.update(view([tile('a'),tile('a')])),/Duplicate/);
  assert.throws(()=>stream.update(view([{id:'x',bounds:[0,0,0,5]}])),/bounds/);
  assert.throws(()=>stream.update(view([tile('a')],{lod:'invalid'})),/LOD/);
  assert.throws(()=>stream.update(view([tile('a')],{center:[NaN,0]})),/viewport/);
  assert.equal(loads.length,0);
});

test('repeated camera updates neither duplicate requests nor reupload unchanged resources',async()=>{
  const pending=deferred(),loads=[],uploads=[];
  const {stream}=harness({load:(t,lod,signal)=>{loads.push(signal);return pending.promise;},upload:t=>uploads.push(t.id)});
  stream.update(view([tile('a')]));await flush();
  stream.update(view([tile('a')],{center:[6,5]}));
  assert.equal(loads.length,1);assert.equal(loads[0].aborted,false);
  pending.resolve(mesh());await stream.idle();
  stream.update(view([tile('a')]));await stream.idle();
  assert.deepEqual(uploads,['a']);assert.equal(stream.stats.active,1);
});

test('a late response from an aborted viewport is never cached or uploaded',async()=>{
  const jobs=new Map(),uploads=[];
  const {stream}=harness({load:(t,lod,signal)=>{const d=deferred();jobs.set(t.id,{...d,signal});return d.promise;},upload:t=>uploads.push(t.id),maxConcurrent:2});
  stream.update(view([tile('a')]));await flush();
  stream.update(view([tile('b')]));await flush();
  assert.equal(jobs.get('a').signal.aborted,true);
  jobs.get('b').resolve(mesh());jobs.get('a').resolve(mesh());await stream.idle();
  assert.deepEqual(uploads,['b']);assert.equal(stream.stats.cached,1);
  assert.equal(stream.getActive()[0].tile.id,'b');
});

test('returning to an aborted tile starts a fresh request without exceeding concurrency',async()=>{
  const jobs=[],uploads=[];
  const {stream}=harness({maxConcurrent:1,load:(t,lod,signal)=>{const d=deferred();jobs.push({...d,signal,id:t.id});return d.promise;},upload:t=>uploads.push(t.id)});
  stream.update(view([tile('a')]));await flush();
  stream.update(view([tile('b')]));stream.update(view([tile('a')]));
  assert.equal(jobs.length,1);assert.equal(jobs[0].signal.aborted,true);
  jobs[0].resolve(mesh());await flush();
  assert.equal(jobs.length,2);assert.equal(jobs[1].id,'a');
  jobs[1].resolve(mesh());await stream.idle();
  assert.deepEqual(uploads,['a']);
});

test('disabling immediately frees resident GPU geometry and aborts pending requests',async()=>{
  const late=deferred(),signals=[];
  const {stream,uploads,removals}=harness({load:(t,lod,signal)=>{signals.push(signal);return t.id==='a'?mesh():late.promise;}});
  stream.update(view([tile('a')]));await stream.idle();
  stream.update(view([tile('a'),tile('b',10)]));await flush();
  stream.update({enabled:false});
  assert.equal(stream.stats.active,0);assert.deepEqual(removals.map(t=>t.id),['a']);
  assert.equal(signals.at(-1).aborted,true);
  late.resolve(mesh());await stream.idle();
  assert.deepEqual(uploads.map(e=>e.t.id),['a']);assert.equal(stream.stats.cached,1);
});

test('the request queue respects concurrency until every selected tile completes',async()=>{
  const jobs=[],all=[0,1,2,3,4].map(n=>tile(String(n),n*10));
  const {stream}=harness({maxConcurrent:2,load:()=>{const d=deferred();jobs.push(d);return d.promise;}});
  stream.update(view(all));await flush();assert.equal(jobs.length,2);
  jobs[0].resolve(mesh());await flush();assert.equal(jobs.length,3);assert.equal(stream.stats.pending,2);
  jobs[1].resolve(mesh());await flush();assert.equal(jobs.length,4);
  jobs[2].resolve(mesh());await flush();assert.equal(jobs.length,5);
  jobs[3].resolve(mesh());jobs[4].resolve(mesh());await stream.idle();
  assert.equal(stream.stats.active,5);assert.equal(stream.stats.pending,0);
});

test('LRU CPU cache obeys its count bound while active GPU tiles are released on movement',async()=>{
  const {stream,loads,removals}=harness({maxActive:1,maxCached:2});
  const a=tile('a'),b=tile('b'),c=tile('c');
  for(const t of [a,b,a,c]) {stream.update(view([t]));await stream.idle();assert.ok(stream.stats.cached<=2);assert.equal(stream.stats.active,1);}
  assert.deepEqual(loads.map(e=>e.t.id),['a','b','c']);
  stream.update(view([b]));await stream.idle();
  assert.deepEqual(loads.map(e=>e.t.id),['a','b','c','b']);
  assert.equal(removals.length,4);assert.equal(stream.stats.bytes,240);
});

test('byte admission keeps the nearest visible geometry even when a farther request arrives first',async()=>{
  const jobs=new Map(),uploads=[],removed=[];
  const {stream}=harness({maxBytes:120,maxConcurrent:2,load:t=>{const d=deferred();jobs.set(t.id,d);return d.promise;},
    upload:t=>uploads.push(t.id),remove:t=>removed.push(t.id)});
  stream.update(view([tile('near'),tile('far',20)]));await flush();
  jobs.get('far').resolve(mesh());await flush();
  assert.equal(stream.stats.bytes,120);assert.equal(stream.stats.gpuBytes,120);
  jobs.get('near').resolve(mesh());await stream.idle();
  assert.equal(stream.stats.bytes,120);assert.equal(stream.stats.gpuBytes,120);
  assert.equal(stream.getActive()[0].tile.id,'near');
  assert.deepEqual(uploads,['far','near']);assert.deepEqual(removed,['far']);
  // Capacity eviction is not a data error and does not trigger a fetch loop.
  assert.equal(stream.stats.failed,0);assert.equal(jobs.size,2);
});

test('catalog byte estimates avoid downloading far tiles that would exceed the current LOD budget',async()=>{
  const {stream,loads}=harness({maxBytes:240});
  const tiles=[0,1,2,3].map(n=>({...tile(String(n),n*10),lods:{fine:{byteLength:120},coarse:{byteLength:30}}}));
  stream.update(view(tiles,{lod:'fine'}));await stream.idle();
  assert.deepEqual(loads.map(entry=>entry.t.id),['0','1']);
  assert.equal(stream.stats.wanted,4);assert.equal(stream.stats.limited,2);assert.equal(stream.stats.estimatedBytes,240);
  // Other LODs have their own estimates. The actual mesh budget is still checked.
  stream.update(view(tiles,{lod:'coarse'}));await stream.idle();
  assert.equal(loads.filter(entry=>entry.lod==='coarse').length,4);
  assert.equal(stream.stats.limited,0);assert.ok(stream.stats.bytes<=240);assert.ok(stream.stats.gpuBytes<=240);
});

test('catalog byteLength fallback and active count limit report partially covered viewports',async()=>{
  const {stream,loads}=harness({maxBytes:360,maxActive:2});
  const tiles=[0,1,2].map(n=>({...tile(String(n),n*10),byteLength:120}));
  stream.update(view(tiles));await stream.idle();
  assert.equal(loads.length,2);assert.equal(stream.stats.wanted,3);assert.equal(stream.stats.limited,1);
  stream.update({enabled:false});assert.equal(stream.stats.wanted,0);assert.equal(stream.stats.limited,0);
});

test('an individually oversized nearest estimate still reports a data error and prevents extra downloads',async()=>{
  const {stream,loads}=harness({maxBytes:120,load:async t=>{loads.push({t});return mesh(2);}});
  stream.update(view([{...tile('large'),byteLength:240},{...tile('far',20),byteLength:120}]));await stream.idle();
  assert.equal(loads.length,1);assert.equal(stream.stats.failed,1);assert.equal(stream.stats.active,0);
  assert.equal(stream.stats.limited,1);
});

test('oversized and non-finite geometry fail without allocating a GPU resource',async()=>{
  for(const resource of [mesh(2),{mesh:new Float32Array(30).fill(NaN)}]) {
    const {stream,uploads,errors}=harness({maxBytes:120,load:async()=>resource});
    stream.update(view([tile('a')]));await stream.idle();
    assert.equal(stream.stats.failed,1);assert.equal(stream.stats.cached,0);assert.equal(stream.stats.bytes,0);
    assert.equal(uploads.length,0);assert.equal(errors.length,1);
  }
});

test('failed tiles wait for explicit retry and then become resident',async()=>{
  let attempts=0;
  const {stream}=harness({load:async()=>{if(++attempts===1)throw new Error('HTTP 503');return mesh();}});
  stream.update(view([tile('a')]));await stream.idle();
  stream.update(view([tile('a')]));await stream.idle();assert.equal(attempts,1);assert.equal(stream.stats.failed,1);
  stream.retry();await stream.idle();assert.equal(attempts,2);assert.equal(stream.stats.failed,0);assert.equal(stream.stats.active,1);
});

test('reordering or extending a viewport preserves failures for tiles that remain visible',async()=>{
  const a=tile('a'),b=tile('b',10),c=tile('c',20);let attempts=0;
  const {stream}=harness({load:async t=>{if(t.id==='a'){attempts++;throw new Error('HTTP 503');}return mesh();}});
  stream.update(view([a,b],{center:[5,5]}));await stream.idle();
  stream.update(view([a,b],{center:[15,5]}));await stream.idle();
  stream.update(view([a,b,c],{center:[25,5]}));await stream.idle();
  stream.update(view([a,b],{center:[5,5]}));await stream.idle();
  assert.equal(attempts,1,'distance order and neighboring tile changes must not retry a visible failed tile');
  assert.equal(stream.stats.failed,1);assert.deepEqual(stream.getActive().map(entry=>entry.tile.id),['b']);
  stream.retry();await stream.idle();assert.equal(attempts,2,'explicit retry still starts a fresh request');
});

test('leaving a failed tile clears its failure and visiting it again requests fresh data',async()=>{
  const a=tile('a'),b=tile('b',20);let attempts=0;
  const {stream}=harness({load:async t=>{if(t.id==='a'&&++attempts===1)throw new Error('HTTP 503');return mesh();}});
  stream.update(view([a,b],{bounds:[0,0,10,10],center:[5,5]}));await stream.idle();
  assert.equal(stream.stats.failed,1);
  stream.update(view([a,b],{bounds:[20,0,30,10],center:[25,5]}));await stream.idle();
  assert.equal(stream.stats.failed,0);assert.equal(attempts,1);
  stream.update(view([a,b],{bounds:[0,0,10,10],center:[5,5]}));await stream.idle();
  assert.equal(attempts,2);assert.equal(stream.stats.failed,0);
  assert.deepEqual(stream.getActive().map(entry=>entry.tile.id),['a']);
});

test('GPU recovery retries a failed visible data request',async()=>{
  let attempts=0;
  const {stream}=harness({load:async()=>{if(++attempts===1)throw new Error('HTTP 503');return mesh();}});
  stream.update(view([tile('a')]));await stream.idle();
  assert.equal(stream.stats.failed,1);assert.equal(stream.stats.active,0);
  stream.resetGpu();await stream.idle();
  assert.equal(attempts,2);assert.equal(stream.stats.failed,0);assert.equal(stream.stats.active,1);
});

test('LOD switches remove old geometry and reuse the matching cached variant when returning',async()=>{
  const {stream,loads,uploads,removals}=harness();
  const tiles=[tile('a')];
  for(const lod of ['coarse','fine','coarse']) {stream.update(view(tiles,{lod}));await stream.idle();}
  assert.deepEqual(loads.map(e=>e.lod),['coarse','fine']);
  assert.deepEqual(uploads.map(e=>e.lod),['coarse','fine','coarse']);
  assert.equal(removals.length,2);assert.equal(stream.stats.active,1);assert.equal(stream.stats.cached,2);
});

test('GPU reset restores visible cached tiles without downloading them again',async()=>{
  const {stream,loads,uploads,removals}=harness();
  stream.update(view([tile('a'),tile('b',10)]));await stream.idle();
  stream.resetGpu();
  assert.equal(loads.length,2);assert.equal(uploads.length,4);assert.equal(removals.length,0);
  assert.equal(stream.stats.active,2);assert.equal(stream.stats.bytes,240);
});

test('upload failure cleans up partial GPU work and retry reuses valid CPU data',async()=>{
  let attempts=0;const uploads=[];
  const {stream,loads,removals}=harness({upload:t=>{uploads.push(t.id);if(++attempts===1)throw new Error('device invalid');}});
  stream.update(view([tile('a')]));await stream.idle();
  assert.equal(stream.stats.failed,1);assert.equal(stream.stats.active,0);assert.equal(removals.length,1);
  stream.retry();await stream.idle();
  assert.equal(loads.length,1);assert.equal(stream.stats.active,1);assert.equal(uploads.length,2);
});

test('a replacement GPU retries cached resources that failed on the lost renderer',async()=>{
  let lost=true;
  const {stream,loads}=harness({upload:()=>{if(lost)throw new Error('lost device');}});
  stream.update(view([tile('a')]));await stream.idle();assert.equal(stream.stats.failed,1);
  lost=false;stream.resetGpu();await stream.idle();
  assert.equal(stream.stats.failed,0);assert.equal(stream.stats.active,1);assert.equal(loads.length,1);
});

test('empty tiles are cached without GPU allocation; disposal releases geometry and rejects later updates',async()=>{
  const {stream,uploads,removals}=harness({load:async t=>mesh(t.id==='empty'?0:1)});
  stream.update(view([tile('empty'),tile('visible',10)]));await stream.idle();
  assert.equal(uploads.length,1);assert.equal(stream.stats.cached,2);assert.equal(stream.stats.active,1);
  stream.dispose();stream.dispose();assert.equal(removals.length,1);assert.equal(stream.stats.bytes,0);
  assert.throws(()=>stream.update(view([])),/disposed/);
});

test('observer failures cannot interrupt streaming or leave idle waiters pending',async()=>{
  const {stream}=harness({onChange:()=>{throw new Error('observer');},onError:()=>{throw new Error('observer');}});
  stream.update(view([tile('a')]));await stream.idle();assert.equal(stream.stats.active,1);
});

test('resource budget counts auxiliary storage and destroys evicted resources exactly once',async()=>{
  const freed=[];
  const {stream}=harness({maxBytes:320,resourceBytes:r=>r.mesh.byteLength+80,disposeResource:r=>freed.push(r)});
  stream.update(view([tile('a'),tile('b',10)]));await stream.idle();
  assert.equal(stream.stats.bytes,200);assert.equal(stream.stats.cached,1);assert.equal(freed.length,1);
  stream.resetGpu();assert.equal(freed.length,1,'GPU recovery must retain the CPU owner');
  stream.dispose();stream.dispose();assert.equal(freed.length,2);assert.notEqual(freed[0],freed[1]);
});
test('late Rust-style resources and invalid resources are destroyed without GPU upload',async()=>{
  const pending=deferred(),freed=[];
  const {stream,uploads}=harness({load:()=>pending.promise,disposeResource:r=>freed.push(r)});
  stream.update(view([tile('a')]));await flush();stream.dispose();const resource=mesh();pending.resolve(resource);
  await stream.idle();assert.deepEqual(freed,[resource]);assert.equal(uploads.length,0);
  const bad=mesh(),rejected=[];
  const second=harness({load:()=>bad,resourceBytes:()=>NaN,disposeResource:r=>rejected.push(r)});
  second.stream.update(view([tile('a')]));await second.stream.idle();
  assert.deepEqual(rejected,[bad]);assert.equal(second.stream.stats.bytes,0);assert.equal(second.stream.stats.failed,1);
});
test('validated native handles can be cached and freed using an explicit resource contract',async()=>{
  let destroyed=0;
  const native={mesh:{length:30,byteLength:120},owner:'Rust'};
  const {stream}=harness({load:()=>native,validateResource:r=>{assert.equal(r.owner,'Rust');},resourceBytes:()=>160,
    disposeResource:()=>{destroyed++;}});
  stream.update(view([tile('a')]));await stream.idle();assert.equal(stream.stats.bytes,160);assert.equal(stream.stats.active,1);
  stream.dispose();assert.equal(destroyed,1);
});

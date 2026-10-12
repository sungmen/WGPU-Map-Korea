import test from 'node:test';
import assert from 'node:assert/strict';
import {visibleOverviewSourceIds,createOverviewVisibilitySync} from '../dist/beta_2/overview-policy.js';

const sources=Array.from({length:777},(_,i)=>({key:`source-${i}`,id:i+1}));
const fullCoverage=new Uint8Array(777).fill(1);
test('whole-city overview keeps every covered source beyond the former 24-tile limit',()=>{
  assert.equal(visibleOverviewSourceIds(sources,fullCoverage).length,777);
  const resident=new Set(sources.slice(0,24).map(t=>t.key));
  const actual=visibleOverviewSourceIds(sources,fullCoverage,resident);
  assert.equal(actual.length,753);assert.equal(actual[0],25);assert.equal(actual.at(-1),777);
});
test('only installed covered detail tiles replace the overview, including after retry and removal',()=>{
  const three=sources.slice(0,3),coverage=new Uint8Array([1,1,1]),resident=new Set();
  assert.deepEqual([...visibleOverviewSourceIds(three,coverage,resident)],[1,2,3]);
  resident.add(three[0].key);
  assert.deepEqual([...visibleOverviewSourceIds(three,coverage,resident)],[2,3]);
  // A failed detail upload never enters the supplied covered-resident set.
  resident.add(three[1].key);
  assert.deepEqual([...visibleOverviewSourceIds(three,coverage,resident)],[3]);
  resident.delete(three[0].key);
  assert.deepEqual([...visibleOverviewSourceIds(three,coverage,resident)],[1,3]);
  coverage[2]=0;
  assert.deepEqual([...visibleOverviewSourceIds(three,coverage,resident)],[1]);
});
test('uncovered terrain and disabled detail return no unsafe geometry or preserve the full fallback',()=>{
  assert.equal(visibleOverviewSourceIds(sources,new Uint8Array(777),new Set()).length,0);
  const flags=fullCoverage.slice();flags[9]=0;
  assert.equal(visibleOverviewSourceIds(sources,flags,new Set(['outside-catalog'])).length,776);
  assert.equal(visibleOverviewSourceIds(sources,fullCoverage,new Set()).length,777);
  assert.deepEqual([...visibleOverviewSourceIds([],new Uint8Array())],[]);
});
test('duplicate source keys and IDs, malformed coverage and IDs outside 1..1023 are rejected',()=>{
  const one={key:'a',id:1};
  for(const rows of [[one,one],[one,{key:'b',id:1}],[one,{key:'a',id:2}],
    [{key:'a',id:0}],[{key:'a',id:1024}],[{key:'a',id:1.5}],[{key:'',id:1}],
    [{key:NaN,id:1}],Array.from({length:1024},(_,i)=>({key:`x${i}`,id:i+1}))])
    assert.throws(()=>visibleOverviewSourceIds(rows,new Uint8Array(rows.length).fill(1)),/overview/);
  for(const flags of [null,[],[2],[true],['1'],[NaN]])assert.throws(()=>visibleOverviewSourceIds([one],flags),/overview/);
  assert.throws(()=>visibleOverviewSourceIds([one],[1],null),/overview/);
  assert.throws(()=>visibleOverviewSourceIds([one],[1],['']),/overview/);
  assert.deepEqual([...visibleOverviewSourceIds([{key:'edge',id:1023}],[1])],[1023]);
});
test('visibility sync skips unchanged masks and ordering, then resends after layer or device replacement',()=>{
  const writes=[],renderer={set_instance_tiles:(id,flags)=>{writes.push({id,flags:[...flags]});return flags.length*7;}};
  const sync=createOverviewVisibilitySync();
  assert.equal(sync.apply(renderer,5000,[3,1]),14);
  assert.equal(sync.apply(renderer,5000,new Uint32Array([1,3])),false);
  assert.equal(sync.apply(renderer,5001,[3,1]),14);
  assert.equal(sync.apply(renderer,5000,[3]),7);
  assert.equal(sync.apply(renderer,5000,[]),0);
  assert.equal(sync.apply(renderer,5000,[]),false);
  sync.remove(5000);assert.equal(sync.apply(renderer,5000,[]),0);
  const replacement={set_instance_tiles:renderer.set_instance_tiles};
  assert.equal(sync.apply(replacement,5001,[1,3]),14);
  sync.reset();assert.equal(sync.apply(replacement,5001,[1,3]),14);
  assert.deepEqual(writes[0],{id:5000,flags:[1,3]});assert.equal(writes.length,7);
});
test('failed visibility writes stay dirty and invalid masks cannot reach the renderer',()=>{
  let attempts=0;
  const renderer={set_instance_tiles(){if(++attempts===1)throw new Error('device lost');return 42;}},sync=createOverviewVisibilitySync();
  assert.throws(()=>sync.apply(renderer,50,[2]),/device lost/);
  assert.equal(sync.apply(renderer,50,[2]),42);assert.equal(sync.apply(renderer,50,[2]),false);
  for(const ids of [[0],[1024],[1,1],[NaN],null])assert.throws(()=>sync.apply(renderer,50,ids),/overview/);
  assert.throws(()=>sync.apply(renderer,-1,[1]),/overview/);
  assert.throws(()=>sync.apply(renderer,0x100000000,[1]),/overview/);
  assert.equal(attempts,2);
});
test('an invalid native draw count does not suppress the next visibility retry',()=>{
  let calls=0;const renderer={set_instance_tiles(){return ++calls===1?NaN:0;}},sync=createOverviewVisibilitySync();
  assert.throws(()=>sync.apply(renderer,50,[]),/instance count/);
  assert.equal(sync.apply(renderer,50,[]),0);assert.equal(sync.apply(renderer,50,[]),false);
  assert.equal(calls,2);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {createRetryResource} from '../dist/beta_2/retry-resource.js';
import {createSelectionSync} from '../dist/beta_2/selection-sync.js';

test('lazy resource shares one pending request and reuses successful CPU data',async()=>{
  let calls=0,resolve;
  const loader=createRetryResource(()=>{calls++;return new Promise(r=>resolve=r);});
  const first=loader.ensure();assert.equal(loader.ensure(),first);assert.equal(loader.loading,true);
  await Promise.resolve();assert.equal(calls,1);const resource={mesh:new Float32Array(30)};resolve(resource);
  assert.equal(await first,resource);assert.equal(loader.loading,false);
  assert.equal(await loader.ensure(),resource);assert.equal(await loader.retry(),resource);assert.equal(calls,1);
});
test('failed subway data remains failed across camera updates and succeeds after explicit retry',async()=>{
  let calls=0,errors=0;
  const loader=createRetryResource(async()=>{if(++calls===1)throw new Error('HTTP 503');return {mesh:new Float32Array(30)};},{onError:()=>errors++});
  assert.equal(await loader.ensure(),null);assert.equal(loader.error.message,'HTTP 503');
  for(let i=0;i<10;i++)assert.equal(await loader.ensure(),null);
  assert.equal(calls,1);assert.equal(errors,1);
  assert.ok(await loader.retry());assert.equal(calls,2);assert.equal(loader.error,null);
});
test('observer failures cannot block resource completion or explicit retry',async()=>{
  let attempts=0;
  const loader=createRetryResource(()=>++attempts===1?null:{ok:true},{onChange(){throw new Error('observer');},onError(){throw new Error('observer');}});
  assert.equal(await loader.ensure(),null);assert.equal(loader.loading,false);
  assert.deepEqual(await loader.retry(),{ok:true});assert.equal(loader.loading,false);
});
test('selection updates only changed GPU flags and restores all tiles on a new device',()=>{
  const sync=createSelectionSync(),writes=[],renderer={set_layer_selected_features:(id,flags)=>writes.push([id,[...flags]])};
  sync.apply(renderer,100,new Uint32Array());sync.apply(renderer,101,new Uint32Array());
  writes.length=0;sync.apply(renderer,100,new Uint32Array([4]));sync.apply(renderer,101,new Uint32Array());
  assert.deepEqual(writes,[[100,[4]]]);
  sync.remove(100);sync.apply(renderer,100,new Uint32Array([4]));assert.equal(writes.length,2);
  sync.reset();sync.apply(renderer,100,new Uint32Array([4]));sync.apply(renderer,101,new Uint32Array());
  assert.deepEqual(writes.slice(-2),[[100,[4]],[101,[]]]);
});
test('failed GPU selection writes are not recorded as applied and can be retried',()=>{
  const sync=createSelectionSync();let attempts=0;
  const renderer={set_layer_selected_features(){if(++attempts===1)throw new Error('device');}};
  assert.throws(()=>sync.apply(renderer,100,new Uint32Array([4])));
  assert.equal(sync.apply(renderer,100,new Uint32Array([4])),true);assert.equal(attempts,2);
});

test('terminal lazy resource disposal aborts pending work and frees a late native owner once',async()=>{
  let finish,signal,freed=0,changes=0;
  const resource={dispose(){freed++;}};
  const loader=createRetryResource(s=>{signal=s;return new Promise(resolve=>finish=resolve);},{disposeResource:r=>r.dispose(),onChange:()=>changes++});
  const pending=loader.ensure();await Promise.resolve();loader.dispose();loader.dispose();
  const before=changes;assert.equal(signal.aborted,true);finish(resource);assert.equal(await pending,null);
  assert.equal(freed,1);assert.equal(loader.resource,null);assert.equal(changes,before);
  assert.equal(await loader.ensure(),null);assert.equal(await loader.retry(),null);
});
test('terminal lazy resource disposal frees an existing owner once without notifying observers',async()=>{
  let freed=0,changes=0;const resource={};
  const loader=createRetryResource(()=>resource,{disposeResource:r=>{assert.equal(r,resource);freed++;},onChange:()=>changes++});
  await loader.ensure();const before=changes;loader.dispose();loader.dispose();
  assert.equal(freed,1);assert.equal(loader.resource,null);assert.equal(changes,before);
});
test('disposing a queued lazy load prevents it from starting',async()=>{
  let calls=0;const loader=createRetryResource(()=>{calls++;return {};});
  const queued=loader.ensure();loader.dispose();assert.equal(await queued,null);assert.equal(calls,0);
});

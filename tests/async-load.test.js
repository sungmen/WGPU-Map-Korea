import test from 'node:test';
import assert from 'node:assert/strict';
import {loadTogether,createTaskScope} from '../dist/beta_2/async-load.js';
const flush=()=>new Promise(resolve=>setImmediate(resolve));
function deferred(){let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b;});return {promise,resolve,reject};}

test('a paired request failure cancels its sibling and waits for real settlement',async()=>{
  const a=deferred(),b=deferred(),issue=new Error('metadata failed');let signal,settled=false;
  const operation=loadTogether([()=>a.promise,s=>{signal=s;return b.promise;}]);
  const outcome=operation.then(()=>{settled=true;},error=>{settled=true;return error;});
  await flush();a.reject(issue);await flush();
  assert.equal(signal.aborted,true);assert.equal(settled,false);
  b.resolve(new Uint8Array(120));assert.equal(await outcome,issue);
});
test('parent cancellation cancels all children and rejects even late successful loaders',async()=>{
  const parent=new AbortController(),a=deferred(),b=deferred(),signals=[];
  const operation=loadTogether([s=>{signals.push(s);return a.promise;},s=>{signals.push(s);return b.promise;}],parent.signal);
  const outcome=assert.rejects(operation,error=>error.name==='AbortError');
  await flush();parent.abort();assert.ok(signals.every(s=>s.aborted));
  a.resolve(1);b.resolve(2);await outcome;
  let calls=0;await assert.rejects(loadTogether([()=>calls++],parent.signal),{name:'AbortError'});assert.equal(calls,0);
});
test('successful linked requests preserve result order and do not cancel their signal',async()=>{
  let signal;assert.deepEqual(await loadTogether([async s=>{signal=s;return 1;},()=>2]),[1,2]);assert.equal(signal.aborted,false);
});
test('terminal app scope rejects late work and disposes once while BFCache keeps ownership',()=>{
  const scope=createTaskScope();assert.equal(scope.close({persisted:true}),false);scope.assertActive();
  assert.equal(scope.signal.aborted,false);assert.equal(scope.close({persisted:false}),true);
  assert.equal(scope.close({persisted:false}),false);assert.equal(scope.disposed,true);assert.equal(scope.signal.aborted,true);
  assert.throws(()=>scope.assertActive(),{name:'AbortError'});
});

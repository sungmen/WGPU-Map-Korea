import test from 'node:test';
import assert from 'node:assert/strict';
import {createRendererLifecycle} from '../dist/renderer-lifecycle.js';

const deferred=()=>{let resolve,reject;const promise=new Promise((yes,no)=>{resolve=yes;reject=no;});return {promise,resolve,reject};};

test('concurrent startup, manual restart and recovery share a single create/install operation',async()=>{
  const gate=deferred(),resource={id:1},created=[],installed=[],states=[];
  const lifecycle=createRendererLifecycle({create:context=>{created.push(context);return gate.promise;},
    install:async value=>installed.push(value),onState:state=>states.push(state)});
  const first=lifecycle.start();
  assert.equal(lifecycle.start(),first);assert.equal(lifecycle.restart(),first);assert.equal(lifecycle.recover(),first);
  await Promise.resolve();assert.equal(lifecycle.state,'recovering');assert.equal(created.length,0);
  gate.resolve(resource);assert.equal(await first,resource);
  assert.deepEqual(created,[{reason:'initial',attempt:1,automatic:false}]);
  assert.deepEqual(installed,[resource]);assert.deepEqual(states,['recovering','ready']);
  assert.equal(lifecycle.renderer,resource);assert.equal(await lifecycle.start(),resource);assert.equal(created.length,1);
});

test('initial creation failure is final until explicitly restarted and has no automatic retries',async()=>{
  const error=new Error('adapter unavailable'),states=[];let calls=0,disposals=0;
  const lifecycle=createRendererLifecycle({create:()=>{calls++;throw error;},dispose:()=>disposals++,
    delay:()=>assert.fail('initial failure must not wait for retry'),onState:(state,failure)=>states.push([state,failure])});
  await assert.rejects(lifecycle.start(),failure=>failure===error);
  assert.equal(lifecycle.state,'failed');assert.equal(lifecycle.renderer,null);assert.equal(lifecycle.error,error);
  await assert.rejects(lifecycle.start(),failure=>failure===error);
  assert.equal(calls,1);assert.equal(disposals,0);assert.deepEqual(states,[['recovering',null],['failed',error]]);
});

test('automatic recovery frees the old renderer before creation and installs only a successful replacement',async()=>{
  const old={id:'old'},replacement={id:'replacement'},calls=[];let number=0;
  const lifecycle=createRendererLifecycle({
    create:context=>{calls.push(['create',context.reason]);return ++number===1?old:replacement;},
    install:renderer=>calls.push(['install',renderer.id]),dispose:renderer=>calls.push(['dispose',renderer.id])});
  await lifecycle.start();const recover=lifecycle.recover('device lost');
  assert.equal(lifecycle.recover('another loss'),recover);assert.equal(lifecycle.restart(),recover);
  assert.equal(await recover,replacement);
  assert.deepEqual(calls,[['create','initial'],['install','old'],['dispose','old'],['create','device lost'],['install','replacement']]);
  assert.equal(lifecycle.renderer,replacement);assert.equal(lifecycle.state,'ready');
});

test('automatic creation failure retries twice then remains failed without reusing the old renderer',async()=>{
  const old={},error=new Error('device lost'),contexts=[],waits=[],disposed=[];let broken=false;
  const lifecycle=createRendererLifecycle({create:context=>{contexts.push(context);if(broken)throw error;return old;},
    dispose:renderer=>disposed.push(renderer),delay:async(ms,context)=>waits.push([ms,context.attempt]),retryDelay:10});
  await lifecycle.start();broken=true;
  await assert.rejects(lifecycle.recover('lost'),failure=>failure===error);
  assert.deepEqual(contexts.slice(1),[1,2,3].map(attempt=>({reason:'lost',attempt,automatic:true})));
  assert.deepEqual(waits,[[10,1],[10,2]]);assert.deepEqual(disposed,[old]);
  assert.equal(lifecycle.renderer,null);assert.equal(lifecycle.state,'failed');
  await assert.rejects(lifecycle.recover(),failure=>failure===error);assert.equal(contexts.length,4);
});

test('manual restart resets the automatic retry budget after exhaustion',async()=>{
  let broken=false,calls=0;const lifecycle=createRendererLifecycle({create:()=>{calls++;if(broken)throw new Error('lost');return {id:calls};},delay:async()=>{}});
  await lifecycle.start();broken=true;await assert.rejects(lifecycle.recover());assert.equal(calls,4);
  broken=false;const manual=await lifecycle.restart('user retry');assert.equal(manual.id,5);
  broken=true;await assert.rejects(lifecycle.recover());assert.equal(calls,8);assert.equal(lifecycle.renderer,null);
});

test('installation failures dispose each new resource and retain the original failure',async()=>{
  const error=new Error('cannot attach canvas'),resources=[],disposed=[];
  const lifecycle=createRendererLifecycle({create:()=>{const resource={id:resources.length};resources.push(resource);return resource;},
    install:()=>{throw error;},dispose:resource=>{disposed.push(resource);throw new Error('already invalid device');},delay:async()=>{}});
  await assert.rejects(lifecycle.recover(),failure=>failure===error);
  assert.deepEqual(disposed,resources);assert.equal(disposed.length,3);assert.equal(lifecycle.renderer,null);
  assert.equal(lifecycle.error,error);assert.equal(lifecycle.state,'failed');
});

test('a retrying asynchronous installation cannot overlap another requested operation',async()=>{
  const gate=deferred();let creates=0,installs=0;
  const lifecycle=createRendererLifecycle({create:()=>({id:++creates}),install:async()=>{installs++;await gate.promise;}});
  const first=lifecycle.start();await Promise.resolve();await Promise.resolve();await Promise.resolve();
  assert.equal(installs,1);assert.equal(lifecycle.renderer,null);
  assert.equal(lifecycle.recover(),first);assert.equal(lifecycle.restart(),first);
  gate.resolve();await first;assert.equal(creates,1);
});

test('missing created resources never invoke disposal and retry policy can be disabled',async()=>{
  let creates=0;const lifecycle=createRendererLifecycle({create:()=>{creates++;return null;},automaticRetries:0,
    dispose:()=>assert.fail('there is no resource to dispose'),delay:()=>assert.fail('retries disabled')});
  await assert.rejects(lifecycle.recover(),/no resource/);assert.equal(creates,1);assert.equal(lifecycle.state,'failed');
});

test('observer reentrancy and observer errors cannot create a parallel renderer or strand state',async()=>{
  let lifecycle,calls=0,reentrant;
  lifecycle=createRendererLifecycle({create:()=>{calls++;return {};},onState:state=>{
    if(state==='recovering')reentrant=lifecycle.recover();
    throw new Error('UI observer failed');
  }});
  const operation=lifecycle.start();await operation;
  assert.equal(reentrant,operation);assert.equal(calls,1);assert.equal(lifecycle.state,'ready');
});

test('retry waiting failures become a final failed state rather than a stuck operation',async()=>{
  const error=new Error('timer cancelled');let creates=0;
  const lifecycle=createRendererLifecycle({create:()=>{creates++;throw new Error('device lost');},delay:()=>{throw error;}});
  await assert.rejects(lifecycle.recover(),failure=>failure===error);
  assert.equal(creates,1);assert.equal(lifecycle.error,error);assert.equal(lifecycle.state,'failed');
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {createDataCache} from '../dist/beta_3/data-cache.js';
import {sha256} from '../dist/beta_3/resources.js';

// Minimal stand-in for the browser Cache Storage API.
function fakeStorage() {
  const stores=new Map();
  return {
    stores,
    async keys(){return [...stores.keys()];},
    async delete(name){return stores.delete(name);},
    async open(name){
      if(!stores.has(name)){
        const entries=new Map();
        stores.set(name,{entries,
          async match(url){const bytes=entries.get(url);return bytes&&new Response(bytes);},
          async put(url,response){entries.set(url,new Uint8Array(await response.arrayBuffer()));},
          async delete(url){return entries.delete(url);}});
      }
      return stores.get(name);
    }
  };
}
async function file(text) {
  const bytes=new TextEncoder().encode(text);
  return {bytes,digest:await sha256(bytes)};
}
function counter(bytes) {
  const fetch=async()=>{fetch.calls++;return bytes;};
  fetch.calls=0;
  return fetch;
}
const settle=()=>new Promise(resolve=>setTimeout(resolve,0));

test('a file the map already downloaded is not downloaded again',async()=>{
  const cache=createDataCache({storage:null});
  const {bytes,digest}=await file('node page');
  const fetch=counter(bytes);
  assert.deepEqual(await cache.load(digest,fetch),bytes);
  assert.deepEqual(await cache.load(digest,fetch),bytes);
  assert.equal(fetch.calls,1);
  assert.deepEqual(cache.stats,{memoryHits:1,storageHits:0,misses:1});
});

test('files kept on disk survive a page reload and are checked before use',async()=>{
  const storage=fakeStorage();
  const {bytes,digest}=await file('chunk bytes');
  const first=createDataCache({storage,namespace:'seoul/'});
  await first.load(digest,counter(bytes));
  await settle();
  // A new cache object stands for the next visit: its memory is empty.
  const reload=createDataCache({storage,namespace:'seoul/'}),fetch=counter(bytes);
  assert.deepEqual(await reload.load(digest,fetch),bytes);
  assert.equal(fetch.calls,0);
  assert.equal(reload.stats.storageHits,1);
  // A damaged disk copy is thrown away and downloaded again.
  const store=await storage.open('wgpumap-data-v1:seoul/');
  for(const url of store.entries.keys())store.entries.set(url,new TextEncoder().encode('tampered'));
  const damaged=createDataCache({storage,namespace:'seoul/'}),refetch=counter(bytes);
  assert.deepEqual(await damaged.load(digest,refetch),bytes);
  assert.equal(refetch.calls,1);
});

test('opening a new dataset version deletes the files of older versions',async()=>{
  const storage=fakeStorage();
  const {bytes,digest}=await file('old');
  await createDataCache({storage,namespace:'v1/'}).load(digest,counter(bytes));
  await settle();
  await createDataCache({storage,namespace:'v2/'}).load(digest,counter(bytes));
  await settle();
  assert.deepEqual([...storage.stores.keys()],['wgpumap-data-v1:v2/']);
});

test('memory keeps only the newest files within its budget',async()=>{
  const cache=createDataCache({storage:null,memoryBytes:8});
  const a=await file('aaaa'),b=await file('bbbb'),c=await file('cccc');
  for(const f of [a,b,c])await cache.load(f.digest,counter(f.bytes));
  assert.equal(cache.memoryBytes,8);
  const again=counter(a.bytes);
  await cache.load(a.digest,again);
  assert.equal(again.calls,1,'the oldest file was dropped from memory');
});

test('a descriptor without a valid digest is never cached',async()=>{
  const cache=createDataCache({storage:null});
  const fetch=counter(new Uint8Array([1]));
  await cache.load('',fetch);await cache.load('',fetch);
  assert.equal(fetch.calls,2);
});

test('a failed download leaves nothing behind to be served later',async()=>{
  const cache=createDataCache({storage:null});
  const {bytes,digest}=await file('page');
  await assert.rejects(cache.load(digest,async()=>{throw new Error('hash mismatch');}),/hash mismatch/);
  const fetch=counter(bytes);
  await cache.load(digest,fetch);
  assert.equal(fetch.calls,1);
});

// Some frames block storage so that merely reading `caches` throws.
function blockCacheStorage(t) {
  const original=Object.getOwnPropertyDescriptor(globalThis,'caches');
  let reads=0;
  Object.defineProperty(globalThis,'caches',{configurable:true,get(){reads++;throw new DOMException('Storage is blocked','SecurityError');}});
  t.after(()=>{if(original)Object.defineProperty(globalThis,'caches',original);else delete globalThis.caches;});
  return ()=>reads;
}

test('a caches getter that throws leaves the network and memory cache working',async t=>{
  const reads=blockCacheStorage(t);
  const cache=createDataCache({namespace:'blocked/'});
  assert.ok(reads()>0,'the default storage was looked up');
  const {bytes,digest}=await file('chunk');
  const fetch=counter(bytes);
  assert.deepEqual(await cache.load(digest,fetch),bytes);
  assert.deepEqual(await cache.load(digest,fetch),bytes);
  assert.equal(fetch.calls,1);
  assert.deepEqual(cache.stats,{memoryHits:1,storageHits:0,misses:1});
});

test('storage that refuses to open or list only loses the disk copy',async()=>{
  const {bytes,digest}=await file('chunk');
  const refusing={keys:async()=>{throw new DOMException('denied','SecurityError');},open:async()=>{throw new DOMException('denied','SecurityError');},delete:async()=>false};
  const throwingOpen={get open(){throw new DOMException('denied','SecurityError');}};
  for(const storage of [refusing,throwingOpen]){
    const cache=createDataCache({storage,namespace:'x/'}),fetch=counter(bytes);
    assert.deepEqual(await cache.load(digest,fetch),bytes);
    assert.deepEqual(await cache.load(digest,fetch),bytes);
    assert.equal(fetch.calls,1);
  }
});

test('opening a dataset keeps the stores of other sites on the same origin',async()=>{
  const storage=fakeStorage();
  const {bytes,digest}=await file('chunk');
  const site='http://maps.test/national/data/korea/',other='http://maps.test/seoul-gis/data/korea/';
  for(const namespace of [site+'v5/',other+'seoul-v1/'])await createDataCache({storage,namespace}).load(digest,counter(bytes));
  await settle();
  // Another tab opens the next national version.
  await createDataCache({storage,namespace:site+'v6/'}).load(digest,counter(bytes));
  await settle();
  assert.deepEqual([...storage.stores.keys()].sort(),[`wgpumap-data-v1:${site}v6/`,`wgpumap-data-v1:${other}seoul-v1/`].sort());
});

test('a request cancelled while the disk is read neither downloads nor stores',async()=>{
  const storage=fakeStorage();
  const {bytes,digest}=await file('chunk');
  const cache=createDataCache({storage,namespace:'x/'}),fetch=counter(bytes);
  const controller=new AbortController();
  const loading=cache.load(digest,fetch,controller.signal);
  controller.abort();
  await assert.rejects(loading,{name:'AbortError'});
  await settle();
  assert.equal(fetch.calls,0);
  const store=await storage.open('wgpumap-data-v1:x/');
  assert.equal(store.entries.size,0);
  assert.equal(cache.memoryBytes,0);
});

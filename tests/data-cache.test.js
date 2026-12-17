import test from 'node:test';
import assert from 'node:assert/strict';
import {STORES_PER_FOLDER,createDataCache} from '../dist/beta_3/data-cache.js';
import {sha256} from '../dist/beta_3/resources.js';
import {createDataCache as createPreviousDataCache} from './fixtures/data-cache-v1.js';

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
  const store=await storage.open('wgpumap-data-v2:seoul/');
  for(const url of store.entries.keys())store.entries.set(url,new TextEncoder().encode('tampered'));
  const damaged=createDataCache({storage,namespace:'seoul/'}),refetch=counter(bytes);
  assert.deepEqual(await damaged.load(digest,refetch),bytes);
  assert.equal(refetch.calls,1);
});

// Each new cache object stands for opening the page, at increasing times.
function clock(){let time=1000;return ()=>++time;}

test('opening new dataset versions deletes only the stores opened longest ago',async()=>{
  const storage=fakeStorage(),now=clock();
  const {bytes,digest}=await file('old');
  const versions=['v1/','v2/','v3/','v4/','v5/'];
  for(const namespace of versions){
    await createDataCache({storage,namespace,now}).load(digest,counter(bytes));
    await settle();
  }
  assert.equal(STORES_PER_FOLDER,3);
  assert.deepEqual([...storage.stores.keys()].sort(),versions.slice(-STORES_PER_FOLDER).map(v=>'wgpumap-data-v2:'+v));
});

test('switching between two datasets of one site keeps both on disk',async()=>{
  // Two active datasets in the same folder, opened A, B, then A again.
  const storage=fakeStorage(),now=clock();
  const folder='http://127.0.0.1:8121/data/korea/';
  const a=await file('national chunk'),b=await file('seoul gis chunk');
  const network={a:counter(a.bytes),b:counter(b.bytes)};
  const open=async(namespace,f,fetch)=>{
    const cache=createDataCache({storage,namespace,now});
    assert.deepEqual(await cache.load(f.digest,fetch),f.bytes);
    await settle();
    return cache.stats;
  };
  await open(folder+'korea-v6/',a,network.a);
  await open(folder+'seoul-gis/',b,network.b);
  const back=await open(folder+'korea-v6/',a,network.a);
  assert.deepEqual(back,{memoryHits:0,storageHits:1,misses:0});
  assert.equal(network.a.calls+network.b.calls,2,'returning to the first dataset downloads nothing');
  const forth=await open(folder+'seoul-gis/',b,network.b);
  assert.deepEqual(forth,{memoryHits:0,storageHits:1,misses:0});
  assert.equal(network.a.calls+network.b.calls,2);
});

test('a reopened store counts as recent and stores from before the open marker go first',async()=>{
  const storage=fakeStorage(),now=clock();
  const {bytes,digest}=await file('chunk');
  // A store whose open marker could not be written counts as oldest.
  const legacy=await storage.open('wgpumap-data-v2:old/');
  await legacy.put('http://localhost/.wgpumap-data/'+digest,new Response(bytes));
  for(const namespace of ['a/','b/','a/','c/']){
    await createDataCache({storage,namespace,now}).load(digest,counter(bytes));
    await settle();
  }
  // b and the reopened a are newest besides c; the unmarked store went first.
  assert.deepEqual([...storage.stores.keys()].sort(),['wgpumap-data-v2:a/','wgpumap-data-v2:b/','wgpumap-data-v2:c/']);
  await createDataCache({storage,namespace:'d/',now}).load(digest,counter(bytes));
  await settle();
  assert.deepEqual([...storage.stores.keys()].sort(),['wgpumap-data-v2:a/','wgpumap-data-v2:c/','wgpumap-data-v2:d/']);
});

test('the open marker is never served as a dataset file',async()=>{
  const storage=fakeStorage();
  const cache=createDataCache({storage,namespace:'x/'});
  const {bytes,digest}=await file('chunk'),fetch=counter(bytes);
  assert.deepEqual(await cache.load(digest,fetch),bytes);
  assert.equal(fetch.calls,1);
  await settle();
  const store=await storage.open('wgpumap-data-v2:x/');
  assert.deepEqual([...store.entries.keys()].sort(),['http://localhost/.wgpumap-data/'+digest,'http://localhost/.wgpumap-data/opened'].sort());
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
  const now=clock();
  for(const namespace of [other+'seoul-v1/',site+'v4/',site+'v5/']){
    await createDataCache({storage,namespace,now}).load(digest,counter(bytes));
    await settle();
  }
  // Another tab opens the next national versions.
  for(const namespace of [site+'v6/',site+'v7/']){
    await createDataCache({storage,namespace,now}).load(digest,counter(bytes));
    await settle();
  }
  // The other folder's store is older than every national one and still stays.
  assert.deepEqual([...storage.stores.keys()].sort(),[`wgpumap-data-v2:${site}v5/`,`wgpumap-data-v2:${site}v6/`,`wgpumap-data-v2:${site}v7/`,`wgpumap-data-v2:${other}seoul-v1/`].sort());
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
  const store=await storage.open('wgpumap-data-v2:x/');
  assert.deepEqual([...store.entries.keys()],['http://localhost/.wgpumap-data/opened'],'only the open marker');
  assert.equal(cache.memoryBytes,0);
});

test('the previous release and this one keep each other\'s stores',async()=>{
  // Before a deployment settles, an old tab or comparison page still runs the
  // v1 cache on the same origin and folder.
  const storage=fakeStorage(),now=clock();
  const folder='http://127.0.0.1:8121/data/korea/';
  const gis=await file('seoul gis chunk'),national=await file('national chunk');
  const network={gis:counter(gis.bytes),national:counter(national.bytes)};
  await createDataCache({storage,namespace:folder+'seoul-gis/',now}).load(gis.digest,network.gis);
  await settle();
  const old=createPreviousDataCache({storage,namespace:folder+'korea-v6/'});
  await old.load(national.digest,network.national);
  await settle();
  const back=createDataCache({storage,namespace:folder+'seoul-gis/',now});
  assert.deepEqual(await back.load(gis.digest,network.gis),gis.bytes);
  assert.deepEqual(back.stats,{memoryHits:0,storageHits:1,misses:0},'the v1 code did not delete the v2 store');
  await settle();
  const oldAgain=createPreviousDataCache({storage,namespace:folder+'korea-v6/'});
  assert.deepEqual(await oldAgain.load(national.digest,network.national),national.bytes);
  assert.deepEqual(oldAgain.stats,{memoryHits:0,storageHits:1,misses:0},'the v2 code did not delete the v1 store');
  assert.equal(network.gis.calls+network.national.calls,2);
  assert.deepEqual([...storage.stores.keys()].sort(),[`wgpumap-data-v1:${folder}korea-v6/`,`wgpumap-data-v2:${folder}seoul-gis/`]);
});

test('files cached by the previous release are downloaded once more into v2',async()=>{
  // v2 never reads or deletes v1 stores: the first visit after the update
  // fills its own store again, and later visits read it.
  const storage=fakeStorage();
  const {bytes,digest}=await file('chunk');
  await createPreviousDataCache({storage,namespace:'v6/'}).load(digest,counter(bytes));
  await settle();
  const first=createDataCache({storage,namespace:'v6/'}),fetch=counter(bytes);
  await first.load(digest,fetch);await settle();
  assert.deepEqual(first.stats,{memoryHits:0,storageHits:0,misses:1});
  const second=createDataCache({storage,namespace:'v6/'});
  await second.load(digest,fetch);
  assert.deepEqual(second.stats,{memoryHits:0,storageHits:1,misses:0});
  assert.equal(fetch.calls,1);
  assert.ok(storage.stores.has('wgpumap-data-v1:v6/'),'the v1 store stays for an old tab');
});

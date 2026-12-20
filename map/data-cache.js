// Keeps dataset files the map has already downloaded, so moving back over an
// area or reopening the page reads them locally instead of from the network.
// Entries are keyed by the SHA-256 the dataset descriptor promises and are
// checked again when read, so a corrupt or foreign entry is never used.
import {MIB,sha256} from './resources.js?v=retry-limits';

const DIGEST=/^[0-9a-f]{64}$/;
// v2 keeps several stores per folder. The previous release (v1) deleted every
// other v1 store of its folder; with a separate prefix neither release deletes
// the other's stores, and v2 leaves the v1 stores alone too.
const PREFIX='wgpumap-data-v2:';

// Reading `caches` itself throws a SecurityError where storage is blocked,
// such as an opaque-origin frame. The map then keeps only its memory cache.
function browserStorage() {
  try{return globalThis.caches;}catch{return undefined;}
}
// The folder holding a dataset version: `.../data/korea/` for `.../data/korea/<id>/`.
const versionParent=namespace=>namespace.replace(/[^/]*\/?$/,'');
// Stores kept per dataset folder, the open one included. Different datasets of
// one site, or versions compared side by side, keep their files; only stores
// that were opened longest ago are deleted.
export const STORES_PER_FOLDER=3;
// When a store was last opened; not a digest, so never served as a file.
const OPENED_PATH='/.wgpumap-data/opened';

export function createDataCache({namespace='',memoryBytes=16*MIB,storage=browserStorage(),
  origin=globalThis.location?.origin??'http://localhost',now=Date.now}={}) {
  // Newest entries are last; a hit moves its entry to the end.
  const memory=new Map();let memoryUsed=0;
  const name=PREFIX+namespace;
  let persistent=false;
  try{persistent=typeof storage?.open==='function';}catch{}
  // One persistent store per dataset. Within a dataset folder only the stores
  // opened most recently are kept, so old versions do not pile up on disk.
  // Stores of other sites or folders on this origin, possibly open in another
  // tab, stay.
  const lastOpened=async store=>{
    try{return Number(await (await store.match(origin+OPENED_PATH))?.text())||0;}catch{return 0;}
  };
  const opened=(async()=>{
    if(!persistent)return null;
    try {
      const own=await storage.open(name);
      try{await own.put(origin+OPENED_PATH,new Response(String(now())));}catch{}
      const siblings=[];
      for(const key of await storage.keys()){
        if(!key.startsWith(PREFIX)||key===name)continue;
        if(versionParent(key.slice(PREFIX.length))!==versionParent(namespace))continue;
        siblings.push({key,opened:await lastOpened(await storage.open(key))});
      }
      siblings.sort((a,b)=>b.opened-a.opened);
      for(const {key} of siblings.slice(STORES_PER_FOLDER-1))await storage.delete(key);
      return own;
    }catch{return null;}
  })();
  const entryUrl=digest=>`${origin}/.wgpumap-data/${digest}`;
  function remember(digest,bytes) {
    const previous=memory.get(digest);
    if(previous){memory.delete(digest);memoryUsed-=previous.byteLength;}
    if(bytes.byteLength>memoryBytes)return;
    memory.set(digest,bytes);memoryUsed+=bytes.byteLength;
    for(const [key,value] of memory){
      if(memoryUsed<=memoryBytes)break;
      memory.delete(key);memoryUsed-=value.byteLength;
    }
  }
  async function stored(digest) {
    const store=await opened;
    if(!store)return null;
    try {
      const response=await store.match(entryUrl(digest));
      if(!response)return null;
      const bytes=new Uint8Array(await response.arrayBuffer());
      if(await sha256(bytes)===digest)return bytes;
      await store.delete(entryUrl(digest));
    }catch{}
    return null;
  }
  async function store(digest,bytes) {
    const target=await opened;
    // A full disk or a private window only loses the cached copy.
    try{await target?.put(entryUrl(digest),new Response(bytes));}catch{}
  }
  const stats={memoryHits:0,storageHits:0,misses:0};
  return {
    stats,
    get memoryBytes(){return memoryUsed;},
    /** Returns verified bytes for `digest`; `fetchVerified` runs only on a miss
     * and must itself check the bytes against `digest`. Without a persistent
     * store a miss starts the transfer in the same turn as the call. */
    load(digest,fetchVerified,signal) {
      if(!DIGEST.test(digest??''))return fetchVerified();
      const cached=memory.get(digest);
      if(cached){remember(digest,cached);stats.memoryHits++;return Promise.resolve(cached);}
      const miss=async()=>{
        const bytes=await fetchVerified();
        stats.misses++;
        remember(digest,bytes);if(persistent)void store(digest,bytes);
        return bytes;
      };
      if(!persistent)return miss();
      return stored(digest).then(local=>{
        signal?.throwIfAborted();
        if(!local)return miss();
        remember(digest,local);stats.storageHits++;
        return local;
      });
    }
  };
}

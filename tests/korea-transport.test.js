import test from 'node:test';
import assert from 'node:assert/strict';
import {gzipSync} from 'node:zlib';
import {createHash,webcrypto} from 'node:crypto';
import {DatasetRequestError,isTransientError,datasetUrl,validateDescriptor,fetchCompressed,decodePayload,fetchPage,createSerialDecoder} from '../dist/beta_3/resources.js';
globalThis.crypto??=webcrypto;
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
function payload(source=Buffer.from('verified public geometry')) {
  const compressed=gzipSync(source);
  return {source,compressed,d:{url:'nodes/7/100/40.bin.gz',byteLength:source.length,compressedByteLength:compressed.length,sha256:hash(compressed),uncompressedSha256:hash(source)}};
}
test('national transport rejects escape paths and nonfinite/oversize payload contracts',()=>{
  assert.equal(datasetUrl('http://localhost/data/korea/snapshot/','nodes/7/100/40.json'),'http://localhost/data/korea/snapshot/nodes/7/100/40.json');
  for(const path of ['../secret','/absolute','https://elsewhere.test/file','nodes/%2e%2e/%2e%2e/outside','nodes\\private'])assert.throws(()=>datasetUrl('http://localhost/data/korea/snapshot/',path));
  const {d}=payload();assert.equal(validateDescriptor(d),d);
  for(const bad of [{byteLength:Infinity},{byteLength:0},{byteLength:4194305},{compressedByteLength:-1},{sha256:'invalid'}])assert.throws(()=>validateDescriptor({...d,...bad}));
});
test('dataset filenames match the packaged relative path contract',()=>{
  const base='https://maps.example/archive%20files/';
  assert.equal(datasetUrl(base,'search/12f-name_v2.json.gz'),base+'search/12f-name_v2.json.gz');
  for(const path of ['./manifest.json','nodes//tile.json','manifest.json?version=2','manifest.json#section','tile copy.json']){
    assert.throws(()=>datasetUrl(base,path),/경로/);
  }
});
test('bounded national transfer and decode verify both hashes and reject corruption',async t=>{
  const {d,source,compressed}=payload();
  t.mock.method(globalThis,'fetch',async()=>new Response(compressed));
  const downloaded=await fetchCompressed('http://localhost/data/korea/snapshot/',d);
  assert.deepEqual(Buffer.from(await decodePayload(downloaded,d)),source);
  await assert.rejects(fetchCompressed('http://localhost/data/korea/snapshot/',{...d,sha256:'0'.repeat(64)}),/해시/);
  await assert.rejects(decodePayload(downloaded,{...d,uncompressedSha256:'0'.repeat(64)}),/해시/);
  await assert.rejects(decodePayload(downloaded,{...d,byteLength:1}),/용량/);
  await assert.rejects(fetchCompressed('http://localhost/data/korea/snapshot/',{...d,compressedByteLength:1}),/용량/);
});
test('HTTP failures, invalid JSON, length limits and cancellation remain retryable',async t=>{
  const {d,compressed}=payload();let response=()=>new Response('',{status:404});
  t.mock.method(globalThis,'fetch',async()=>response());
  await assert.rejects(fetchCompressed('http://localhost/data/korea/snapshot/',d),/404/);response=()=>new Response(compressed);
  assert.equal((await fetchCompressed('http://localhost/data/korea/snapshot/',d)).length,compressed.length);
  response=()=>new Response('{bad json');
  await assert.rejects(fetchPage('http://localhost/data/korea/snapshot/','manifest.json'),SyntaxError);
  response=()=>new Response(JSON.stringify({formatVersion:2}));
  await assert.rejects(fetchPage('http://localhost/data/korea/snapshot/','manifest.json',undefined,2),/용량/);
  const page=await fetchPage('http://localhost/data/korea/snapshot/','manifest.json');assert.equal(page.value.formatVersion,2);
  const controller=new AbortController();controller.abort();
  await assert.rejects(decodePayload(compressed,d,controller.signal),{name:'AbortError'});
});
test('HTTP error responses release the body without waiting for it to finish',async t=>{
  let cancelled=0;
  t.mock.method(globalThis,'fetch',async()=>new Response(new ReadableStream({
    cancel(){cancelled++;}
  }),{status:503}));

  const base='http://localhost/data/korea/snapshot/';
  await assert.rejects(fetchCompressed(base,payload().d),/503/);
  await assert.rejects(fetchPage(base,'manifest.json'),/503/);
  assert.equal(cancelled,2);
});
test('aborting a pending decompression read cancels the underlying stream',async t=>{
  let started,cancelled;
  const reading=new Promise(resolve=>{started=resolve;});
  const cancellation=new Promise(resolve=>{cancelled=resolve;});
  t.mock.method(Blob.prototype,'stream',()=>new ReadableStream({
    pull(){started();return new Promise(()=>{});},
    cancel(){cancelled();}
  },{highWaterMark:0}));

  const {compressed,d}=payload();
  const controller=new AbortController();
  const result=decodePayload(compressed,d,controller.signal);
  await reading;
  controller.abort();
  await assert.rejects(result,{name:'AbortError'});
  await cancellation;
});
test('only one decode/import runs and one failure does not strand later resources',async()=>{
  const queue=createSerialDecoder(),calls=[];let release;
  const gate=new Promise(resolve=>{release=resolve;});
  const first=queue.run(async()=>{calls.push('first');await gate;throw new Error('corrupt');});
  const second=queue.run(async()=>{calls.push('second');return 'restored';});
  await Promise.resolve();assert.deepEqual(calls,['first']);release();
  await assert.rejects(first,/corrupt/);assert.equal(await second,'restored');assert.deepEqual(calls,['first','second']);
  queue.close();await assert.rejects(queue.run(()=>assert.fail('closed')),{name:'AbortError'});
});

test('deadline aborts a manifest body that stalls after HTTP headers',async t=>{
  const timeout=AbortSignal.timeout.bind(AbortSignal);
  t.mock.method(AbortSignal,'timeout',ms=>{
    assert.equal(ms,30_000);
    return timeout(25);
  });
  const {createServer}=await import('node:http');
  const server=createServer((_req,res)=>{res.writeHead(200);res.write('{');});
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  t.after(()=>{server.closeAllConnections();server.close();});
  const error=await fetchPage('http://127.0.0.1:'+server.address().port+'/','manifest.json').catch(error=>error);
  assert.ok(error instanceof DatasetRequestError&&error.transient&&isTransientError(error),String(error));
  assert.match(error.message,/시간 초과/);assert.equal(error.cause?.name,'TimeoutError');
});

test('transfer failures say whether a later request can fix them',async t=>{
  const {d,compressed}=payload(),base='http://localhost/data/korea/snapshot/';
  let respond;
  t.mock.method(globalThis,'fetch',async(_url,{signal})=>{signal.throwIfAborted();return respond();});
  const failure=async run=>{try{await run();}catch(error){return error;}assert.fail('expected a failure');};
  // Network, deadline and server-side or rate-limit statuses heal on their own.
  respond=()=>{throw new TypeError('Failed to fetch');};
  let error=await failure(()=>fetchCompressed(base,d));
  assert.ok(error instanceof DatasetRequestError&&error.transient,'network failure');
  for(const status of [408,429,500,502,503,504]){
    respond=()=>new Response('',{status});
    error=await failure(()=>fetchCompressed(base,d));
    assert.ok(isTransientError(error)&&error.status===status,`HTTP ${status}`);
  }
  // A missing or forbidden file, and bytes unlike their descriptor, do not.
  for(const status of [400,401,403,404,410]){
    respond=()=>new Response('',{status});
    error=await failure(()=>fetchPage(base,'manifest.json'));
    assert.ok(error instanceof DatasetRequestError&&!isTransientError(error)&&error.status===status,`HTTP ${status}`);
  }
  respond=()=>new Response(compressed);
  error=await failure(()=>fetchCompressed(base,{...d,sha256:'0'.repeat(64)}));
  assert.match(error.message,/해시/);assert.equal(isTransientError(error),false);
  respond=()=>new Response(compressed.subarray(1));
  error=await failure(()=>fetchCompressed(base,d));
  assert.match(error.message,/용량/);assert.equal(isTransientError(error),false);
  error=await failure(()=>decodePayload(Buffer.from('not gzip at all'),{...d,compressedByteLength:15}));
  assert.equal(isTransientError(error),false,'undecodable bytes');
  respond=()=>new Response('{bad json');
  error=await failure(()=>fetchPage(base,'manifest.json'));
  assert.ok(error instanceof SyntaxError&&!isTransientError(error));
  // The caller's own cancellation stays an abort, not a failure to retry.
  respond=()=>new Response(compressed);
  const controller=new AbortController();controller.abort();
  error=await failure(()=>fetchCompressed(base,d,controller.signal));
  assert.equal(error.name,'AbortError');assert.equal(isTransientError(error),false);
  // The deadline is a transient failure even when it fires before the response.
  t.mock.method(AbortSignal,'timeout',()=>AbortSignal.abort(new DOMException('Deadline','TimeoutError')));
  error=await failure(()=>fetchCompressed(base,d));
  assert.ok(error instanceof DatasetRequestError&&error.transient,String(error));
});

test('national transport rejects redirects and accepts the direct packaged URL',async t=>{
  const {createServer}=await import('node:http');
  const requested=[];
  const server=createServer((req,res)=>{
    requested.push(req.url);
    if(req.url==='/maps/manifest.json'){
      res.writeHead(302,{Location:'/maps/published.json'});
      res.end();
    }else res.end('{"formatVersion":2}');
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  t.after(()=>{server.closeAllConnections();server.close();});
  const base='http://127.0.0.1:'+server.address().port+'/maps/';
  await assert.rejects(fetchPage(base,'manifest.json'),DatasetRequestError);
  assert.deepEqual(requested,['/maps/manifest.json']);
  const result=await fetchPage(base,'published.json');
  assert.equal(result.value.formatVersion,2);
  assert.deepEqual(requested,['/maps/manifest.json','/maps/published.json']);
});

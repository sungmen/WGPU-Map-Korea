import test from 'node:test';
import assert from 'node:assert/strict';
import {validateMesh,groundSampler,lngLatToLocal,validateBuildingTile,fetchMesh,fetchJson} from '../dist/beta_2/data-loader.js';
import {gzipSync} from 'node:zlib';
import {localToLngLat} from '../dist/projection.js';
const origin={lon:126.978,lat:37.5665};
test('Seoul coordinates roundtrip without global Float32 loss',()=>{
  for(const point of [[0,0],[-23040,23040],[18000,-16000]]) {
    const result=lngLatToLocal(...localToLngLat(...point,origin),origin);
    result.forEach((value,i)=>assert.ok(Math.abs(value-point[i])<1e-6));
  }
});
test('tile decoder rejects count mismatch, incomplete and non-finite vertices',()=>{
  const mesh=new Float32Array(30);mesh[4]=1;
  assert.equal(validateMesh(mesh.buffer,{byteLength:120,vertexCount:3}).length,30);
  assert.throws(()=>validateMesh(mesh.buffer,{vertexCount:6}));
  assert.throws(()=>validateMesh(new ArrayBuffer(40)));
  assert.throws(()=>validateMesh(mesh.buffer,{maxBytes:119}));
  mesh[0]=NaN;assert.throws(()=>validateMesh(mesh.buffer));
});
test('shared ground sampler interpolates and rejects outside coverage',()=>{
  const sampler=groundSampler({origin,extent_m:30,grid:{rows:3,columns:3,step_m:30}},new Float32Array([0,10,20,10,20,30,20,30,40]));
  assert.ok(Math.abs(sampler(...localToLngLat(15,15,origin))-30)<1e-6);
  assert.equal(sampler(...localToLngLat(31,0,origin)),null);
  assert.throws(()=>groundSampler({origin,extent_m:30,grid:{rows:3,columns:3,step_m:30}},new Float32Array(8)));
});
test('building tiles require a complete unique metadata mapping before GPU upload or picking',()=>{
  const mesh=new Float32Array(30);mesh[9]=mesh[19]=mesh[29]=1;
  const b={id:1,globalId:'way/23',bounds:[0,0,10,10]};
  const metadata={buildings:[b]};
  assert.equal(validateBuildingTile(mesh,metadata).metadata,metadata);
  for(const bad of [{},null,{buildings:null},{buildings:[]},{buildings:[b,b]},
    {buildings:[{...b,id:1024}]},{buildings:[{...b,bounds:[0,0,0,10]}]},
    {buildings:[b,{...b,id:2}]}])assert.throws(()=>validateBuildingTile(mesh,bad));
  mesh[29]=2;assert.throws(()=>validateBuildingTile(mesh,metadata));
});
test('downloaded mutable assets revalidate and gzip meshes and JSON decode before GPU admission',async()=>{
  const previous=globalThis.fetch;
  const vertices=new Float32Array(30);vertices[4]=1;
  globalThis.fetch=async(url,options)=>{
    assert.equal(options.cache,'no-cache');
    return new Response(gzipSync(url.endsWith('.json.gz')?JSON.stringify({buildings:[{id:1}]}):new Uint8Array(vertices.buffer)));
  };
  try {
    const mesh=await fetchMesh('data/tile.bin.gz',{byteLength:120,vertexCount:3});
    assert.deepEqual(mesh,vertices);
    assert.deepEqual(await fetchJson('data/metadata.json.gz'),{buildings:[{id:1}]});
    await assert.rejects(()=>fetchMesh('data/tile.bin.gz',{vertexCount:6}));
    globalThis.fetch=async()=>new Response('missing',{status:404});
    await assert.rejects(()=>fetchMesh('data/missing.bin.gz'),/404/);
    await assert.rejects(()=>fetchJson('data/missing.json'),/404/);
  }finally {globalThis.fetch=previous;}
});
test('decoded stream limits reject oversized gzip and short files before GPU upload',async()=>{
  const previous=globalThis.fetch;
  try {
    globalThis.fetch=async()=>new Response(gzipSync(new Uint8Array(360)));
    await assert.rejects(()=>fetchMesh('large.bin.gz',{byteLength:120}),/용량/);
    await assert.rejects(()=>fetchMesh('large.bin.gz',{maxBytes:240}),/용량/);
    globalThis.fetch=async()=>new Response(new Uint8Array(120));
    await assert.rejects(()=>fetchMesh('short.bin',{byteLength:240}),/용량/);
    await assert.rejects(()=>fetchMesh('invalid.bin',{byteLength:-1}),/명세/);
  }finally {globalThis.fetch=previous;}
});

test('JSON decompression and known-size raw grid downloads are bounded before parsing',async()=>{
  const {fetchBytes,decodedJsonBytes}=await import('../dist/beta_2/data-loader.js');
  const previous=globalThis.fetch;
  try {
    globalThis.fetch=async()=>new Response(gzipSync(JSON.stringify({name:'서울',data:'x'.repeat(1000)})));
    await assert.rejects(()=>fetchJson('metadata.json.gz',null,{maxBytes:100}),/용량/);
    const value=await fetchJson('metadata.json.gz');assert.ok(decodedJsonBytes(value)>1000);
    globalThis.fetch=async()=>new Response(new Uint8Array(121));
    await assert.rejects(()=>fetchBytes('grid.bin',{byteLength:120,maxBytes:120}),/용량/);
    globalThis.fetch=async()=>new Response(new Uint8Array(119));
    await assert.rejects(()=>fetchBytes('grid.bin',{byteLength:120,maxBytes:120}),/용량/);
  }finally{globalThis.fetch=previous;}
});

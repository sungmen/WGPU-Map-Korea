import test from 'node:test';
import assert from 'node:assert/strict';
import {WebGpuUnsupportedError,detectWebGpu,isWebGpuUnsupported} from '../dist/beta_3/webgpu-support.js';

test('a browser without navigator.gpu is unsupported',async()=>{
  assert.deepEqual(await detectWebGpu({gpu:undefined,search:''}),{supported:false,reason:'no-api'});
});

test('a GPU API without a usable adapter is unsupported',async()=>{
  assert.deepEqual(await detectWebGpu({gpu:{requestAdapter:async()=>null},search:''}),{supported:false,reason:'no-adapter'});
  assert.deepEqual(await detectWebGpu({gpu:{requestAdapter:async()=>{throw new Error('blocked');}},search:''}),{supported:false,reason:'no-adapter'});
});

test('an adapter means the 3D layer can start',async()=>{
  assert.deepEqual(await detectWebGpu({gpu:{requestAdapter:async()=>({})},search:'?place=seoul'}),{supported:true,reason:null});
});

test('?webgpu=off previews the fallback without asking for an adapter',async()=>{
  let asked=false;
  const gpu={requestAdapter:async()=>{asked=true;return {};}};
  assert.deepEqual(await detectWebGpu({gpu,search:'?place=seoul&webgpu=off'}),{supported:false,reason:'forced'});
  assert.equal(asked,false);
});

test('only the unsupported error skips the reinitialize notice',()=>{
  assert.equal(isWebGpuUnsupported(new WebGpuUnsupportedError('no-api')),true);
  assert.equal(isWebGpuUnsupported(new Error('device lost')),false);
  assert.equal(isWebGpuUnsupported(undefined),false);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {createGpuResource} from '../dist/beta_2/gpu-resource.js';
test('hidden GPU upload is released and re-enabled from the same CPU owner',()=>{
  const cpu={mesh:{handle:{}}},device={},uploads=[],removed=[];
  const gpu=createGpuResource({upload:(d,r)=>uploads.push([d,r]),remove:d=>removed.push(d)});
  assert.equal(gpu.sync(device,cpu),true);assert.equal(gpu.sync(device,cpu),true);
  assert.equal(uploads.length,1);assert.equal(gpu.renderer,device);
  assert.equal(gpu.sync(device,cpu,false),false);assert.deepEqual(removed,[device]);
  gpu.sync(device,cpu,false);assert.equal(removed.length,1);
  gpu.sync(device,cpu);assert.deepEqual(uploads,[[device,cpu],[device,cpu]]);
  gpu.dispose();gpu.dispose();assert.deepEqual(removed,[device,device]);
  assert.equal(gpu.sync(device,cpu),false);assert.equal(uploads.length,2);
});
test('destroyed renderer is forgotten without invoking its freed handle',()=>{
  const old={},next={},cpu={},uploads=[],removed=[];
  const gpu=createGpuResource({upload:(d,r)=>uploads.push([d,r]),remove:d=>removed.push(d)});
  gpu.sync(old,cpu);gpu.forget(old);assert.equal(gpu.renderer,null);
  gpu.sync(next,cpu);assert.deepEqual(removed,[]);assert.deepEqual(uploads,[[old,cpu],[next,cpu]]);
  gpu.forget(old);assert.equal(gpu.renderer,next);gpu.dispose();assert.deepEqual(removed,[next]);
});
test('failed partially allocated upload rolls back before an explicit retry',()=>{
  const device={},cpu={};let fail=true,uploads=0;const removed=[];
  const gpu=createGpuResource({upload:()=>{uploads++;if(fail)throw new Error('configuration failed');},remove:d=>removed.push(d)});
  assert.throws(()=>gpu.sync(device,cpu),/configuration failed/);assert.equal(gpu.renderer,null);assert.deepEqual(removed,[device]);
  fail=false;assert.equal(gpu.sync(device,cpu),true);assert.equal(uploads,2);
  gpu.sync(device,null);assert.equal(gpu.renderer,null);assert.deepEqual(removed,[device,device]);
});

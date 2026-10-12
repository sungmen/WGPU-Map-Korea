import test from 'node:test';
import assert from 'node:assert/strict';
import {createNationalMetrics} from '../dist/beta_3/performance.js';
test('national metrics distinguish an empty frame, rendered geometry and bounded moving intervals',()=>{
  let now=0;const monitor=createNationalMetrics({clock:()=>now,capacity:3});
  now=20;monitor.frame(.5,false,false);assert.equal(monitor.stats.firstGeometry,null);
  now=100;monitor.frame(.3,true,true);now=120;monitor.frame(.2,true,true);
  now=140;monitor.frame(.1,true,true);now=160;monitor.frame(.2,true,true);
  assert.equal(monitor.stats.firstGeometry,100);assert.equal(monitor.stats.submitCpu.count,3);
  assert.equal(monitor.stats.movingFrameInterval.p95,20);monitor.resetMovement();
  now=1000;monitor.frame(.1,true,true);assert.equal(monitor.stats.movingFrameInterval.p95,20);
});
test('national metrics report stream CPU separately and avoid summing overlapping browser heaps',()=>{
  const monitor=createNationalMetrics({capacity:2});
  for(const ms of [999,2,3,NaN])monitor.stream(ms);
  monitor.transfer(1048576);assert.equal(monitor.stats.streamCpu.p95,3);
  const text=monitor.describe({gpu:[1048576,0,0,0,0,4,0,0,0,2097152],usage:{cpuBytes:3145728,transientBytes:0},wasm:4194304});
  assert.match(text,/LOD·표시 갱신 CPU p95 3.00ms/);assert.match(text,/추적 CPU 자원 3.0 \/ 128MiB/);
  assert.match(text,/WASM 예약 heap 4.0MiB/);assert.match(text,/SDK·브라우저 전체 메모리는 별도/);
});

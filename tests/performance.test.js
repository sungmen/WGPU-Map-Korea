import test from 'node:test';
import assert from 'node:assert/strict';
import {summarizeFrames,createPerformanceMonitor} from '../dist/beta_2/performance.js';
test('frame timing stays bounded and first geometry excludes the empty startup frame',()=>{
  let now=100;const m=createPerformanceMonitor({clock:()=>now,capacity:3});
  m.frame(1,false);assert.equal(m.stats.firstGeometry,null);
  now=600;m.frame(2);m.frame(3);m.frame(4);m.frame(NaN);
  assert.deepEqual(m.stats,{count:3,median:3,p95:4,firstGeometry:500});
});
test('empty and percentile samples are defined without an assumed FPS',()=>{
  assert.deepEqual(summarizeFrames([]),{count:0,median:0,p95:0});
  assert.equal(summarizeFrames(Array.from({length:100},(_,i)=>i+1)).p95,95);
});
test('memory report distinguishes allocations and estimates instead of summing overlapping heaps',()=>{
  const m=createPerformanceMonitor();m.frame(.5);
  const text=m.describe({gpu:[1048576,0,0,0,0,4,0,0,1048576,4194304,3,2,160],wasm:8388608,cpuMeshes:2097152,grid:1048576});
  assert.match(text,/GPU 소유 버퍼 2.0 MiB/);assert.match(text,/화면 4.0 MiB 추정/);
  assert.match(text,/CPU 자원 예산 3.0 MiB/);assert.match(text,/WASM 예약 메모리 8.0 MiB/);
});
test('BFCache pagehide preserves resource measurement and a real teardown disconnects once',()=>{
  const previous=Object.fromEntries(['window','location','PerformanceObserver'].map(key=>[key,Object.getOwnPropertyDescriptor(globalThis,key)]));
  const events=new EventTarget();let observer,disconnections=0;
  class FakeObserver {
    constructor(callback){this.callback=callback;observer=this;}
    observe(options){assert.deepEqual(options,{type:'resource',buffered:true});this.active=true;}
    disconnect(){disconnections++;this.active=false;}
    emit(){if(this.active)this.callback({getEntries:()=>[{name:'https://example.test/beta_2/data/tile.bin',encodedBodySize:120,transferSize:0}]});}
  }
  const pagehide=persisted=>{const event=new Event('pagehide');Object.defineProperty(event,'persisted',{value:persisted});events.dispatchEvent(event);};
  try {
    globalThis.window=events;globalThis.location={href:'https://example.test/beta_2/'};globalThis.PerformanceObserver=FakeObserver;
    const monitor=createPerformanceMonitor({clock:()=>0});observer.emit();pagehide(true);pagehide(true);
    assert.equal(disconnections,0);observer.emit();
    const report=()=>monitor.describe({gpu:Array(13).fill(0),wasm:0,cpuMeshes:0,grid:0});
    assert.match(report(),/3D 응답 2개/);
    pagehide(false);pagehide(false);assert.equal(disconnections,1);observer.emit();assert.match(report(),/3D 응답 2개/);
  }finally {
    for(const [key,descriptor]of Object.entries(previous)){if(descriptor)Object.defineProperty(globalThis,key,descriptor);else delete globalThis[key];}
  }
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {QUALITY_PRESETS,qualityDimensions} from '../dist/quality.js';
test('quality presets reduce WebGPU pixels and select supported sample counts',()=>{
  assert.deepEqual(Object.values(QUALITY_PRESETS).map(p=>p.samples),[1,4,4]);
  const economy=qualityDimensions(2000,1000,QUALITY_PRESETS.economy.scale);
  const sharp=qualityDimensions(2000,1000,QUALITY_PRESETS.sharp.scale);
  assert.ok(economy.width*economy.height<sharp.width*sharp.height/2);
});
test('texture limit caps both dimensions while preserving camera aspect ratio',()=>{
  assert.deepEqual(qualityDimensions(16000,8000,1,4096),{width:4096,height:2048});
  assert.deepEqual(qualityDimensions(8000,16000,.85,4096),{width:2048,height:4096});
  assert.deepEqual(qualityDimensions(0,0,.65),{width:1,height:1});
});
test('render dimensions reject non-finite, negative and unsupported scale inputs',()=>{
  for(const args of [[NaN,10,1],[10,-1,1],[10,10,0],[10,10,2],[10,10,1,0]])assert.throws(()=>qualityDimensions(...args));
});

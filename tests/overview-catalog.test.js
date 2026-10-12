import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {validateOverviewCatalog} from '../dist/beta_2/overview-data.js';
const read=name=>JSON.parse(readFileSync(new URL(`../dist/beta_2/data/${name}-catalog.json`,import.meta.url)));
const overview=read('overview'),buildings=read('buildings'),terrain=read('terrain');
test('overview download admission requires the exact detail mapping and bounded valid binary descriptors',()=>{
 assert.equal(validateOverviewCatalog(overview,buildings,terrain),overview);
 for(const mutate of [
  o=>o.instanceStride=40,o=>o.sourceTiles.reverse(),o=>o.sourceTiles[0].bounds[0]++,
  o=>o.tiles[1].gpuId=o.tiles[0].gpuId,o=>o.tiles[0].gpuId=20,o=>o.tiles[0].bounds[2]=o.tiles[0].bounds[0],
  o=>o.tiles[0].lods.coarse.url='data/overview/../../secret.bin.gz',
  o=>o.tiles[0].lods.fine.instanceCount++,o=>o.tiles[0].lods.medium.byteLength++,
  o=>o.lods.coarse.byteLength++,o=>o.totalBuildings++,o=>o.origin.lat++,o=>o.tiles[0].lods.fine.sha256='bad'
 ]){const bad=structuredClone(overview);mutate(bad);assert.throws(()=>validateOverviewCatalog(bad,buildings,terrain),/overview catalogue/);}
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import init,* as module from '../dist/pkg/korea_map.js';
import {selectStableNativeTiles} from '../dist/beta_2/native-resources.js';
import {createTileStream} from '../dist/beta_2/tile-stream.js';
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});

const tile=(key,x)=>({key,bounds:[x,0,x+10,10],byteLength:120});
const makeIndex=tiles=>new module.TileIndex(new Float64Array(tiles.flatMap(t=>t.bounds)),tiles.map(t=>t.key));

test('native guarded camera movement preserves installed shape handles without reupload and remains bounded',async()=>{
  const tiles=[tile('a',0),tile('b',10),tile('c',20),tile('d',30)],index=makeIndex(tiles);
  const loads=[],uploads=[],removals=[];let stream;
  stream=createTileStream({maxActive:2,maxCached:4,maxBytes:240,
    selectTiles:(catalog,bounds,center,limit)=>selectStableNativeTiles(index,catalog,bounds,center,limit,
      stream.getActive().map(({tile})=>tile)),
    load:async tile=>{loads.push(tile.key);return {mesh:new Float32Array(30)};},
    upload:(tile,resource)=>uploads.push({key:tile.key,resource}),remove:tile=>removals.push(tile.key)});
  const update=(bounds,center)=>stream.update({tiles,bounds,center,lod:'fine'});
  try {
    update([1,1,19,9],[5,5]);await stream.idle();
    const original=stream.getActive();assert.deepEqual(original.map(({tile})=>tile.key),['a','b']);
    for(const center of [[25,5],[27,5],[22,5]]){
      update([11,1,31,9],center);await stream.idle();
      assert.deepEqual(stream.getActive().map(({tile})=>tile.key),['a','b']);
      assert.equal(stream.getActive()[0].resource,original[0].resource);
      assert.equal(stream.stats.active,2);assert.ok(stream.stats.bytes<=240);
    }
    assert.equal(loads.length,2);assert.equal(uploads.length,2);assert.deepEqual(removals,[]);
    // After both shapes leave the20% guard, replacements use the same caps.
    update([24.01,1,44.01,9],[34,5]);await stream.idle();
    assert.deepEqual(stream.getActive().map(({tile})=>tile.key).sort(),['c','d']);
    assert.deepEqual(removals.sort(),['a','b']);assert.equal(loads.length,4);
    assert.ok(stream.stats.bytes<=240);assert.ok(stream.stats.active<=2);
    stream.resetGpu();await stream.idle();assert.equal(loads.length,4);
    assert.equal(uploads.length,6,'recovery restores retained CPU owners once');
  }finally{stream.dispose();index.free();}
});

test('native guard requests complete retained detail foundations and ignores distant former buildings',()=>{
  const tiles=[tile('a',0),tile('b',10),tile('c',20)],index=makeIndex(tiles);
  try {
    const support={bounds:[10.5,1,29.9,9]};
    const ground=selectStableNativeTiles(index,tiles,[0,0,10,10],[5,5],144,[tiles[0]],[support],true);
    assert.deepEqual(ground.map(t=>t.key),['a','b','c']);
    assert.deepEqual(Array.from(module.coverage_mask(new Float64Array(support.bounds),new Float64Array(ground.flatMap(t=>t.bounds)))),[1]);
    const remote={bounds:[20,1,29,9]};
    assert.deepEqual(selectStableNativeTiles(index,tiles,[0,0,10,10],[5,5],144,[tiles[0]],[remote],true).map(t=>t.key),['a','b']);
    assert.equal(selectStableNativeTiles(index,tiles,[0,0,10,10],[5,5],2,[tiles[0]],[support],true).length,2);
  }finally{index.free();}
});

test('native detailed shape hysteresis preserves zoom noise and releases on clear zoom out or layer disable',()=>{
  let policy=module.building_view_policy_stable(14.3,true,1);assert.equal(policy,6);
  for(const zoom of [14.29,14.1,14.299,14.06]){policy=module.building_view_policy_stable(zoom,true,policy);assert.equal(policy,6);}
  assert.equal(module.building_view_policy_stable(14.04,true,policy),1);
  assert.equal(module.building_view_policy_stable(14.2,false,policy),1);
});

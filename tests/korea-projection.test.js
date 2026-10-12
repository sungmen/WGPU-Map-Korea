import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {MercatorCoordinate} from 'maplibre-gl';
import init,{mercator_from_lng_lat,lng_lat_from_mercator,GroundAtlas} from '../dist/pkg/korea_map.js';
await init({module_or_path:readFileSync(new URL('../dist/pkg/korea_map_bg.wasm',import.meta.url))});
const places=[[126.978,37.5665],[129.0756,35.1796],[127.3845,36.3504],[126.8526,35.1595],
  [126.5312,33.4996],[130.9028,37.4845],[131.867,37.242],[124.718,37.966]];
test('national Rust coordinates match the installed map SDK in cities and remote islands',()=>{
  for(const [lon,lat] of places){
    const actual=mercator_from_lng_lat(lon,lat),expected=MercatorCoordinate.fromLngLat([lon,lat]);
    assert.ok(Math.abs(actual[0]-expected.x)<1e-14);
    assert.ok(Math.abs(actual[1]-expected.y)<1e-14);
    const restored=lng_lat_from_mercator(...actual);
    assert.ok(Math.abs(restored[0]-lon)<1e-10);assert.ok(Math.abs(restored[1]-lat)<1e-10);
  }
  assert.throws(()=>mercator_from_lng_lat(NaN,37));
  assert.throws(()=>mercator_from_lng_lat(127,90));
});
test('national ground sampling converts altitude with the SDK scale at each latitude',()=>{
  for(const [lon,lat] of places){
    const p=MercatorCoordinate.fromLngLat([lon,lat],100),side=1/8192;
    const x=Math.floor(p.x/side)*side,z=Math.floor(p.y/side)*side,atlas=new GroundAtlas();
    try{
      atlas.insert('ground',new Float32Array(129*129).fill(p.z),new Uint8Array(129*129).fill(1),x,z,side);
      atlas.set_active(['ground']);
      assert.ok(Math.abs(atlas.sample_ground(lon,lat)-100)<.005,'Float32 altitude remains within 5mm');
      atlas.set_active([]);assert.equal(atlas.sample_ground(lon,lat),undefined);
    }finally{atlas.free();}
  }
});

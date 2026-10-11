import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {localToLngLat} from '../dist/projection.js';
const data=JSON.parse(readFileSync(new URL('../dist/data/subway.json',import.meta.url),'utf8'));

test('subway geometry shares the map origin and keeps official station coordinates/depths',()=>{
  assert.deepEqual(data.stations.map(station=>[station.name,station.depth_m]),
    [['인접역1',17.58],['기준 지역',14.01],['인접역2',18.7]]);
  for(const station of data.stations) {
    const [lon,lat]=localToLngLat(station.x,station.z,data.origin);
    assert.ok(Math.abs(lon-station.lon)<1e-9);
    assert.ok(Math.abs(lat-station.lat)<1e-9);
    assert.ok(station.display_height_m<0);
  }
  assert.match(data.height_method,/interpolated between stations/);
  assert.equal(data.tube_width_is_display_only,true);
  assert.ok(data.paths.length>0);
  for(const path of data.paths) {
    assert.ok(Number.isInteger(path.osm_way_id));
    assert.ok(path.points_local_m.length>=2);
    for(const [x,y,z] of path.points_local_m) {
      assert.ok([x,y,z].every(Number.isFinite));
      assert.ok(Math.abs(x)<=data.extent_m+1e-6 && Math.abs(z)<=data.extent_m+1e-6);
      assert.ok(y<0);
    }
  }
});

test('published subway mesh has complete, finite triangles with a consistent vertex format',()=>{
  const bytes=readFileSync(new URL('../dist/data/subway.bin',import.meta.url));
  assert.equal(bytes.length,data.vertex_count*40);
  assert.equal(data.vertex_count%3,0);
  const view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
  for(let offset=0;offset<bytes.length;offset+=40) {
    for(let field=0;field<10;field++)assert.ok(Number.isFinite(view.getFloat32(offset+field*4,true)));
    const y=view.getFloat32(offset+4,true);
    assert.ok(y>=-25 && y<=4,'tube and station markers remain near the rail profile');
  }
});

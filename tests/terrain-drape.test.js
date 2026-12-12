import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {tileCoordinates} from '../dist/beta_3/terrain-data.js';
import {createTerrainDrape, DEM_SIZE, terrainRgb} from '../dist/beta_3/terrain-drape.js';
import init, {GroundAtlas, lng_lat_from_mercator} from '../dist/pkg/korea_map.js';

await init({module_or_path: readFileSync(new URL('../dist/pkg/korea_map_bg.wasm', import.meta.url))});

const size = 129;
const circumference = 2 * Math.PI * 6_371_008.8;
const packedHeight = (metres, row) => metres * Math.cosh(Math.PI * (1 - 2 * row)) / circumference;

function rgbHeight(rgba, x, y) {
  const i = (y * DEM_SIZE + x) * 4;
  assert.equal(rgba[i + 3], 255);
  return (rgba[i] * 65536 + rgba[i + 1] * 256 + rgba[i + 2]) / 10 - 10_000;
}

function grid(key, heightAt) {
  const heights = new Float32Array(size * size);
  const validity = new Uint8Array(size * size).fill(1);
  const {bounds, side} = tileCoordinates(key);
  for (let y = 0; y < size; y++) {
    const worldY = bounds[1] + y / (size - 1) * side;
    for (let x = 0; x < size; x++) heights[y * size + x] = packedHeight(heightAt(x, y), worldY);
  }
  return {key: 'terrain:' + key, bounds, heights, validity};
}

test('raster drape and WebGPU ground agree for the same coordinates on mixed-LOD terrain', () => {
  const coordinates = [12, 3492, 1588];
  const parent = grid('12/3492/1588', (x, y) => 200 + x + 2 * y + (x % 2) * .3);
  const child = grid('13/6985/3176', (x, y) => 500 - x + 2 * y + (y % 2) * .3);
  child.validity[32 * size + 65] = 0;
  const atlas = new GroundAtlas();
  try {
    for (const tile of [parent, child]) {
      const [west, north, east] = tile.bounds;
      atlas.insert(tile.key, tile.heights, tile.validity, west, north, east - west);
    }
    for (const tiles of [[parent], [child, parent]]) {
      atlas.set_active(tiles.map(tile => tile.key));
      const rgb = terrainRgb(tiles, coordinates);
      const samples = [[.04,.04], [.75,.125], [.73,.31], [.94,.66]];
      const side = 2 ** -coordinates[0];
      for (const [u, v] of samples) {
        const x = Math.floor(u * DEM_SIZE), y = Math.floor(v * DEM_SIZE);
        const [lng, lat] = lng_lat_from_mercator(
          (coordinates[1] + (x + .5) / DEM_SIZE) * side,
          (coordinates[2] + (y + .5) / DEM_SIZE) * side);
        const webgpu = atlas.sample_ground(lng, lat);
        assert.ok(Math.abs(rgbHeight(rgb, x, y) - webgpu) < .051);
      }
    }
  } finally {atlas.free();}
});

test('a child DEM tile covers the correct parent quadrant and leaves missing ground flat', () => {
  const parent = grid('12/3492/1588', (x, y) => 200 + x + 2 * y);
  const target = [13, 6985, 3176];
  const rgb = terrainRgb([parent], target);
  const halfPixelHeight = 96 / DEM_SIZE;
  assert.ok(Math.abs(rgbHeight(rgb, 0, 0) - (264 + halfPixelHeight)) < .051);
  assert.ok(Math.abs(rgbHeight(rgb, DEM_SIZE - 1, DEM_SIZE - 1) - (456 - halfPixelHeight)) < .051);
  parent.validity.fill(0);
  assert.equal(rgbHeight(terrainRgb([parent], target), DEM_SIZE - 1, DEM_SIZE - 1), 0);
});

function drapeHarness(t, createBitmap = async () => ({close() {}}), getResidentTerrain) {
  const listeners = new Map(), frames = new Map(), refreshes = [];
  const visible = new Set();
  const scope = new AbortController();
  t.after(() => scope.abort());
  let clock = 0, frame = 0, terrain, source, handler;
  t.mock.method(performance, 'now', () => clock);
  for (const [key, value] of Object.entries({
    requestAnimationFrame(callback) {frames.set(++frame, callback); return frame;},
    cancelAnimationFrame(id) {frames.delete(id);},
    ImageData: class {constructor(data) {this.data = data;}}, createImageBitmap: createBitmap,
  })) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, {value, configurable:true});
    t.after(() => original ? Object.defineProperty(globalThis, key, original) : delete globalThis[key]);
  }
  const map = {
    on(event, fn) {listeners.set(event, fn);},
    off(event) {listeners.delete(event);},
    getTerrain: () => terrain,
    setTerrain(value) {terrain = value;},
    getSource: () => source,
    addSource(_id, value) {source = value;},
    removeSource() {source = undefined;},
    refreshTiles(_id, tiles) {
      refreshes.push(tiles.filter(({z,x,y}) => visible.has(`${z}/${x}/${y}`)));
    },
  };
  const drape = createTerrainDrape({map, maplibre:{addProtocol(_name, fn) {handler = fn;}, removeProtocol() {}},
    getManifest:() => ({geographicBounds:[120, 33, 133, 40]}), getResidentTerrain, signal:scope.signal});
  return {
    drape, refreshes, visible, map,
    get pendingFrames() {return frames.size;},
    protocol: (coords) => handler({url:'wgpu-dem://tiles/' + coords}, new AbortController()),
    complete(z, x, y, tile) {listeners.get('sourcedata')({sourceId:'national-dem', coord:{canonical:{z,x,y}}, tile});},
    error(z, x, y, sourceId = 'national-dem') {listeners.get('error')({sourceId, tile:{tileID:{canonical:{z,x,y}}}});},
    move() {listeners.get('move')();},
    frame(elapsed = 101) {
      clock += elapsed;
      const callbacks = [...frames.values()];
      frames.clear();
      for (const callback of callbacks) callback();
    },
  };
}

test('partial DEM coverage uses only a resident ancestor and releases it when the children cover the tile', async t => {
  const key = '12/3492/1588';
  const parent = grid(key, () => 120);
  const children = ['13/6984/3176','13/6985/3176','13/6984/3177','13/6985/3177']
    .map((key, i) => grid(key, () => 210 + i));
  const lookups = [];
  const h = drapeHarness(t, async ({data}) => ({data, close() {}}), id => {
    lookups.push(id);
    return id === key ? parent : undefined;
  });
  h.visible.add(key);
  async function sample(tiles) {
    h.drape.setEnabled(true, tiles);
    h.frame();
    const {data:{data}} = await h.protocol(key);
    h.complete(12, 3492, 1588);
    return [128,384].flatMap(y => [128,384].map(x => rgbHeight(data, x, y)));
  }
  assert.deepEqual(await sample([parent]), [120,120,120,120]);
  assert.deepEqual(await sample([children[0]]), [210,120,120,120]);
  const missing = grid('13/6984/3176', () => 210);
  missing.validity.fill(0);
  assert.deepEqual(await sample([missing]), [0,120,120,120], 'invalid triangles remain missing');
  const seaLevel = grid('13/6984/3176', () => 0);
  assert.deepEqual(await sample([seaLevel]), [0,120,120,120], 'real sea level is not a gap');
  lookups.length = 0;
  assert.deepEqual(await sample(children), [210,211,212,213]);
  assert.deepEqual(lookups, [], 'complete coverage never looks up inactive parents');
  assert.equal(h.refreshes.length, 4);
});

test('a failed MapLibre decode retries at rest and successful loading resets the retry budget', async t => {
  t.mock.timers.enable({apis:['setTimeout']});
  const h = drapeHarness(t);
  const coord = '12/3492/1588';
  h.visible.add(coord);
  h.drape.setEnabled(true, [grid(coord, () => 220)]);
  await h.protocol(coord);
  h.error(12, 3492, 1588, 'other-source');
  h.move();
  assert.equal(h.pendingFrames, 0);
  h.error(12, 3492, 1588);
  assert.equal(h.pendingFrames, 0);
  t.mock.timers.tick(249);
  h.frame(249);
  assert.deepEqual(h.refreshes, [], 'an error must wait before retrying');
  t.mock.timers.tick(1);
  h.frame(1);
  assert.deepEqual(h.refreshes, [[{z:12,x:3492,y:1588}]]);
  await h.protocol(coord);
  h.complete(12, 3492, 1588);
  h.move();
  assert.equal(h.pendingFrames, 0);
  h.error(12, 3492, 1588);
  t.mock.timers.tick(250);
  h.frame(250);
  assert.equal(h.refreshes.length, 2, 'success restores the first retry delay');
});

test('idle DEM retries are bounded and leaving the viewport does not sustain a timer', async t => {
  t.mock.timers.enable({apis:['setTimeout']});
  const h = drapeHarness(t);
  const coord = '12/3492/1588';
  h.visible.add(coord);
  h.drape.setEnabled(true, [grid(coord, () => 220)]);
  for (const delay of [250, 750, 2000]) {
    await h.protocol(coord);
    h.error(12, 3492, 1588);
    t.mock.timers.tick(delay);
    h.frame(delay);
  }
  await h.protocol(coord);
  h.error(12, 3492, 1588);
  t.mock.timers.tick(10_000);
  h.move();
  h.frame(10_000);
  assert.equal(h.refreshes.length, 3);

  h.drape.setEnabled(true, [grid(coord, () => 280)]);
  h.frame();
  assert.equal(h.refreshes.length, 4, 'new content clears an exhausted retry budget');
  await h.protocol(coord);
  h.error(12, 3492, 1588);
  h.visible.delete(coord);
  t.mock.timers.tick(250);
  h.frame(250);
  assert.deepEqual(h.refreshes.at(-1), []);
  t.mock.timers.tick(10_000);
  h.frame(10_000);
  assert.equal(h.refreshes.length, 5);

  h.visible.add(coord);
  await h.protocol(coord);
  h.error(12, 3492, 1588);
  h.drape.setEnabled(false, []);
  t.mock.timers.tick(10_000);
  h.frame(10_000);
  assert.equal(h.refreshes.length, 5, 'disabling terrain cancels the pending retry');
});

test('a changed DEM repairs the cached neighbor edge without a second raster request', async t => {
  const h = drapeHarness(t);
  const aKey = '12/3492/1588', bKey = '12/3493/1588';
  const west = grid(aKey, () => 100), east = grid(bKey, () => 200);
  function dem(height) {
    return {height, dim:DEM_SIZE, edges:new Map(),
      backfillBorder(donor, dx, dy) {this.edges.set(`${dx}/${dy}`, donor.height);}};
  }
  function tile(x, height) {
    return {tileID:{key:String(x)}, dem:dem(height), neighboringTiles:{}};
  }
  const left = tile(3492, 100), right = tile(3493, 200);
  left.neighboringTiles['3493'] = {backfilled:true};
  right.neighboringTiles['3492'] = {backfilled:true};
  left.dem.backfillBorder(right.dem, 1, 0);
  right.dem.backfillBorder(left.dem, -1, 0);
  h.visible.add(aKey);
  h.visible.add(bKey);
  h.drape.setEnabled(true, [west, east]);
  await h.protocol(aKey);
  h.complete(12, 3492, 1588, left);
  await h.protocol(bKey);
  h.complete(12, 3493, 1588, right);
  assert.equal(right.dem.edges.get('-1/0'), 100);
  right.needsTerrainPrepare = right.needsHillshadePrepare = right.needsColorReliefPrepare = false;
  h.visible.delete(bKey);
  h.drape.setEnabled(true, [grid(aKey, () => 160), east]);
  h.frame();
  assert.deepEqual(h.refreshes, [[{z:12, x:3492, y:1588}]]);
  await h.protocol(aKey);
  left.dem = dem(160);
  left.neighboringTiles['3493'] = {backfilled:false};
  h.complete(12, 3492, 1588, left);
  assert.equal(left.dem.edges.get('1/0'), 200);
  assert.equal(right.dem.edges.get('-1/0'), 160);
  assert.ok(right.needsTerrainPrepare && right.needsHillshadePrepare && right.needsColorReliefPrepare);
  h.visible.add(bKey);
  h.move();
  h.frame();
  assert.equal(h.refreshes.length, 1, 'the neighbor retains its raster and repaired edges on return');
});

test('an ancestor arriving or leaving without a camera change never publishes a partial raster', async t => {
  const key = '12/3492/1588';
  const child = grid('13/6984/3176', () => 210);
  const active = [child];
  let parent;
  const h = drapeHarness(t, async ({data}) => ({data, close() {}}), id => id === key ? parent : undefined);
  h.visible.add(key);
  h.drape.setEnabled(true, active, 1);
  assert.equal((await h.protocol(key)).data, null);
  h.complete(12, 3492, 1588);

  parent = grid(key, () => 120);
  h.drape.setEnabled(true, active, 2);
  h.frame();
  const {data:{data}} = await h.protocol(key);
  assert.equal(rgbHeight(data, 128, 128), 210);
  assert.equal(rgbHeight(data, 384, 384), 120);
  h.complete(12, 3492, 1588);
  assert.equal(h.refreshes.length, 1);

  parent = undefined;
  h.drape.setEnabled(true, active, 3);
  h.frame();
  h.move();
  assert.equal(h.pendingFrames, 0);
  assert.equal(h.refreshes.length, 1, 'eviction must leave the published DEM in place');
  assert.equal((await h.protocol(key)).data, null);
});

test('drape refreshes only changed DEM coordinates and retries an offscreen tile on return', async t => {
  const h = drapeHarness(t);
  const left = grid('12/3492/1588', () => 200), right = grid('12/3493/1588', () => 300);
  const coords = ['12/3492/1588', '12/3493/1588'];
  h.drape.setEnabled(true, [left, right]);
  const source = h.map.getSource();
  for (const [i, coord] of coords.entries()) {
    h.visible.add(coord);
    await h.protocol(coord);
    h.complete(12, 3492 + i, 1588);
  }
  h.visible.delete(coords[0]);
  const refinedLeft = grid('12/3492/1588', () => 250);
  h.drape.setEnabled(true, [refinedLeft, right]);
  h.frame();
  assert.deepEqual(h.refreshes, [[]]);
  h.visible.add(coords[0]);
  h.move();
  h.frame();
  assert.deepEqual(h.refreshes.at(-1), [{z:12, x:3492, y:1588}]);
  await h.protocol(coords[0]);
  h.complete(12, 3492, 1588);
  h.move();
  assert.equal(h.pendingFrames, 0, 'movement alone has no DEM work');
  h.frame();
  assert.equal(h.refreshes.length, 2);
  assert.equal(h.map.getSource(), source);
});

test('temporary GPU coverage gaps keep a loaded DEM and return no image for a cold tile', async t => {
  let rasters = 0;
  const h = drapeHarness(t, async () => {rasters++; return {close() {}};});
  const left = grid('12/3492/1588', () => 200), right = grid('12/3493/1588', () => 300);
  h.drape.setEnabled(true, [left]);
  h.visible.add('12/3492/1588');
  assert.ok((await h.protocol('12/3492/1588')).data);
  h.complete(12, 3492, 1588);
  h.drape.setEnabled(true, []);
  h.frame();
  h.move();
  assert.deepEqual(h.refreshes, []);
  assert.equal(h.pendingFrames, 0);
  h.visible.add('12/3493/1588');
  assert.equal((await h.protocol('12/3493/1588')).data, null);
  h.complete(12, 3493, 1588);
  assert.equal(rasters, 1);
  h.drape.setEnabled(true, [left, right]);
  h.frame();
  assert.deepEqual(h.refreshes, [[{z:12, x:3493, y:1588}]]);
  assert.ok((await h.protocol('12/3493/1588')).data);
  h.complete(12, 3493, 1588);
  assert.equal(rasters, 2);
});

test('reloading the same verified grid does not invalidate its raster DEM', async t => {
  const h = drapeHarness(t);
  const signature = 'a'.repeat(64) + ':' + 'b'.repeat(64);
  const original = {...grid('12/3492/1588', () => 200), signature};
  h.drape.setEnabled(true, [original]);
  h.visible.add('12/3492/1588');
  await h.protocol('12/3492/1588');
  h.complete(12, 3492, 1588);
  const replacement = {...grid('12/3492/1588', () => 200), signature};
  h.drape.setEnabled(true, [replacement]);
  h.frame();
  assert.deepEqual(h.refreshes, []);
  const changed = {...grid('12/3492/1588', () => 250), signature:'c'.repeat(64) + ':' + 'b'.repeat(64)};
  h.drape.setEnabled(true, [changed]);
  h.frame();
  assert.deepEqual(h.refreshes, [[{z:12, x:3492, y:1588}]]);
});

test('the next real DEM refresh waits for the in-flight bitmap to finish', async t => {
  let finish;
  const h = drapeHarness(t, () => new Promise(resolve => {finish = resolve;}));
  const coordinate = '12/3492/1588';
  h.drape.setEnabled(true, [grid(coordinate, () => 200)]);
  h.visible.add(coordinate);
  const first = h.protocol(coordinate);
  h.drape.setEnabled(true, [grid(coordinate, () => 300)]);
  h.frame();
  assert.deepEqual(h.refreshes, []);
  finish({close() {}});
  await first;
  h.complete(12, 3492, 1588);
  h.frame();
  assert.deepEqual(h.refreshes, [[{z:12, x:3492, y:1588}]]);
});

test('drape discards results across disable and restores the source after a style change', async t => {
  let resolveBitmap, closed = 0;
  const h = drapeHarness(t, () => new Promise(resolve => {resolveBitmap = resolve;}));
  const tiles = [grid('12/3492/1588', () => 200)];
  h.drape.setEnabled(true, tiles);
  const pending = h.protocol('12/3492/1588');
  h.drape.setEnabled(false);
  h.drape.setEnabled(true, tiles);
  resolveBitmap({close() {closed++;}});
  await assert.rejects(pending, {name:'AbortError'});
  assert.equal(closed, 1);
  h.map.setTerrain(null);
  h.map.removeSource();
  h.drape.setEnabled(true, tiles);
  assert.equal(h.map.getTerrain().source, 'national-dem');
  assert.equal(h.map.getSource().tiles[0], 'wgpu-dem://tiles/{z}/{x}/{y}');
});

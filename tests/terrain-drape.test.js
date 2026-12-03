import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {tileCoordinates} from '../dist/beta_3/terrain-data.js';
import {DEM_SIZE, terrainRgb} from '../dist/beta_3/terrain-drape.js';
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

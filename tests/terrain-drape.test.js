import assert from 'node:assert/strict';
import test from 'node:test';
import {terrainRgb} from '../dist/beta_3/terrain-drape.js';

const size = 129;
const circumference = 2 * Math.PI * 6_371_008.8;
const packedHeight = (metres, row) => metres * Math.cosh(Math.PI * (1 - 2 * row)) / circumference;

function rgbHeight(rgba, x, y) {
  const i = (y * 128 + x) * 4;
  assert.equal(rgba[i + 3], 255);
  return (rgba[i] * 65536 + rgba[i + 1] * 256 + rgba[i + 2]) / 10 - 10_000;
}

test('raster drape uses physical metres and samples the proper quadrant of a fallback parent', () => {
  const source = [12, 3492, 1588];
  const target = [13, 6985, 3176];
  const heights = new Float32Array(size * size);
  const validity = new Uint8Array(size * size).fill(1);
  for (let y = 0; y < size; y++) {
    const latitude = (source[2] + y / 128) / 4096;
    for (let x = 0; x < size; x++) heights[y * size + x] = packedHeight(200 + x + 2 * y, latitude);
  }
  const rgb = terrainRgb({heights, validity}, target, source);
  assert.ok(Math.abs(rgbHeight(rgb, 0, 0) - 264.75) < .051);
  assert.ok(Math.abs(rgbHeight(rgb, 127, 127) - 455.25) < .051);
  validity.fill(0);
  assert.equal(rgbHeight(terrainRgb({heights, validity}, target, source), 127, 127), 0);
});

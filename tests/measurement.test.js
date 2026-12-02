import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFile} from 'node:fs/promises';
import test from 'node:test';
import {gzipSync} from 'node:zlib';
import {createTerrainProfileSampler, MAX_PROFILE_SAMPLES} from '../dist/beta_3/measurement-ground.js';
import {horizontalDistance, measurementPath, profileGeometry, projectMeasurementRoute} from '../dist/beta_3/measurement.js';
import * as wasm from '../dist/pkg/korea_map.js';

const origin = {lng: 126.978, lat: 37.5665};
const south = {lng: 126.9883, lat: 37.5511};
const north = {lng: 126.978, lat: 38.5};
const GRID = 129 * 129;
const dataset = 'measurement-fixture';
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const moduleReady = wasm.default({module_or_path: await readFile(new URL('../dist/pkg/korea_map_bg.wasm', import.meta.url))});

test('horizontal distance includes every waypoint and the profile sample count stays bounded', () => {
  assert.equal(horizontalDistance(origin, origin), 0);
  assert.ok(Math.abs(horizontalDistance(origin, south) - 1938) < 2);
  const route = Array.from({length: 24}, (_, i) => i % 2 ? south : north);
  const measured = measurementPath(route);
  assert.equal(measured.samples[0].distance, 0);
  assert.equal(measured.samples.at(-1).distance, measured.distance);
  assert.ok(measured.samples.length <= MAX_PROFILE_SAMPLES);
  for (const waypoint of route) {
    assert.ok(measured.samples.some(point => point.lat === waypoint.lat && point.lng === waypoint.lng));
  }
  assert.equal(measurementPath([origin, origin]).distance, 0);
});

test('the profile retains zero and breaks at gaps', () => {
  const points = Array.from({length: 5}, (_, i) => ({distance: 50 * i}));
  const chart = profileGeometry(points, [0, 3, null, -2, 6], 200);
  assert.deepEqual([chart.minimum, chart.maximum], [-2, 6]);
  assert.deepEqual(chart.segments.map(segment => segment.length), [2, 2]);
  assert.equal(profileGeometry(points, points.map(() => null), 200), null);
});

test('the foreground line projects terrain samples but marks only the waypoints', () => {
  const waypoints = [{lng: 0, lat: 0}, {lng: 2, lat: 0}];
  const samples = [waypoints[0], {lng: 1, lat: 0}, waypoints[1]];
  const project = ([lng]) => ({x: (lng + 1) * 10, y: lng === 1 ? 13 : 30});
  assert.deepEqual(projectMeasurementRoute(waypoints, [], project), {
    path: 'M10,30L30,30', markers: [{x: 10, y: 30}, {x: 30, y: 30}],
  });
  assert.deepEqual(projectMeasurementRoute(waypoints, samples, project), {
    path: 'M10,30L20,13L30,30', markers: [{x: 10, y: 30}, {x: 30, y: 30}],
  });
  assert.deepEqual(projectMeasurementRoute(waypoints, samples,
    ([lng]) => lng === 1 ? {x: NaN, y: NaN} : project([lng])), {
    path: 'M10,30M30,30', markers: [{x: 10, y: 30}, {x: 30, y: 30}],
  });
});

function fixtureFiles() {
  const files = new Map();
  function payload(url, raw) {
    const compressed = gzipSync(raw);
    files.set(url, compressed);
    return {url, byteLength: raw.length, compressedByteLength: compressed.length,
      sha256: sha256(compressed), uncompressedSha256: sha256(raw)};
  }
  function node(z, x, y, valid, children) {
    const key = `${z}/${x}/${y}`;
    const side = 2 ** -z, west = x * side, north = y * side;
    const origin = [west, 0, north], bounds = [west, north, west + side, north + side];
    const ground = Buffer.alloc(GRID * 4);
    if (!valid) for (let i = 0; i < GRID; i++) ground.writeFloatLE(NaN, 4 * i);
    const terrain = {key: 'terrain:' + key, gridSize: 129, origin, bounds,
      ground: payload(`terrain/${key}.ground.gz`, ground),
      validity: payload(`terrain/${key}.valid.gz`, Buffer.alloc(GRID, valid))};
    const raw = Buffer.from(JSON.stringify({datasetId: dataset, key, origin, bounds, children, terrain}));
    const url = `nodes/${key}.json`;
    files.set(url, raw);
    return {key, origin, bounds, url, pageBytes: raw.length, pageSha256: sha256(raw)};
  }
  const child = node(8, 218, 99, 0, []);
  const root = node(7, 109, 49, 1, [child]);
  return {files, manifest: {datasetId: dataset, rootZoom: 7, leafZoom: 8, roots: [root]}};
}

test('the verified WASM sampler preserves a valid zero and a deepest-tile nodata gap', async t => {
  await moduleReady;
  const {files, manifest} = fixtureFiles();
  const requests = [];
  t.mock.method(globalThis, 'fetch', async (url, {signal}) => {
    signal.throwIfAborted();
    const path = new URL(url).pathname.slice(1);
    requests.push(path);
    const content = files.get(path);
    return content ? new Response(content) : new Response(null, {status: 404});
  });
  const sampler = createTerrainProfileSampler({base: 'https://fixture.test/', dataset,
    getManifest: () => manifest, getModule: () => wasm});
  const values = await sampler([north, origin, south, {lng: 127, lat: 30}], new AbortController().signal);
  assert.deepEqual(values, [
    {height: 0, level: 7, state: 'ready'},
    {height: null, level: 8, state: 'missing'},
    {height: null, level: 8, state: 'missing'},
    {height: null, level: null, state: 'missing'},
  ]);
  assert.equal(new Set(requests).size, requests.length);
  assert.ok(requests.every(path => path.startsWith('nodes/') || /\.(ground|valid)\.gz$/.test(path)));
  const count = requests.length;
  assert.deepEqual(await sampler([north, origin], new AbortController().signal), values.slice(0, 2));
  assert.equal(requests.length, count);
});

test('invalid page integrity is distinct from missing terrain and is retryable', async t => {
  await moduleReady;
  const {files, manifest} = fixtureFiles();
  const root = manifest.roots[0].url;
  let mismatch = true;
  t.mock.method(globalThis, 'fetch', async (url, {signal}) => {
    signal.throwIfAborted();
    const path = new URL(url).pathname.slice(1);
    const content = files.get(path);
    return new Response(path === root && mismatch ? Buffer.alloc(content.length) : content);
  });
  const sampler = createTerrainProfileSampler({base:'https://fixture.test/', dataset,
    getManifest: () => manifest, getModule: () => wasm});
  const controller = new AbortController();
  assert.deepEqual(await sampler([north], controller.signal), [{height: null, level: null, state: 'error'}]);
  mismatch = false;
  assert.deepEqual(await sampler([north], controller.signal), [{height: 0, level: 7, state: 'ready'}]);
  controller.abort();
  await assert.rejects(sampler([north], controller.signal), {name: 'AbortError'});
});

test('invalid manifest roots are rejected before allocating the WASM terrain atlas', async () => {
  const {manifest} = fixtureFiles();
  const validRoot = manifest.roots[0];
  let allocations = 0;
  const module = {GroundAtlas: class {constructor() {allocations++;}}};
  const sampler = createTerrainProfileSampler({base: 'https://fixture.test/', dataset,
    getManifest: () => manifest, getModule: () => module});
  const signal = new AbortController().signal;
  manifest.roots = [null];
  await assert.rejects(sampler([north], signal), /전국 지형 목록/);
  manifest.roots = [validRoot, validRoot];
  await assert.rejects(sampler([north], signal), /중복 타일/);
  assert.equal(allocations, 0);
});

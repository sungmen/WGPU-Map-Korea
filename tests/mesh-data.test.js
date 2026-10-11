import test from 'node:test';
import assert from 'node:assert/strict';
import {readLayerData, validateMesh} from '../dist/mesh-data.js';

const building = id => ({id, bounds: [-10, -10, 10, 10]});

function fixture(id, overrides = {}) {
  const definition = {id, metadataUrl: `./data/${id}.json`, meshUrl: `./data/${id}.bin`};
  const metadata = {
    extent_m: 30,
    ...(id === 'buildings' ? {buildings: [building(1)]} : {vertex_count: 3}),
    ...(['terrain', 'city'].includes(id) ? {
      origin: {lon: 127.16, lat: 37.55}, grid_size: 3, grid_step_m: 30
    } : {}),
    ...(id === 'city' ? {edge_blend_m: 10} : {}),
    ...overrides
  };
  const mesh = new Float32Array(30);
  if (id === 'buildings') {
    for (let index = 9; index < mesh.length; index += 10) mesh[index] = 1;
  }
  const grid = new Float32Array(9).fill(20);
  const routes = new Map([
    [definition.metadataUrl, {json: async () => metadata}],
    [definition.meshUrl, {arrayBuffer: async () => mesh.buffer}],
    [`./data/${id}-grid.bin`, {arrayBuffer: async () => grid.buffer}]
  ]);
  const requests = [];
  const fetcher = async url => {
    requests.push(url);
    assert.ok(routes.has(url), `Unexpected network request: ${url}`);
    return {ok: true, status: 200, ...routes.get(url)};
  };
  return {definition, metadata, mesh, grid, routes, requests, fetcher};
}

test('all four layer types load with mocked requests and grids only for terrain layers', async () => {
  for (const id of ['terrain', 'city', 'buildings', 'subway']) {
    const data = fixture(id);
    const result = await readLayerData(data.definition, data.fetcher);
    assert.equal(result.metadata, data.metadata);
    assert.deepEqual(result.mesh, data.mesh);
    if (['terrain', 'city'].includes(id)) {
      assert.deepEqual(result.grid, data.grid);
      assert.equal(data.requests.length, 3);
    } else {
      assert.equal(result.grid, null);
      assert.equal(data.requests.length, 2);
    }
  }
});

test('metadata and mesh requests start independently before either response completes', async () => {
  const data = fixture('buildings');
  let finishMetadata;
  const metadataResponse = new Promise(resolve => {finishMetadata = resolve;});
  const result = readLayerData(data.definition, async url => {
    data.requests.push(url);
    if (url === data.definition.metadataUrl) return metadataResponse;
    return {ok: true, status: 200, ...data.routes.get(url)};
  });
  assert.deepEqual(data.requests, [data.definition.metadataUrl, data.definition.meshUrl]);
  finishMetadata({ok: true, status: 200, json: async () => data.metadata});
  assert.equal((await result).grid, null);
});

test('HTTP failures identify the resource and status without parsing its body', async () => {
  for (const failedUrl of ['./data/terrain.json', './data/terrain.bin', './data/terrain-grid.bin']) {
    const data = fixture('terrain');
    let bodyRead = false;
    data.routes.set(failedUrl, {
      ok: false, status: 404,
      json: async () => {bodyRead = true;},
      arrayBuffer: async () => {bodyRead = true;}
    });
    await assert.rejects(readLayerData(data.definition, data.fetcher), error =>
      error.message.includes(failedUrl) && error.message.includes('HTTP 404'));
    assert.equal(bodyRead, false);
  }
});

test('malformed JSON and network failures retain resource context', async () => {
  const data = fixture('buildings');
  data.routes.set(data.definition.metadataUrl, {json: async () => JSON.parse('{')});
  await assert.rejects(readLayerData(data.definition, data.fetcher), /Unable to read .*buildings.json/);
  await assert.rejects(readLayerData(data.definition, async () => {throw new Error('offline');}), /Unable to download .*offline/);
});

test('mesh validation rejects invalid byte lengths, vertex layouts, triangle counts, and count mismatches', () => {
  assert.throws(() => validateMesh(new ArrayBuffer(5)), /complete Float32/);
  assert.throws(() => validateMesh(new Float32Array(31).buffer), /per vertex/);
  assert.throws(() => validateMesh(new Float32Array(20).buffer), /three vertices/);
  assert.throws(() => validateMesh(new Float32Array(0).buffer), /per vertex/);
  assert.throws(() => validateMesh(new Float32Array(30).buffer, {vertex_count: 6}), /does not match/);
  assert.equal(validateMesh(new Float32Array(30).buffer).length, 30);
});

test('non-finite mesh values fail before grid download or GPU upload', async () => {
  const data = fixture('terrain');
  data.mesh[12] = NaN;
  await assert.rejects(readLayerData(data.definition, data.fetcher), /Mesh contains a non-finite value at index 12/);
  assert.deepEqual(data.requests, [data.definition.metadataUrl, data.definition.meshUrl]);
  data.mesh[12] = Infinity;
  assert.throws(() => validateMesh(data.mesh.buffer), /non-finite/);
});

test('metadata validation rejects missing buildings and invalid terrain geometry', async () => {
  const cases = [
    ['buildings', {buildings: null}],
    ['subway', {extent_m: 0}],
    ['subway', {extent_m: Infinity}],
    ['subway', {vertex_count: 3.5}],
    ['city', {origin: {lon: NaN, lat: 37.55}}],
    ['city', {origin: null}],
    ['terrain', {grid_size: 1}],
    ['terrain', {grid_size: 3.5}],
    ['terrain', {grid_step_m: -30}],
    ['terrain', {extent_m: 40}]
  ];
  for (const [id, overrides] of cases) {
    const data = fixture(id, overrides);
    await assert.rejects(readLayerData(data.definition, data.fetcher));
    assert.equal(data.requests.length, 2);
  }
});

test('terrain grid must match the declared dimensions and contain only finite heights', async () => {
  for (const bytes of [new Float32Array(8).buffer, new ArrayBuffer(7), new Float32Array([1, 2, 3, 4, NaN, 6, 7, 8, 9]).buffer]) {
    const data = fixture('city');
    data.routes.set('./data/city-grid.bin', {arrayBuffer: async () => bytes});
    await assert.rejects(readLayerData(data.definition, data.fetcher), /Terrain grid/);
  }
});

test('geographic origins outside Web Mercator fail before projection or GPU upload', async () => {
  for (const origin of [{lon:181,lat:37.55},{lon:-181,lat:37.55},{lon:126.98,lat:90},
    {lon:127.16,lat:-90},{lon:127.16,lat:85.1}]) {
    const data = fixture('terrain', {origin});
    await assert.rejects(readLayerData(data.definition, data.fetcher), /origin/);
    assert.equal(data.requests.length, 2);
  }
});

test('invalid displayed mesh step and contour cutoff are rejected before surface controls use them', async () => {
  for (const overrides of [{mesh_step_m:0},{mesh_step_m:NaN},{surface_vertex_count:-3},
    {surface_vertex_count:2},{surface_vertex_count:6},{surface_vertex_count:0}]) {
    const data = fixture('city', overrides);
    await assert.rejects(readLayerData(data.definition, data.fetcher), /mesh_step_m|surface_vertex_count/);
    assert.equal(data.requests.length, 2);
  }
});

test('city contour draw cutoff agrees with complete surface-first contour triangles', () => {
  const mesh = new Float32Array(90);
  for (let i = 69; i < mesh.length; i += 10) mesh[i] = -3;
  assert.equal(validateMesh(mesh.buffer, {vertex_count:9,surface_vertex_count:6}, 'city').length, 90);
  const reordered = new Float32Array([...mesh.slice(60), ...mesh.slice(0,60)]);
  assert.throws(() => validateMesh(reordered.buffer, {vertex_count:9,surface_vertex_count:6}, 'city'), /surface_vertex_count/);
  mesh[79] = -2;
  assert.throws(() => validateMesh(mesh.buffer, {vertex_count:9,surface_vertex_count:6}, 'city'), /surface_vertex_count/);
});

test('city ground blending requires a finite positive width within its extent', async () => {
  for (const edge_blend_m of [undefined,0,-10,Infinity,NaN,31]) {
    const data = fixture('city', {edge_blend_m});
    await assert.rejects(readLayerData(data.definition, data.fetcher), /edge_blend_m/);
    assert.equal(data.requests.length, 2);
  }
});

test('building metadata IDs must be unique integers inside the supported selection range', async () => {
  for (const id of [0, -1, 1024, 1.5, NaN, '1', undefined]) {
    const data = fixture('buildings', {buildings: [building(id)]});
    await assert.rejects(readLayerData(data.definition, data.fetcher), /Building metadata IDs/);
  }
  const duplicate = fixture('buildings', {buildings: [building(1), building(1)]});
  await assert.rejects(readLayerData(duplicate.definition, duplicate.fetcher), /duplicate ID 1/);
});

test('building mesh rejects out-of-range, fractional, and unmapped feature IDs', async () => {
  for (const id of [0, -1, 1024, 1.5]) {
    const data = fixture('buildings');
    data.mesh[19] = id;
    await assert.rejects(readLayerData(data.definition, data.fetcher), /Building mesh ID at vertex 1/);
  }
  const unmapped = fixture('buildings');
  unmapped.mesh[29] = 2;
  await assert.rejects(readLayerData(unmapped.definition, unmapped.fetcher), /Building mesh ID 2 is missing from metadata/);
});

test('building feature IDs at both supported range boundaries load successfully', async () => {
  for (const id of [1, 1023]) {
    const data = fixture('buildings', {buildings: [building(id)]});
    for (let index = 9; index < data.mesh.length; index += 10) data.mesh[index] = id;
    assert.deepEqual((await readLayerData(data.definition, data.fetcher)).mesh, data.mesh);
  }
  const terrain = fixture('terrain');
  terrain.mesh[9] = -3;
  assert.equal((await readLayerData(terrain.definition, terrain.fetcher)).mesh[9], -3);
});

test('building bounds must contain exactly four finite coordinates with positive area', async () => {
  for (const bounds of [undefined, null, [-10, -10, 10], [-10, -10, 10, 10, 20],
    [-10, NaN, 10, 10], [-10, -10, Infinity, 10], [10, -10, -10, 10],
    [-10, 10, 10, -10], [0, -10, 0, 10], [-10, 0, 10, 0]]) {
    const data = fixture('buildings', {buildings: [{id: 1, bounds}]});
    await assert.rejects(readLayerData(data.definition, data.fetcher), /Building 1 bounds/);
  }
});

test('a building triangle cannot mix different valid feature IDs', async () => {
  const data = fixture('buildings', {buildings: [building(1), building(2)]});
  data.mesh[19] = 2;
  await assert.rejects(readLayerData(data.definition, data.fetcher), /Building triangle 0 contains mixed feature IDs/);
});

test('a failed layer can be read again successfully with no retained partial state', async () => {
  const data = fixture('city');
  const initial = data.routes.get('./data/city-grid.bin');
  data.routes.set('./data/city-grid.bin', {ok: false, status: 503});
  await assert.rejects(readLayerData(data.definition, data.fetcher), /HTTP 503/);
  data.routes.set('./data/city-grid.bin', initial);
  const result = await readLayerData(data.definition, data.fetcher);
  assert.deepEqual(result.grid, data.grid);
  assert.deepEqual(result.mesh, data.mesh);
});

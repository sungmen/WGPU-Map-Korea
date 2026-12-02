import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import test from 'node:test';
import {buildMetroNetwork, createMetroNetworkLoader} from '../dist/beta_3/metro-network.js';

const networkName = '수도권 전철';
const routes = ['2', '8'].map((number, index) => ({id: `${networkName}:${number}`, name: `${number}호선`,
  color: ['#00A23F', '#D11D70'][index], network: networkName, mode: 'subway'}));
const feature = (type, coordinates, properties = {}) => ({type: 'Feature', geometry: {type, coordinates},
  properties: {routes, ...properties}});
const payload = {type: 'FeatureCollection', features: [
  feature('LineString', [[127, 37], [127.01, 37]]),
  feature('LineString', [[127.02, 37], [127.01, 37]]),
  feature('Point', [127.01, 37], {osm_type: 'node', osm_id: 51, name: '환승역', network: networkName, mode: 'subway'}),
  feature('Point', [127.01, 37], {osm_type: 'way', osm_id: 52, name: ' 3 '})
]};
const bytes = new TextEncoder().encode(JSON.stringify(payload));
const base = 'https://example.test/project/';
const path = 'data/metro/korea-261009-osm-v1/';
const descriptor = {path: `../${path}network.geojson`, byteLength: bytes.length,
  sha256: createHash('sha256').update(bytes).digest('hex'), licensePath: `../${path}DATA-LICENSE.txt`};

test('all and subset views preserve offsets, stable station IDs, and original route colors', () => {
  const network = buildMetroNetwork(payload);
  const selected = new Set(routes.map(route => route.id));
  const all = network.display(selected);
  assert.strictEqual(network.display(selected), all);
  assert.deepEqual(all.features.slice(0, 4).map(feature => feature.properties.offset), [-0.5, 0.5, 0.5, -0.5]);
  assert.equal(all.features[4].properties.color, '#344556');
  const shown = network.display(new Set([routes[1].id])).features;
  assert.deepEqual(shown.slice(0, 2).map(feature => feature.properties.offset), [0, 0]);
  assert.deepEqual(shown[2].properties, {stationId: 'node/51', name: '환승역', network: networkName,
    mode: 'subway', transfer: true, routes: [routes[1]], color: routes[1].color});
  assert.equal(shown[3].properties.name, '');
  assert.deepEqual(network.stations.map(({id, name}) => [id, name]), [['node/51', '환승역']]);
  assert.match(network.stations[0].detail, /2호선.*8호선/u);
  assert.deepEqual(network.display(new Set()).features, []);
});

test('map and search share the same verified network request under a site prefix', async t => {
  const page = new AbortController();
  const search = new AbortController();
  const requests = [];
  let respond;
  t.mock.method(globalThis, 'fetch', async (url, {signal}) => {
    requests.push(url);
    await new Promise(resolve => {respond = resolve;});
    signal.throwIfAborted();
    return new Response(bytes);
  });
  const loader = createMetroNetworkLoader(base, descriptor, page.signal);
  const loading = loader.load();
  const cancelled = loader.stationRecords(search.signal);
  search.abort();
  await assert.rejects(cancelled, {name: 'AbortError'});
  respond();
  const network = await loading;
  assert.strictEqual(await loader.stationRecords(), network.stations);
  assert.equal(loader.networkHref, base + path + 'network.geojson');
  assert.equal(loader.licenseHref, base + path + 'DATA-LICENSE.txt');
  assert.deepEqual(requests, [base + path + 'network.geojson']);
});

test('invalid paths and altered bytes are rejected, with explicit retry after failure', async t => {
  assert.throws(() => createMetroNetworkLoader(base, {...descriptor, path: '../../network.geojson'}), /배포 목록/u);
  assert.throws(() => createMetroNetworkLoader(base, {...descriptor, licensePath: '../index.html'}), /배포 목록/u);
  let requests = 0;
  t.mock.method(globalThis, 'fetch', async () => new Response(++requests === 1 ? new Uint8Array(bytes.length) : bytes));
  const loader = createMetroNetworkLoader(base, descriptor);
  await assert.rejects(loader.load(), /해시/u);
  await assert.rejects(loader.stationRecords(), /해시/u);
  assert.equal(requests, 1);
  assert.equal((await loader.retry()).routes.length, 2);
  assert.equal(requests, 2);
});

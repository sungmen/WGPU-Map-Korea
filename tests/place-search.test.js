import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {gzipSync} from 'node:zlib';
import {createPlaceSearch, rankPlaceResults, searchBucket, searchWords} from '../dist/beta_3/place-search.js';

const center = {lng: 126.978, lat: 37.566};
const signal = () => new AbortController().signal;
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

test('matches a missing 역 suffix and keeps exact labels and duplicate stations', () => {
  const records = [
    {type: 'station', id: 'node/1', name: '시청', detail: '수도권 전철', ...center},
    {type: 'station', id: 'node/2', name: '시청', detail: '부산 도시철도', lng: 129.075, lat: 35.18},
    {type: 'station', id: 'node/3', name: '시청역', detail: '대전 도시철도', lng: 127.38, lat: 36.35},
  ];
  assert.deepEqual(rankPlaceResults(records, searchWords('시청역'), center).map(row => row.id),
    ['node/3', 'node/1', 'node/2']);
  assert.deepEqual(rankPlaceResults(records, searchWords('부산 시청역'), center).map(row => row.id), ['node/2']);
});

test('fetches a verified address shard only when searched and reuses it on Pages subpaths', async t => {
  const base = 'https://example.test/project/data/korea/test/';
  const key = searchBucket('세종대로');
  const address = ['address', 'way/42', '세종대로 110', 126.978, 37.566, '서울특별시'];
  const raw = Buffer.from(JSON.stringify([address]));
  const compressed = gzipSync(raw);
  const checksum = sha256(compressed);
  const path = `search/${key}-${checksum.slice(0, 16)}.json.gz`;
  const catalog = {version: 1, shards: {[key]: {url: path, byteLength: raw.length,
    compressedByteLength: compressed.length, sha256: checksum, uncompressedSha256: sha256(raw)}}};
  const requests = [];
  t.mock.method(globalThis, 'fetch', async url => {
    requests.push(url);
    if (url === base + 'search/index.json') return Response.json(catalog);
    if (url === base + path) return new Response(compressed);
    return new Response(null, {status: 404});
  });
  const search = createPlaceSearch({base, presets: []});
  assert.deepEqual(requests, []);

  const first = await search('세종대로 １１０', center, signal());
  assert.deepEqual(first, {results: [{type: 'address', id: 'way/42', name: '세종대로 110',
    lng: 126.978, lat: 37.566, detail: '서울특별시'}], incomplete: false});
  const second = await search('서울특별시 세종대로110', center, signal());
  assert.deepEqual(second, first);
  assert.deepEqual(requests, [base + 'search/index.json', base + path]);
});

test('missing public index still returns local stations only for the local configuration', async t => {
  const base = 'http://localhost/data/korea/test/';
  t.mock.method(globalThis, 'fetch', async url => url === 'http://localhost/local-stations.json'
    ? Response.json([['station', 'node/1', '시청', center.lng, center.lat, '수도권 전철']])
    : new Response(null, {status: 404}));
  const localSearch = createPlaceSearch({base, presets: [], stationBase: 'http://localhost/', stationFile: 'local-stations.json'});
  const local = await localSearch('시청역', center, signal());
  assert.deepEqual(local.results.map(row => row.id), ['node/1']);
  assert.equal(local.incomplete, true);

  const publicSearch = createPlaceSearch({base, presets: []});
  assert.deepEqual(await publicSearch('시청역', center, signal()), {results: [], incomplete: true});
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {gzipSync} from 'node:zlib';
import {createPlaceSearch, distanceLabel, placeDisplayName, rankPlaceResults, searchBucket, searchWords} from '../dist/beta_3/place-search.js';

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

test('keeps the best search match for a shared OSM object and keeps its address', () => {
  const building = {type: 'building', id: 'way/42', name: '시청 본관', detail: '', ...center};
  const poi = {type: 'poi', id: 'way/42', name: '시청', detail: '', ...center};
  const address = {type: 'address', id: 'way/42', name: '시청로 110', detail: '', ...center};
  const other = {type: 'poi', id: 'node/42', name: '시청 별관', detail: '', ...center};
  const records = [building, poi, address, other];
  assert.deepEqual(rankPlaceResults(records, searchWords('시청'), center), [poi, other, address]);
  assert.deepEqual(rankPlaceResults(records, searchWords('시청 본관'), center), [building]);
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

test('a missing address index leaves configured metro station results available', async t => {
  const base = 'http://localhost/data/korea/test/';
  const requests = [];
  t.mock.method(globalThis, 'fetch', async url => {
    requests.push(url);
    return new Response(null, {status: 404});
  });
  const withMetro = createPlaceSearch({base, presets: [], stationRecords: () => [
    {type: 'station', id: 'node/1', name: '시청', ...center, detail: '수도권 전철'},
  ]});
  const results = await withMetro('시청역', center, signal());
  assert.deepEqual(results.results.map(row => row.id), ['node/1']);
  assert.equal(results.incomplete, true);
  assert.deepEqual(requests, [base + 'search/index.json']);

  const publicSearch = createPlaceSearch({base, presets: []});
  assert.deepEqual(await publicSearch('시청역', center, signal()), {results: [], incomplete: true});
});

test('keeps matches from an available shard when the other shard fails and retries only the failure', async t => {
  const base = 'https://example.test/project/data/korea/test/';
  const records = [
    ['building', 'way/42', '서울 중앙 도서관', center.lng, center.lat, '서울'],
    ['building', 'way/43', '서울 어린이 도서관', center.lng, center.lat, '서울'],
  ];
  const files = new Map();
  const catalog = {version: 1, shards: {}};
  for (const [word, record] of [['서울', records[0]], ['도서관', records[1]]]) {
    const key = searchBucket(word);
    const raw = Buffer.from(JSON.stringify([record]));
    const compressed = gzipSync(raw);
    const digest = sha256(compressed);
    const url = `search/${key}-${digest.slice(0, 16)}.json.gz`;
    catalog.shards[key] = {url, byteLength: raw.length, compressedByteLength: compressed.length,
      sha256: digest, uncompressedSha256: sha256(raw)};
    files.set(base + url, compressed);
  }
  const failedUrl = base + catalog.shards[searchBucket('도서관')].url;
  let fail = true;
  const requests = [];
  t.mock.method(globalThis, 'fetch', async url => {
    requests.push(url);
    if (url === base + 'search/index.json') return Response.json(catalog);
    if (fail && url === failedUrl) return new Response(null, {status: 503});
    return new Response(files.get(url));
  });
  const search = createPlaceSearch({base, presets: []});
  const partial = await search('서울 도서관', center, signal());
  assert.deepEqual(partial.results.map(row => row.id), ['way/42']);
  assert.equal(partial.incomplete, true);

  fail = false;
  const full = await search('서울 도서관', center, signal());
  assert.deepEqual(new Set(full.results.map(row => row.id)), new Set(['way/42', 'way/43']));
  assert.equal(full.incomplete, false);
  assert.deepEqual(requests.slice(3), [failedUrl]);
});

test('station results read with the 역 suffix, before any parenthesized name', () => {
  assert.equal(placeDisplayName({type: 'station', name: '강남'}), '강남역');
  assert.equal(placeDisplayName({type: 'station', name: '회현(남대문시장)'}), '회현역(남대문시장)');
  assert.equal(placeDisplayName({type: 'station', name: '서울역'}), '서울역');
  assert.equal(placeDisplayName({type: 'building', name: '강남'}), '강남');
});

test('results without an address show their distance from the map center', () => {
  const center = {lng: 127.0276, lat: 37.4979};
  assert.equal(distanceLabel(center, {lng: 127.0276, lat: 37.4979}), '화면 중심에서 10m');
  assert.equal(distanceLabel(center, {lng: 127.0276, lat: 37.5024}), '화면 중심에서 500m');
  assert.equal(distanceLabel(center, {lng: 127.0276, lat: 37.5429}), '화면 중심에서 5.0km');
  assert.equal(distanceLabel(center, {lng: 129.0756, lat: 35.1796}), '화면 중심에서 316km');
  assert.equal(distanceLabel(null, {lng: 0, lat: 0}), '');
});

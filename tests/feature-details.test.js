import test from 'node:test';
import assert from 'node:assert/strict';
import {buildingDetails, osmElementHref} from '../dist/beta_3/feature-details.js';

function values({fields}) {
  return Object.fromEntries(fields.map(({key, value}) => [key, value]));
}

test('building details show recorded height, actual floors and footprint area', () => {
  const model = buildingDetails({name: ' 센터 ', globalId: 'way/12822', source: 'OSM height',
    height: 43.25, renderHeight: 50, levels: 10, areaMeters2: 1275.2});
  assert.equal(model.name, '센터');
  assert.deepEqual(values(model), {id: 'way/12822', height: '43.25 m', 'height-source': 'OSM 높이 태그',
    levels: '10층', area: '1,275.2 m²'});
  assert.equal(model.fields[0].href, 'https://www.openstreetmap.org/way/12822');
});

test('floor-derived height is distinguished and display-only mesh heights stay unknown', () => {
  assert.deepEqual(values(buildingDetails({source: 'building:levels', levels: 13, height: 39})),
    {id: '데이터 없음', height: '39 m', 'height-source': '층수 × 3m 추정', levels: '13층', area: '데이터 없음'});
  const unknown = buildingDetails({name: ' ', globalId: 'relation/51', source: 'unknown',
    height: 50, renderHeight: 50, heightMeters: 50, areaMeters2: 204.7});
  assert.equal(unknown.name, '이름 없는 건물');
  assert.deepEqual(values(unknown), {id: 'relation/51', height: '데이터 없음', 'height-source': '데이터 없음',
    levels: '데이터 없음', 'actual-size': '데이터 없음', area: '204.7 m²'});
  assert.equal(unknown.fields.find(({key}) => key === 'area').label, '지도 외곽선 면적');
});

test('GIS building register details use the recorded height without estimating floors', () => {
  const model = buildingDetails({globalId: 'way/862420981', source: 'vworld-building-register',
    height: 21.1, renderHeight: 21.1, levels: null});
  assert.equal(values(model).height, '21.1 m');
  assert.equal(values(model)['height-source'], '국토교통부 GIS건물통합정보 등록 높이');
  assert.equal(values(model).levels, '데이터 없음');
});

test('invalid numbers and malformed OSM identifiers cannot become details links', () => {
  assert.equal(osmElementHref('node/5863378574'), 'https://www.openstreetmap.org/node/5863378574');
  for (const id of ['https://example.test/way/7', 'way/7?x=1', 'node/7/other', 'way/0', 'way/-1',
    'node/7\n', 'user/2', 'relation/12000000000000000000']) assert.equal(osmElementHref(id), null, id);
  const invalid = buildingDetails({source: 'OSM height', height: NaN, renderHeight: 12, levels: '3', areaMeters2: -10});
  assert.ok(Object.values(values(invalid)).every(value => value === '데이터 없음'));
});

test('GIS footprints are labelled as GIS shapes and have no OSM link', () => {
  const model = buildingDetails({globalId: 'gis/1204', source: 'unknown', height: null, renderHeight: 1.5,
    areaMeters2: 88});
  assert.equal(model.fields[0].label, 'GIS 도형 ID');
  assert.equal(model.fields[0].href, null);
  assert.equal(values(model)['actual-size'], '데이터 없음');
  const floors = buildingDetails({globalId: 'gis/7', source: 'building:levels', levels: 5, height: 15});
  assert.equal(values(floors)['height-source'], '층수 × 3m 추정');
  assert.equal(buildingDetails({globalId: 'way/7', source: 'unknown'}).fields[0].label, 'OSM ID');
});

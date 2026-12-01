import test from 'node:test';
import assert from 'node:assert/strict';
import {createMapClickMode, makeViewLink, readViewLink} from '../dist/beta_3/map-view-link.js';

const view = {center: {lng: 127.1012344, lat: 37.5145678}, zoom: 15.125, bearing: 329.5, pitch: 42.25};
const pin = {type: 'station', id: 'node/4', name: '잠실역', lng: 127.1001, lat: 37.516};
const layers = {ground: true, buildings: false, slope: true};

test('round-trips a current view and search pin, keeping only supported Pages query state', () => {
  const shared = new URL(makeViewLink('https://example.test/map/beta_3/?dataset=test&place=jamsil&line=2&route=A&route=B&token=private#fragment',
    view, pin, {...layers, subway: true}));
  assert.equal(shared.pathname, '/map/beta_3/');
  assert.equal(shared.searchParams.get('dataset'), 'test');
  assert.equal(shared.searchParams.get('place'), 'jamsil');
  assert.equal(shared.searchParams.get('line'), '2');
  assert.deepEqual(shared.searchParams.getAll('route'), ['A', 'B']);
  assert.equal(shared.searchParams.has('token'), false);
  assert.equal(shared.hash, '');
  assert.deepEqual(readViewLink(shared.searchParams), {
    camera: {center: [127.101234, 37.514568], zoom: 15.125, bearing: -30.5, pitch: 42.25},
    pin: {lng: 127.1001, lat: 37.516},
    layers,
  });
});

test('omits a removed pin and stale flags while preserving explicitly hidden metro routes', () => {
  const link = new URL(makeViewLink('http://127.0.0.1:8099/beta_3/?route=&pin=127,37&layers=101', view));
  assert.deepEqual(link.searchParams.getAll('route'), ['']);
  assert.equal(link.searchParams.has('pin'), false);
  assert.equal(link.searchParams.has('layers'), false);
  assert.equal(readViewLink(link.searchParams).pin, null);
});

test('rejects malformed or out-of-range shared camera without adopting partial state', () => {
  const invalid = ['0,37,13,0,30', '127,90,13,0,30', '127,37,999,0,30', '127,37,13,181,30',
    '127,37,13,0,81', '127,37,13,0,', '127,37,1e999,0,30', '127,37,0x10,0,30'];
  for (const raw of invalid) {
    assert.deepEqual(readViewLink(new URLSearchParams({view: raw, pin: '127,37', layers: '110'})),
      {camera: null, pin: null, layers: null}, raw);
  }
  const duplicate = new URLSearchParams('view=127,37,13,0,30&view=128,37,15,0,40');
  assert.equal(readViewLink(duplicate).camera, null);
  const partial = readViewLink(new URLSearchParams('view=127,37,13,0,30&pin=180,80&layers=01a'));
  assert.deepEqual(partial, {camera: {center: [127, 37], zoom: 13, bearing: 0, pitch: 30}, pin: null, layers: null});
});

test('one-shot map tool blocks feature lookup before and after it finishes consuming a click', () => {
  const mode = createMapClickMode();
  const event = () => ({defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }});
  let hits = 0;
  mode.set(() => { hits++; mode.set(null); });
  const placement = event();
  assert.equal(mode.canInspect(placement), false);
  assert.equal(mode.handle(placement), true);
  assert.equal(mode.active, false);
  assert.equal(mode.canInspect(placement), false);
  assert.equal(mode.handle(placement), false);
  assert.equal(mode.canInspect(event()), true);
  assert.equal(hits, 1);
});

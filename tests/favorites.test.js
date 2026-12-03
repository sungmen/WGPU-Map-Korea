import assert from 'node:assert/strict';
import test from 'node:test';
import {createFavoritesStore} from '../dist/beta_3/favorites.js';

const seoul = {name: '서울시청', lng: 126.978, lat: 37.5665};
const busan = {lng: 129.0756, lat: 35.1796};

function browserStorage() {
  const values = new Map();
  return {
    get length() {return values.size;},
    key(index) {return [...values.keys()][index] ?? null;},
    getItem(key) {return values.get(key) ?? null;},
    setItem(key, value) {values.set(key, value);},
    removeItem(key) {values.delete(key);}
  };
}

test('center and pin coordinates persist and are not duplicated at share precision', () => {
  const storage = browserStorage();
  let time = 100;
  const open = () => createFavoritesStore(() => storage, () => ++time);
  const store = open();
  assert.equal(store.add(seoul), 'added');
  assert.equal(store.add({...seoul, lng: 126.9780001, name: '다른 이름'}), 'duplicate');
  assert.equal(store.add(busan), 'added');
  const reloaded = open();
  assert.deepEqual(reloaded.records.map(({name, id}) => [name, id]), [
    ['지도 중심', '129.075600,35.179600'], ['서울시청', '126.978000,37.566500'],
  ]);
  assert.equal(reloaded.remove('126.978000,37.566500'), true);
  assert.equal(open().records.length, 1);
  store.refresh();
  assert.deepEqual(store.records, reloaded.records);
});

test('independent changes from two pages do not overwrite another saved coordinate', () => {
  const storage = browserStorage();
  const a = createFavoritesStore(() => storage), b = createFavoritesStore(() => storage);
  assert.equal(a.add(seoul), 'added');
  assert.equal(b.add(busan), 'added');
  assert.equal(a.remove('126.978000,37.566500'), true);
  b.refresh();
  assert.deepEqual(b.records.map(({id}) => id), ['129.075600,35.179600']);
});

test('invalid records are ignored and blocked storage still permits session favorites', () => {
  const storage = browserStorage();
  storage.setItem('unrelated', '{"name":"다른 사이트 설정"}');
  storage.setItem('wgpumap:favorites:v1:126.978000,37.566500', '{');
  assert.equal(createFavoritesStore(() => storage).records.length, 0);
  storage.setItem = () => {throw new Error('quota exceeded');};
  const unwritable = createFavoritesStore(() => storage);
  assert.equal(unwritable.add({lng: 10, lat: 50}), 'invalid');
  assert.equal(unwritable.add(seoul), 'added');
  assert.equal(unwritable.persistent, false);
  assert.equal(unwritable.add(seoul), 'duplicate');
  assert.equal(unwritable.remove('126.978000,37.566500'), true);
  const disabled = createFavoritesStore(() => {throw new Error('disabled');});
  assert.equal(disabled.add(busan), 'added');
  assert.equal(disabled.records.length, 1);
  assert.equal(disabled.persistent, false);
});

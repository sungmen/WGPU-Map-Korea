import test from 'node:test';
import assert from 'node:assert/strict';
import {createCoverageIndex} from '../dist/beta_3/coverage.js';

const descriptor = tiles => ({version: 1, datasetId: 'fixture', rootZoom: 7, leafZoom: 13, tiles});
const world = {west: -180, south: -85, east: 180, north: 85};
const jamsil = [127.1034964, 37.5143195];
const daejeon = [127.3845, 36.3504];
const dokdo = [131.867, 37.242];
const offshore = [130.7, 34.7];

test('each layer resolves its finest descriptor independently of the other layer', () => {
  const shared = [[13, 6988, 3173, 3], [7, 110, 50, 1], [8, 220, 101, 2]];
  const lite = createCoverageIndex(descriptor([...shared, [11, 1748, 801, 3], [11, 1774, 795, 3]]), 'fixture');
  const full = createCoverageIndex(descriptor([...shared, [13, 6994, 3207, 3], [13, 7096, 3181, 3]]), 'fixture');
  assert.deepEqual(lite.at(...jamsil), {buildings: 13, terrain: 13});
  for (const place of [daejeon, dokdo]) {
    assert.deepEqual(lite.at(...place), {buildings: 11, terrain: 11});
    assert.deepEqual(full.at(...place), {buildings: 13, terrain: 13});
  }
  assert.deepEqual(lite.at(...offshore), {buildings: 7, terrain: 8});
  assert.deepEqual(lite.at(126, 0), {buildings: 0, terrain: 0});
});

test('coverage footprints are limited by viewport and aggregate actual basic and detailed tiles', () => {
  const index = createCoverageIndex(descriptor([[7, 109, 49, 1], [13, 6988, 3173, 1]]), 'fixture');
  const nationwide = index.features('buildings', world, 14);
  assert.ok(nationwide.features.length > 0 && nationwide.features.length <= 900);
  assert.ok(nationwide.features.some(feature => feature.properties.grade === 3));
  assert.deepEqual(index.features('terrain', world, 14).features, []);
  const jamsilOnly = index.features('buildings', {west: 127.10, south: 37.51, east: 127.11, north: 37.52}, 15);
  assert.ok(jamsilOnly.features.some(feature => feature.properties.grade === 2));
  assert.ok(jamsilOnly.features.every(feature => feature.properties.grade !== 3));
});

test('coverage rejects dataset mismatches, duplicate keys and invalid coordinates', () => {
  assert.throws(() => createCoverageIndex(descriptor([]), 'other'), /형식/);
  const row = [7, 109, 49, 3];
  assert.throws(() => createCoverageIndex(descriptor([row, row]), 'fixture'), /중복/);
  assert.throws(() => createCoverageIndex(descriptor([[13, 8192, 3173, 3]]), 'fixture'), /좌표/);
});

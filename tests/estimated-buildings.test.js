import test from 'node:test';
import assert from 'node:assert/strict';
import {applyEstimatedBuildingHeights} from '../dist/beta_3/estimated-buildings.js';

const origin = [0.85, 0, 0.387];
const corners = [[0.001, 0.001], [0.001, 0.002], [0.002, 0.001], [0.002, 0.002]];
const vertexBytes = 28;
const instanceBytes = 56;

function localHeight(meters, z) {
  const latitude = Math.atan(Math.sinh(Math.PI * (1 - 2 * (origin[2] + z))));
  return meters / (2 * Math.PI * 6371008.8 * Math.cos(latitude));
}

function pack(buildings) {
  const vertices = new Uint8Array(8 + buildings.length * 4 * vertexBytes).subarray(8);
  const instances = new Uint8Array(12 + buildings.length * instanceBytes).subarray(12);
  const mesh = new DataView(vertices.buffer, vertices.byteOffset, vertices.byteLength);
  const bounds = new DataView(instances.buffer, instances.byteOffset, instances.byteLength);
  for (const [index, building] of buildings.entries()) {
    building.vertexRange = [index * 4, 4];
    building.indexRange = [index * 6, 6];
    for (const [corner, [x, z]] of corners.entries()) {
      const height = corner < 2 ? building.minHeight : building.renderHeight;
      const offset = (index * 4 + corner) * vertexBytes;
      mesh.setFloat32(offset, x, true);
      mesh.setFloat32(offset + 4, localHeight(height, Math.fround(z)), true);
      mesh.setFloat32(offset + 8, z, true);
      mesh.setFloat32(offset + 12, 0.25, true);
      mesh.setFloat32(offset + 16, 0.5, true);
      mesh.setFloat32(offset + 20, 0.75, true);
      mesh.setUint32(offset + 24, building.id, true);

      const instance = index * instanceBytes;
      bounds.setFloat32(instance + corner * 4, [0.001, 0.001, 0.002, 0.002][corner], true);
      bounds.setFloat32(instance + 16 + corner * 4, localHeight(building.minHeight, z), true);
      bounds.setFloat32(instance + 32 + corner * 4, localHeight(building.renderHeight, z), true);
      instances.set([184, 196, 201, 255], instance + 48);
      bounds.setUint32(instance + 52, building.id, true);
    }
  }
  return {metadata: {origin, buildings}, vertices, instances, mesh, bounds};
}

function building(id, properties = {}) {
  return {
    id, globalId: 'way/' + id, sourceKey: 'way/' + id, sourceSlot: id,
    name: 'OSM footprint ' + id, source: 'unknown', height: null, minHeight: 0,
    renderHeight: 1.5, heightMeters: 1.5, geometricErrorMeters: 1.5,
    areaMeters2: 92, roofIndexCount: 3, fullWork: 6, roofWork: 3,
    ...properties
  };
}

test('raises existing footprints and candidate roofs without changing their identities or bases', () => {
  const fixture = pack([
    building(1, {minHeight: 4, renderHeight: 5.5}),
    building(2),
    building(3, {building: 'apartments'}),
    building(4, {source: 'OSM height', height: 32, minHeight: 3, renderHeight: 32,
      heightMeters: 32, geometricErrorMeters: 29})
  ]);
  const {metadata, vertices, instances, mesh, bounds} = fixture;
  const originalMetadata = structuredClone(metadata);
  const originalVertices = vertices.slice();
  const originalInstances = instances.slice();
  const lookups = [];
  assert.equal(applyEstimatedBuildingHeights(metadata, vertices, instances, id => {
    lookups.push(id);
    return id === 'way/2';
  }), true);
  assert.deepEqual(lookups, ['way/1', 'way/2']);

  const heights = [12, 50, 50];
  for (const [index, estimate] of heights.entries()) {
    const original = originalMetadata.buildings[index];
    const roof = original.minHeight + estimate;
    assert.deepEqual(metadata.buildings[index], {...original, renderHeight: roof,
      heightMeters: roof, geometricErrorMeters: estimate});
    for (const [corner, [, z]] of corners.entries()) {
      const vertex = (index * 4 + corner) * vertexBytes;
      assert.deepEqual(vertices.slice(vertex, vertex + 4), originalVertices.slice(vertex, vertex + 4));
      assert.deepEqual(vertices.slice(vertex + 8, vertex + 28), originalVertices.slice(vertex + 8, vertex + 28));
      const expected = localHeight(corner < 2 ? original.minHeight : roof, Math.fround(z));
      assert.ok(Math.abs(mesh.getFloat32(vertex + 4, true) - expected) < 3e-13);
      const instanceRoof = bounds.getFloat32(index * instanceBytes + 32 + corner * 4, true);
      assert.ok(Math.abs(instanceRoof - localHeight(roof, z)) < 3e-13);
    }
    const candidate = index * instanceBytes;
    assert.deepEqual(instances.slice(candidate, candidate + 32),
      originalInstances.slice(candidate, candidate + 32));
    assert.deepEqual(instances.slice(candidate + 48, candidate + 56),
      originalInstances.slice(candidate + 48, candidate + 56));
  }
  assert.deepEqual(metadata.buildings[3], originalMetadata.buildings[3]);
  assert.deepEqual(vertices.slice(3 * 4 * vertexBytes), originalVertices.slice(3 * 4 * vertexBytes));
  assert.deepEqual(instances.slice(3 * instanceBytes), originalInstances.slice(3 * instanceBytes));
});

test('leaves known-only chunks unchanged', () => {
  const {metadata, vertices, instances} = pack([
    building(1, {source: 'building:levels', height: 9, renderHeight: 9, building: 'apartments'})
  ]);
  const original = structuredClone({metadata, vertices, instances});
  assert.equal(applyEstimatedBuildingHeights(metadata, vertices, instances, () => {
    assert.fail('known heights require no apartment lookup');
  }), false);
  assert.deepEqual({metadata, vertices, instances}, original);
});

test('uses a low-rise model for a named villa even when the apartment tag is broad', () => {
  const {metadata, vertices, instances} = pack([
    building(1, {name: '한울빌라 A동', building: 'apartments'}),
    building(2, {name: '행복연립주택'}),
    building(3, {name: '화남아파트'}),
    building(4, {name: '아파트형 공장'}),
  ]);
  assert.equal(applyEstimatedBuildingHeights(metadata, vertices, instances), true);
  assert.deepEqual(metadata.buildings.map(({renderHeight}) => renderHeight), [12, 12, 50, 12]);
  assert.ok(metadata.buildings.every(({height, source}) => height === null && source === 'unknown'));
});

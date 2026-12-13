// Verify the published grid through the same WASM mesh constructor as the app.
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {gunzipSync} from 'node:zlib';

const [dataset, wasmPackage] = process.argv.slice(2);
const {default: init, CpuMesh} = await import(new URL('korea_map.js', wasmPackage));
const wasmBytes = readFileSync(new URL('korea_map_bg.wasm', wasmPackage));
await init({module_or_path: wasmBytes});

const samples = 129 ** 2;
const stride = 28;
const nodes = JSON.parse(readFileSync(0, 'utf8'));
for (const [key, origin, bounds, terrain] of nodes) {
  try {
    const [zoom, x, y] = key.split('/').map(Number);
    const side = 2 ** -zoom;
    const expected = [x * side, y * side, (x + 1) * side, (y + 1) * side];
    const same = (values, target) => values?.length === target.length && target.every((value, i) => values[i] === value);
    const {ground, validity, vertexCount, indexCount, work, gpuBytes, transientBytes} = terrain;
    const peak = (gpuBytes + samples * 5) * 4 + 2 * (ground.compressedByteLength + validity.compressedByteLength);
    if (zoom < 7 || zoom > 13 || x >= 2 ** zoom || y >= 2 ** zoom ||
        terrain.key !== 'terrain:' + key || terrain.gridSize !== 129 ||
        !same(bounds, expected) || !same(terrain.bounds, expected) ||
        !same(origin, [expected[0], 0, expected[1]]) || !same(terrain.origin, origin) ||
        terrain.vertexStride !== stride || !Number.isSafeInteger(vertexCount) ||
        !Number.isSafeInteger(indexCount) || indexCount !== work ||
        !Number.isSafeInteger(gpuBytes) || gpuBytes !== stride * vertexCount + 4 * work ||
        !Number.isSafeInteger(transientBytes) || transientBytes < peak ||
        ground.byteLength !== samples * 4 || validity.byteLength !== samples) {
      throw new Error('Grid descriptors do not match the terrain mesh contract');
    }
    // The packager already verified the compressed and uncompressed sizes and hashes.
    const load = entry => gunzipSync(readFileSync(join(dataset, entry.url)), {maxOutputLength: entry.byteLength});
    const groundBytes = load(ground);
    const heights = new Float32Array(groundBytes.buffer, groundBytes.byteOffset, samples);
    const mesh = CpuMesh.from_terrain_grid(heights, load(validity), origin[2], side, work, gpuBytes);
    mesh.free();
  } catch (error) {
    console.error(`${key}: ${error?.message ?? error}`);
    process.exitCode = 1;
    break;
  }
}

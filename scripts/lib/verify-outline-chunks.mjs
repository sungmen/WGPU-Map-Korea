// Rebuild every published outline chunk with the release WASM, exactly as the
// browser does, and check the result against its chunk descriptor.
// stdin: [[key, origin, descriptor, collectIds], ...]; stdout: building IDs of
// the chunks marked collectIds, as one JSON array.
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {gunzipSync} from 'node:zlib';

const [dataset, wasmPackage] = process.argv.slice(2);
const {default: init, OutlineChunk} = await import(new URL('korea_map.js', wasmPackage));
await init({module_or_path: readFileSync(new URL('korea_map_bg.wasm', wasmPackage))});

const chunks = JSON.parse(readFileSync(0, 'utf8'));
const ids = [];
for (const [key, origin, chunk, collectIds] of chunks) {
  try {
    const {outlines} = chunk;
    // The packager already verified the compressed and uncompressed sizes and hashes.
    const bytes = gunzipSync(readFileSync(join(dataset, outlines.url)), {maxOutputLength: outlines.byteLength});
    const rebuilt = new OutlineChunk(key, Float64Array.from(origin), bytes);
    let vertices, indices, instances, metadata;
    try {
      vertices = rebuilt.take_vertices();
      indices = rebuilt.take_indices();
      instances = rebuilt.take_instances();
      metadata = JSON.parse(rebuilt.take_metadata());
    } finally {
      rebuilt.free();
    }
    const buildings = metadata.buildings;
    if (chunk.key !== key || metadata.key !== key ||
        vertices.byteLength !== chunk.vertexCount * chunk.vertexStride ||
        indices.length !== chunk.indexCount || indices.length !== chunk.work ||
        vertices.byteLength + indices.byteLength !== chunk.gpuBytes ||
        instances.byteLength !== chunk.instanceCount * chunk.instanceStride ||
        !Array.isArray(buildings) || buildings.length !== chunk.instanceCount) {
      throw new Error('Rebuilt outline chunk does not match its descriptor');
    }
    if (collectIds) for (const building of buildings) ids.push(building.globalId);
  } catch (error) {
    console.error(`${key}: ${error?.message ?? error}`);
    process.exitCode = 1;
    break;
  }
}
if (!process.exitCode) process.stdout.write(JSON.stringify(ids));

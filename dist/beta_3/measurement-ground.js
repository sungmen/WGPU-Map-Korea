import {decodePayload,fetchCompressed,fetchPage} from './resources.js?v=stream-validation';
import {readGround,readNode,tileCoordinates} from './terrain-data.js?v=urban-terrain';

const MAX_PAGE_CACHE = 128;
const MAX_GRID_CACHE = 24;
const MAX_PAGE_REQUESTS = 256;
const MAX_GRID_REQUESTS = 96;
const WORKERS = 3;

export const MAX_PROFILE_SAMPLES = 96;

class ProfileLimitError extends Error {}

function memoize(cache, key, load, limit, signal) {
  const cached = cache.get(key);
  if (cached) {
    cache.delete(key);
    cache.set(key, cached);
    return Promise.resolve(cached);
  }
  return load().then(value => {
    signal.throwIfAborted();
    cache.set(key, value);
    if (cache.size > limit) cache.delete(cache.keys().next().value);
    return value;
  });
}

function once(work, key, load) {
  if (!work.has(key)) work.set(key, load());
  return work.get(key);
}

function keyAt(x, y, level) {
  const scale = 2 ** level;
  return `${level}/${Math.floor(x * scale)}/${Math.floor(y * scale)}`;
}

export function createTerrainProfileSampler({base, dataset, getManifest, getModule}) {
  const pages = new Map();
  const grids = new Map();

  return async function sampleTerrain(points, signal) {
    if (points.length > MAX_PROFILE_SAMPLES) throw new RangeError('측정 표본 제한을 초과했습니다.');
    const requestSignal = AbortSignal.any([signal, AbortSignal.timeout(18_000)]);
    const [module, manifest] = await Promise.all([getModule(),
      getManifest() ?? fetchPage(base, 'manifest.json', requestSignal, 256 * 1024).then(result => result.value)]);
    requestSignal.throwIfAborted();

    const {rootZoom, leafZoom, roots} = manifest ?? {};
    if (manifest?.datasetId !== dataset || !Number.isInteger(rootZoom) || rootZoom < 7 ||
        !Number.isInteger(leafZoom) || leafZoom > 13 || leafZoom < rootZoom ||
        !Array.isArray(roots) || roots.length > 64 || roots.some(stub => typeof stub?.key !== 'string')) {
      throw new Error('전국 지형 목록을 확인하지 못했습니다.');
    }
    const rootsByKey = new Map(roots.map(stub => [stub.key, stub]));
    if (rootsByKey.size !== roots.length) throw new Error('전국 지형 목록에 중복 타일이 있습니다.');

    const pageWork = new Map();
    const gridWork = new Map();
    const payloadWork = new Map();
    const pathWork = new Map();
    const activeGrids = new Set();
    const results = new Array(points.length);
    let pageRequests = 0;
    let gridRequests = 0;
    let next = 0;

    function getNode(stub) {
      const signature = `${stub.key}/${stub.pageSha256}`;
      return once(pageWork, signature, () => memoize(pages, signature, () => {
        if (++pageRequests > MAX_PAGE_REQUESTS) throw new ProfileLimitError();
        return readNode(base, dataset, stub, requestSignal);
      }, MAX_PAGE_CACHE, requestSignal));
    }

    function getGround(terrain) {
      const signature = `${terrain.key}/${terrain.ground.sha256}/${terrain.validity.sha256}`;
      return once(gridWork, signature, () => memoize(grids, signature, () => {
        if (++gridRequests > MAX_GRID_REQUESTS) throw new ProfileLimitError();
        return readGround(terrain, descriptor => once(payloadWork,
          JSON.stringify([descriptor.url, descriptor.compressedByteLength, descriptor.byteLength,
            descriptor.sha256, descriptor.uncompressedSha256]),
          async () => decodePayload(await fetchCompressed(base, descriptor, requestSignal), descriptor, requestSignal)));
      }, MAX_GRID_CACHE, requestSignal));
    }

    function findTerrain(x, y) {
      const leafKey = keyAt(x, y, leafZoom);
      return once(pathWork, leafKey, async () => {
        let stub = rootsByKey.get(keyAt(x, y, rootZoom));
        let best = null;
        for (let level = rootZoom; stub && level <= leafZoom; level++) {
          requestSignal.throwIfAborted();
          const node = await getNode(stub);
          if (node.terrain) best = node.terrain;
          const childKey = keyAt(x, y, level + 1);
          stub = node.children.find(child => child.key === childKey);
        }
        return best;
      });
    }

    async function worker() {
      while (next < points.length) {
        requestSignal.throwIfAborted();
        const i = next++;
        const {lng, lat} = points[i];
        try {
          const [x, y] = module.mercator_from_lng_lat(lng, lat);
          const terrain = await findTerrain(x, y);
          requestSignal.throwIfAborted();
          if (!terrain) {
            results[i] = {height: null, level: null, state: 'missing'};
            continue;
          }
          const {heights, validity} = await getGround(terrain);
          requestSignal.throwIfAborted();
          const {level, side, origin} = tileCoordinates(terrain.key.slice('terrain:'.length));
          if (!activeGrids.has(terrain.key)) {
            atlas.insert(terrain.key, heights, validity, origin[0], origin[2], side);
            activeGrids.add(terrain.key);
          }
          // Only this descriptor is active, so a nodata triangle never falls back to a parent.
          atlas.set_active([terrain.key]);
          const height = atlas.sample_ground(lng, lat);
          results[i] = Number.isFinite(height) ? {height, level, state: 'ready'} : {height: null, level, state: 'missing'};
        } catch (error) {
          requestSignal.throwIfAborted();
          results[i] = {height: null, level: null, state: error instanceof ProfileLimitError ? 'limited' : 'error'};
        }
      }
    }

    const atlas = new module.GroundAtlas();
    try {
      const workers = await Promise.allSettled(Array.from({length: Math.min(WORKERS, points.length)}, worker));
      requestSignal.throwIfAborted();
      const failure = workers.find(worker => worker.status === 'rejected');
      if (failure) throw failure.reason;
      return results;
    } finally {
      atlas.free();
    }
  };
}

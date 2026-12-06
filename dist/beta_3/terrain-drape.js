import {decodePayload,fetchCompressed} from './resources.js?v=stream-validation';
import {readGround,readNode,tileCoordinates} from './terrain-data.js?v=urban-terrain';
import {DEM_SIZE,terrainRgb,terrainSources} from './terrain-raster.js?v=incremental-dem';

export {DEM_SIZE,terrainRgb};

const NO_TERRAIN = Object.freeze([]);
const SOURCE = 'national-dem';
const PROTOCOL = 'wgpu-dem';

function cached(cache, key, limit, load) {
  if (cache.has(key)) {
    const entry = cache.get(key);
    cache.delete(key);
    cache.set(key, entry);
    return entry;
  }
  const entry = load().catch(error => {
    if (cache.get(key) === entry) cache.delete(key);
    throw error;
  });
  cache.set(key, entry);
  if (cache.size > limit) cache.delete(cache.keys().next().value);
  return entry;
}

// Keep at most one clone of source grids in the worker queue. Moving out of
// view can cancel the remaining requests before their pixels are generated.
function createRasterizer() {
  const waiting = [];
  let worker, current, sequence = 0, unavailable = false;

  function stop(reason = new DOMException('지형 요청이 취소되었습니다.', 'AbortError')) {
    worker?.terminate();
    worker = null;
    if (current) current.finish(null, reason);
    current = null;
    for (const job of waiting.splice(0)) job.finish(null, reason);
  }

  function fail() {
    unavailable = true;
    stop(new Error('지형 타일 워커를 사용할 수 없습니다.'));
  }

  function next() {
    if (current || !worker || !waiting.length) return;
    current = waiting.shift();
    const {id, key, tiles, coords} = current;
    try {worker.postMessage({id, key, tiles, coords});}
    catch {fail();}
  }

  function start() {
    if (worker || unavailable || typeof Worker !== 'function') return;
    try {
      worker = new Worker(new URL('./terrain-raster-worker.js?v=incremental-dem', import.meta.url), {type:'module'});
      worker.onmessage = ({data:{id, image, error}}) => {
        if (id !== current?.id) {image?.close(); return;}
        if (error) {fail(); return;}
        const job = current;
        current = null;
        job.finish(image);
        next();
      };
      worker.onerror = fail;
      worker.onmessageerror = fail;
    } catch {fail();}
  }

  return {
    stop,
    async draw(tiles, coords, key, signal) {
      signal.throwIfAborted();
      start();
      if (worker) {
        try {
          return await new Promise((resolve, reject) => {
            const job = {id:++sequence, key, tiles, coords, finish(image, error) {
              signal.removeEventListener('abort', abort);
              if (signal.aborted) {image?.close(); reject(signal.reason);}
              else if (error) reject(error);
              else resolve(image);
            }};
            const abort = () => {
              const index = waiting.indexOf(job);
              if (index >= 0) waiting.splice(index, 1);
              job.finish(null, signal.reason);
            };
            waiting.push(job);
            signal.addEventListener('abort', abort, {once:true});
            next();
          });
        } catch (error) {
          signal.throwIfAborted();
          if (!unavailable) throw error;
        }
      }
      return createImageBitmap(new ImageData(terrainRgb(tiles, coords), DEM_SIZE, DEM_SIZE), {colorSpaceConversion:'none'});
    },
  };
}

const TILE_PATH = /^wgpu-dem:\/\/tiles\/(7|8|9|10|11|12|13)\/(\d{1,4})\/(\d{1,4})$/;
const TILE_URL = `${PROTOCOL}://tiles/{z}/{x}/{y}`;
const TRACKED_TILES_LIMIT = 2048;
const REFRESH_INTERVAL = 100;

export function createTerrainDrape({map, maplibre, base, dataset, getManifest, signal}) {
  const pages = new Map(), grids = new Map(), records = new Map(), dirty = new Set(), gridIds = new WeakMap();
  const rasterizer = createRasterizer();
  const empty = {data:null};
  let wanted = false, active = null, coverage = NO_TERRAIN, publishedCoverage = NO_TERRAIN;
  let gridSequence = 0, revision = 0, refresh = 0, finalRefresh = 0;

  function gridId(grid) {
    if (typeof grid.key === 'string' && typeof grid.signature === 'string' && grid.signature) {
      return `${grid.key}/${grid.signature}`;
    }
    if (!gridIds.has(grid)) gridIds.set(grid, ++gridSequence);
    return gridIds.get(grid);
  }

  function tileContent(coords) {
    if (publishedCoverage === null) return {tiles:null, signature:'fallback'};
    const tiles = terrainSources(publishedCoverage, coords);
    return {tiles, signature:tiles.length ? JSON.stringify(tiles.map(gridId)) : null};
  }

  function signatureFor(record) {
    if (record.coverageRevision !== revision) {
      record.coverageRevision = revision;
      const desired = tileContent(record.coords).signature;
      if (record.desired !== desired) record.retryAt = 0;
      record.desired = desired;
    }
    return record.desired;
  }

  function track(record) {
    const desired = signatureFor(record);
    if (!record.request && desired !== null && record.signature !== desired) dirty.add(record);
    else dirty.delete(record);
  }

  function remember(key, record) {
    records.delete(key);
    records.set(key, record);
    // MapLibre manages its own visible tile cache. Drop old bookkeeping
    // without evicting the DEM already drawn by the source.
    if (records.size > TRACKED_TILES_LIMIT) {
      for (const [oldKey, old] of records) {
        if (old.request) continue;
        records.delete(oldKey);
        dirty.delete(old);
        break;
      }
    }
  }

  async function fallbackTiles(zoom, x, y, controller) {
    const request = active;
    const requestSignal = AbortSignal.any([signal, request.signal, AbortSignal.timeout(15_000)]);
    const tileKeyAt = level => {
      const scale = 2 ** (zoom - level);
      return `${level}/${Math.floor(x / scale)}/${Math.floor(y / scale)}`;
    };
    const manifest = getManifest();
    let stub = manifest?.roots?.find(root => root.key === tileKeyAt(7));
    let ground;
    for (let level = 7; stub && level <= zoom; level++) {
      controller.signal.throwIfAborted();
      const entry = stub;
      const node = await cached(pages, entry.key + '/' + entry.pageSha256, 128,
        () => readNode(base, dataset, entry, requestSignal));
      if (node.terrain) ground = node.terrain;
      stub = level < zoom ? node.children.find(child => child.key === tileKeyAt(level + 1)) : null;
    }
    if (!ground) return [];
    controller.signal.throwIfAborted();
    const signature = `${ground.ground.uncompressedSha256}:${ground.validity.uncompressedSha256}`;
    const grid = await cached(grids, `${ground.key}/${signature}`, 24, () => readGround(ground, async descriptor =>
      decodePayload(await fetchCompressed(base, descriptor, requestSignal), descriptor, requestSignal)));
    controller.signal.throwIfAborted();
    requestSignal.throwIfAborted();
    return [{...grid, key:ground.key, signature, bounds:tileCoordinates(ground.key.slice('terrain:'.length)).bounds}];
  }

  async function loadTile({url}, controller) {
    const match = TILE_PATH.exec(url);
    if (!match || !wanted || !active) return empty;
    const coords = match.slice(1).map(Number);
    const [z, x, y] = coords;
    if (x >= 2 ** z || y >= 2 ** z) return empty;
    const key = coords.join('/');
    const content = tileContent(coords);
    const record = records.get(key) ?? {coords, id:{z, x, y}};
    const request = {};
    record.request = request;
    record.coverageRevision = revision;
    record.desired = content.signature;
    remember(key, record);
    dirty.delete(record);
    const requestSignal = AbortSignal.any([controller.signal, active.signal]);
    try {
      const tiles = content.tiles ?? await fallbackTiles(z, x, y, controller);
      requestSignal.throwIfAborted();
      if (!tiles.length) {
        // No active source grid has arrived. An empty DEM lets MapLibre use
        // a loaded parent rather than publishing a synthetic sea-level tile.
        request.signature = content.signature;
        return empty;
      }
      const cacheKey = key + '/' + (content.tiles ? content.signature : JSON.stringify(tiles.map(gridId)));
      const image = await rasterizer.draw(tiles, coords, cacheKey, requestSignal);
      if (requestSignal.aborted) {
        image.close();
        requestSignal.throwIfAborted();
      }
      // Wait for MapLibre to finish decoding this image before refreshing the
      // tile again, even if the active grids changed while the worker ran.
      request.signature = content.signature;
      return {data:image};
    } catch (error) {
      if (record.request === request) {
        record.request = null;
        track(record);
      }
      throw error;
    }
  }

  function tileLoaded({sourceId,coord}) {
    if (sourceId !== SOURCE || !coord) return;
    const {z, x, y} = coord.canonical;
    const record = records.get(`${z}/${x}/${y}`);
    if (record?.request?.signature === undefined) return;
    record.signature = record.request.signature;
    record.request = null;
    record.retryAt = 0;
    track(record);
    if (dirty.has(record)) schedule();
  }

  function tileAborted({sourceId,coord}) {
    if (sourceId !== SOURCE || !coord) return;
    const {z, x, y} = coord.canonical;
    const record = records.get(`${z}/${x}/${y}`);
    if (record) {
      record.request = null;
      track(record);
    }
  }

  function apply() {
    if (refresh) cancelAnimationFrame(refresh);
    refresh = 0;
    const manifest = wanted && getManifest();
    const current = map.getTerrain();
    const source = map.getSource(SOURCE);
    if (!manifest) {
      publishedCoverage = NO_TERRAIN;
      if (current?.source === SOURCE) map.setTerrain(null);
      if (source) map.removeSource(SOURCE);
      return;
    }
    if (!source && coverage?.length === 0) return;
    if (publishedCoverage !== coverage) {
      const changed = publishedCoverage === null || coverage === null || publishedCoverage.length !== coverage.length ||
        coverage.some((grid, index) => gridId(grid) !== gridId(publishedCoverage[index]));
      publishedCoverage = coverage;
      if (changed) {
        revision++;
        for (const record of records.values()) track(record);
      }
    }
    if (!source) {
      // MapLibre uses the parent DEM for each rendered terrain tile. A
      // 128px source tile keeps that parent close to the WebGPU grid level.
      map.addSource(SOURCE, {type:'raster-dem', tiles:[TILE_URL],
        encoding:'mapbox', tileSize:128, minzoom:7, maxzoom:13, bounds:manifest.geographicBounds});
    } else {
      const changed = [], now = performance.now();
      for (const record of dirty) {
        if ((record.retryAt ?? 0) > now) continue;
        record.retryAt = now + REFRESH_INTERVAL;
        changed.push(record.id);
      }
      if (changed.length) map.refreshTiles(SOURCE, changed);
    }
    if (current?.source !== SOURCE) map.setTerrain({source:SOURCE, exaggeration:1});
  }

  function schedule() {
    if (wanted && !refresh) refresh = requestAnimationFrame(apply);
  }

  function moved() {
    if (dirty.size) schedule();
  }

  function settle() {
    // refreshTiles only looks at in-view tiles. Recheck after the last move
    // once MapLibre has brought cached tiles back into view and retries are due.
    clearTimeout(finalRefresh);
    if (wanted && dirty.size) {
      schedule();
      finalRefresh = setTimeout(moved, REFRESH_INTERVAL);
    }
  }

  function reset() {
    clearTimeout(finalRefresh);
    active?.abort();
    active = null;
    rasterizer.stop();
    pages.clear();
    grids.clear();
    records.clear();
    dirty.clear();
  }

  maplibre.addProtocol(PROTOCOL, loadTile);
  map.on('move', moved);
  map.on('moveend', settle);
  map.on('sourcedata', tileLoaded);
  map.on('sourcedataabort', tileAborted);
  signal.addEventListener('abort', () => {
    if (refresh) cancelAnimationFrame(refresh);
    reset();
    map.off('move', moved);
    map.off('moveend', settle);
    map.off('sourcedata', tileLoaded);
    map.off('sourcedataabort', tileAborted);
    maplibre.removeProtocol(PROTOCOL);
  }, {once:true});
  return {
    setEnabled(enabled, tiles) {
      const next = enabled ? tiles : NO_TERRAIN;
      const source = enabled && map.getSource(SOURCE);
      if (wanted === enabled && coverage === next && (!enabled || source)) return;
      coverage = next;
      wanted = enabled;
      if (enabled) {
        if (!source && records.size) reset();
        active ??= new AbortController();
        if (source) schedule();
        else apply();
      } else {
        reset();
        apply();
      }
    },
  };
}

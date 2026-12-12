import {decodePayload,fetchCompressed} from './resources.js?v=stream-validation';
import {readGround,readNode,tileCoordinates} from './terrain-data.js?v=urban-terrain';
import {DEM_SIZE,terrainRgb,terrainSources} from './terrain-raster.js?v=dem-coverage';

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

// Only one job is in flight. Skip cloning grids the worker confirmed it still
// holds, and let cancelled queued jobs go without sending their source data.
function createRasterizer(gridToken) {
  const waiting = [];
  let resident = new Set();
  let worker, current, sequence = 0, unavailable = false;

  function stop(reason = new DOMException('지형 요청이 취소되었습니다.', 'AbortError')) {
    worker?.terminate();
    worker = null;
    resident.clear();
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
    const {id, key, tiles, coords, fillGaps} = current;
    const tokens = tiles.map(gridToken);
    const missing = tiles.map((grid, i) => resident.has(tokens[i]) ? null : grid);
    try {worker.postMessage({id, key, tiles:missing, tokens, coords, fillGaps});}
    catch {fail();}
  }

  function start() {
    if (worker || unavailable || typeof Worker !== 'function') return;
    try {
      const running = worker = new Worker(new URL('./terrain-raster-worker.js?v=dem-coverage', import.meta.url), {type:'module'});
      running.onmessage = ({data:{id, image, error, retained}}) => {
        if (worker !== running || id !== current?.id) {image?.close(); return;}
        if (error) {fail(); return;}
        resident = new Set(retained);
        const job = current;
        current = null;
        job.finish(image);
        next();
      };
      running.onerror = running.onmessageerror = () => {
        if (worker === running) fail();
      };
    } catch {fail();}
  }

  return {
    stop,
    async draw(tiles, coords, key, signal, fillGaps) {
      signal.throwIfAborted();
      start();
      if (worker) {
        try {
          return await new Promise((resolve, reject) => {
            const job = {id:++sequence, key, tiles, coords, fillGaps, finish(image, error) {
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
      return createImageBitmap(new ImageData(terrainRgb(tiles, coords, fillGaps), DEM_SIZE, DEM_SIZE), {colorSpaceConversion:'none'});
    },
  };
}

const TILE_PATH = /^wgpu-dem:\/\/tiles\/(7|8|9|10|11|12|13)\/(\d{1,4})\/(\d{1,4})$/;
const TILE_URL = `${PROTOCOL}://tiles/{z}/{x}/{y}`;
const TRACKED_TILES_LIMIT = 2048;
const REFRESH_INTERVAL = 100;
const ERROR_RETRY_DELAYS = [250, 750, 2000];

export function createTerrainDrape({map, maplibre, base, dataset, getManifest, getResidentTerrain, signal}) {
  const pages = new Map(), grids = new Map(), records = new Map(), dirty = new Set(), gridIds = new WeakMap();
  const partial = new Set(), retries = new Set();
  const rasterizer = createRasterizer(gridId);
  const empty = {data:null};
  let wanted = false, active = null, coverage = NO_TERRAIN, publishedCoverage = NO_TERRAIN;
  let cacheRevision, publishedCacheRevision;
  let gridSequence = 0, revision = 0, refresh = 0, finalRefresh = 0, retryTimer;

  function gridToken(grid) {
    if (!gridIds.has(grid)) gridIds.set(grid, ++gridSequence);
    return gridIds.get(grid);
  }

  function gridId(grid) {
    if (typeof grid.key === 'string' && typeof grid.signature === 'string' && grid.signature) {
      return `${grid.key}/${grid.signature}`;
    }
    return gridToken(grid);
  }

  function tileContent(coords) {
    if (publishedCoverage === null) return {tiles:null, signature:'fallback'};
    const tiles = terrainSources(publishedCoverage, coords);
    if (!tiles.length) return {tiles, signature:null};
    const [z, x, y] = coords;
    // The planner emits non-overlapping XYZ squares. If all intersecting
    // grids are descendants, their dyadic areas add up exactly.
    const hasGaps = tiles.reduce((area, {bounds}) => area + (bounds[2] - bounds[0]) ** 2, 0) < 4 ** -z;
    if (hasGaps) {
      for (let level = z; level >= 7; level--) {
        const parent = getResidentTerrain?.(tileKeyAt(z, x, y, level));
        if (!parent) continue;
        tiles.unshift(parent);
        return {tiles, hasGaps, signature:'gaps/' + JSON.stringify(tiles.map(gridId))};
      }
      // Keep the DEM already drawn or let MapLibre fall back to a loaded
      // parent. A partial raster would overwrite uncovered terrain with 0 m.
      return {tiles:NO_TERRAIN, hasGaps, signature:null};
    }
    return {tiles, hasGaps, signature:JSON.stringify(tiles.map(gridId))};
  }

  function setContent(record, {signature, hasGaps}) {
    record.coverageRevision = revision;
    if (record.desired !== signature) clearFailures(record);
    record.desired = signature;
    if (hasGaps) partial.add(record);
    else partial.delete(record);
  }

  function track(record) {
    if (record.coverageRevision !== revision) setContent(record, tileContent(record.coords));
    const failures = record.failures ?? 0;
    if (!record.request && record.desired !== null && failures <= ERROR_RETRY_DELAYS.length &&
        (failures > 0 || record.signature !== record.desired)) {
      dirty.add(record);
    } else {
      dirty.delete(record);
    }
  }

  function clearFailures(record) {
    record.retryAt = 0;
    record.failures = 0;
    retries.delete(record);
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
        partial.delete(old);
        retries.delete(old);
        break;
      }
    }
  }

  function tileKeyAt(zoom, x, y, level) {
    const scale = 2 ** (zoom - level);
    return `${level}/${Math.floor(x / scale)}/${Math.floor(y / scale)}`;
  }

  async function fallbackTiles(zoom, x, y, controller) {
    const request = active;
    const requestSignal = AbortSignal.any([signal, request.signal, AbortSignal.timeout(15_000)]);
    const manifest = getManifest();
    let stub = manifest?.roots?.find(root => root.key === tileKeyAt(zoom, x, y, 7));
    let ground;
    for (let level = 7; stub && level <= zoom; level++) {
      controller.signal.throwIfAborted();
      const entry = stub;
      const node = await cached(pages, entry.key + '/' + entry.pageSha256, 128,
        () => readNode(base, dataset, entry, requestSignal));
      if (node.terrain) ground = node.terrain;
      stub = level < zoom ? node.children.find(child => child.key === tileKeyAt(zoom, x, y, level + 1)) : null;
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
    setContent(record, content);
    remember(key, record);
    dirty.delete(record);
    retries.delete(record);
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
      const image = await rasterizer.draw(tiles, coords, cacheKey, requestSignal, content.hasGaps);
      if (requestSignal.aborted) {
        image.close();
        requestSignal.throwIfAborted();
      }
      // Wait for MapLibre to finish decoding this image before refreshing the
      // tile again, even if the active grids changed while the worker ran.
      request.signature = content.signature;
      request.hasImage = true;
      return {data:image};
    } catch (error) {
      if (records.get(key) === record && record.request === request) {
        record.request = null;
        track(record);
      }
      throw error;
    }
  }

  function refreshBorder(tile, neighbor, relation, dx, dy) {
    tile.dem.backfillBorder(neighbor.dem, dx, dy);
    relation.backfilled = true;
    tile.needsTerrainPrepare = true;
    tile.needsHillshadePrepare = true;
    tile.needsColorReliefPrepare = true;
  }

  // In MapLibre 6.13 a reload resets the incoming tile's flags, while an
  // existing neighbor still marks its reciprocal padding as filled. Update
  // those copies in place and keep MapLibre as the sole owner of decoded tiles.
  function refreshNeighborBorders(record, tile) {
    if (!tile?.dem?.backfillBorder || typeof WeakRef !== 'function') return;
    if (record.tile?.deref() === tile && record.signature === record.request.signature) return;
    record.tile = new WeakRef(tile);
    const [z, x, y] = record.coords;
    const side = 2 ** z;
    for (let dy = -1; dy <= 1; dy++) {
      if (y + dy < 0 || y + dy >= side) continue;
      for (let dx = -1; dx <= 1; dx++) {
        if (!dx && !dy) continue;
        const neighborX = (x + dx + side) % side;
        const neighbor = records.get(`${z}/${neighborX}/${y + dy}`)?.tile?.deref();
        if (!neighbor?.dem?.backfillBorder || neighbor.dem.dim !== tile.dem.dim) continue;
        const adjacent = tile.neighboringTiles?.[neighbor.tileID.key];
        const reciprocal = neighbor.neighboringTiles?.[tile.tileID.key];
        if (!adjacent || !reciprocal) continue;
        if (!adjacent.backfilled) refreshBorder(tile, neighbor, adjacent, dx, dy);
        refreshBorder(neighbor, tile, reciprocal, -dx, -dy);
      }
    }
  }

  function eventRecord({sourceId, tile, coord = tile?.tileID}) {
    if (sourceId !== SOURCE || !coord?.canonical) return;
    const {z, x, y} = coord.canonical;
    return records.get(`${z}/${x}/${y}`);
  }

  function tileLoaded(event) {
    const record = eventRecord(event);
    if (record?.request?.signature === undefined) return;
    if (record.request.hasImage) refreshNeighborBorders(record, event.tile);
    record.signature = record.request.signature;
    record.request = null;
    clearFailures(record);
    track(record);
    if (dirty.has(record)) schedule();
  }

  function tileAborted(event) {
    const record = eventRecord(event);
    if (record) {
      record.request = null;
      track(record);
    }
  }

  function tileFailed(event) {
    const record = eventRecord(event);
    if (!record) return;
    record.request = null;
    track(record);
    if (record.desired === null) return;
    const failures = record.failures ?? 0;
    const delay = ERROR_RETRY_DELAYS[failures];
    record.failures = Math.min(failures + 1, ERROR_RETRY_DELAYS.length + 1);
    retries.delete(record);
    if (delay !== undefined) {
      record.retryAt = performance.now() + delay;
      retries.add(record);
    }
    track(record);
    scheduleErrorRetry();
  }

  function scheduleErrorRetry() {
    clearTimeout(retryTimer);
    let earliest = Infinity;
    for (const record of retries) earliest = Math.min(earliest, record.retryAt);
    if (wanted && Number.isFinite(earliest)) retryTimer = setTimeout(schedule, Math.max(0, earliest - performance.now()));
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
    const changed = publishedCoverage !== coverage && (publishedCoverage === null || coverage === null ||
      publishedCoverage.length !== coverage.length ||
      coverage.some((grid, index) => gridId(grid) !== gridId(publishedCoverage[index])));
    const cacheChanged = publishedCacheRevision !== cacheRevision;
    publishedCoverage = coverage;
    publishedCacheRevision = cacheRevision;
    if (changed || cacheChanged && partial.size) {
      revision++;
      for (const record of changed ? records.values() : partial) track(record);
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
        // MapLibre ignores out-of-view coordinates. Do not keep scheduling a
        // timer for them unless an actual reload reports another error.
        retries.delete(record);
        changed.push(record.id);
      }
      if (changed.length) map.refreshTiles(SOURCE, changed);
    }
    scheduleErrorRetry();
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
    clearTimeout(retryTimer);
    active?.abort();
    active = null;
    rasterizer.stop();
    pages.clear();
    grids.clear();
    records.clear();
    dirty.clear();
    partial.clear();
    retries.clear();
  }

  maplibre.addProtocol(PROTOCOL, loadTile);
  map.on('move', moved);
  map.on('moveend', settle);
  map.on('sourcedata', tileLoaded);
  map.on('sourcedataabort', tileAborted);
  // DEM decoding can fail after the protocol already returned its bitmap.
  map.on('error', tileFailed);
  signal.addEventListener('abort', () => {
    if (refresh) cancelAnimationFrame(refresh);
    reset();
    map.off('move', moved);
    map.off('moveend', settle);
    map.off('sourcedata', tileLoaded);
    map.off('sourcedataabort', tileAborted);
    map.off('error', tileFailed);
    maplibre.removeProtocol(PROTOCOL);
  }, {once:true});
  return {
    setEnabled(enabled, tiles, terrainCacheRevision) {
      const next = enabled ? tiles : NO_TERRAIN;
      const source = enabled && map.getSource(SOURCE);
      const unchanged = wanted === enabled && coverage === next && (!enabled || source);
      if (unchanged && (cacheRevision === terrainCacheRevision || !partial.size)) return;
      cacheRevision = terrainCacheRevision;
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

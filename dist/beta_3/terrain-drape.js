import {decodePayload,fetchCompressed} from './resources.js?v=stream-validation';
import {GRID_SIZE,readGround,readNode,tileCoordinates} from './terrain-data.js?v=urban-terrain';

const CELLS = GRID_SIZE - 1;
// Oversample the native 128-cell grid before MapLibre's bilinear filter.
export const DEM_SIZE = 512;
// Terrain-RGB encodes zero metres as 100,000.
const FLAT_PIXEL = new Uint32Array(Uint8Array.of(1, 134, 160, 255).buffer)[0];
const NO_TERRAIN = Object.freeze([]);
const CIRCUMFERENCE = 2 * Math.PI * 6_371_008.8;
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

function triangleHeight({heights, validity}, a, b, c, aWeight, bWeight, cWeight) {
  // GroundAtlas accepts the triangle only when all three vertices are valid.
  if (validity[a] !== 1 || validity[b] !== 1 || validity[c] !== 1) return undefined;
  return heights[a] * aWeight + heights[b] * bWeight + heights[c] * cWeight;
}

function elevationAt(grid, x, y) {
  const column = Math.min(CELLS - 1, Math.floor(x));
  const row = Math.min(CELLS - 1, Math.floor(y));
  const dx = x - column, dy = y - row;
  const nw = row * GRID_SIZE + column, ne = nw + 1, sw = nw + GRID_SIZE, se = sw + 1;
  return dx + dy <= 1
    ? triangleHeight(grid, nw, sw, ne, 1 - dx - dy, dy, dx)
    : triangleHeight(grid, ne, sw, se, 1 - dy, 1 - dx, dx + dy - 1);
}

export function terrainRgb(tiles, [level, x, y]) {
  const size = DEM_SIZE;
  const side = 2 ** -level;
  const pixel = side / size;
  const west = x * side, north = y * side;
  const east = west + side, south = north + side;
  const rgba = new Uint8ClampedArray(new Uint32Array(size * size).fill(FLAT_PIXEL).buffer);
  const sources = tiles.filter(({bounds: [w, n, e, s]}) => w < east && e > west && n < south && s > north)
    .sort((a, b) => (b.bounds[2] - b.bounds[0]) - (a.bounds[2] - a.bounds[0]));
  if (!sources.length) return rgba;
  const metresPerRow = Array.from({length: size}, (_, row) =>
    CIRCUMFERENCE / Math.cosh(Math.PI * (1 - 2 * (north + (row + .5) * pixel))));
  // A fine valid triangle replaces the parent there, just as in GroundAtlas.
  for (const grid of sources) {
    const [w, n, e, s] = grid.bounds;
    const scale = CELLS / (e - w);
    const firstX = Math.max(0, Math.ceil((w - west) / pixel - .5));
    const firstY = Math.max(0, Math.ceil((n - north) / pixel - .5));
    const endX = Math.min(size, Math.ceil((e - west) / pixel - .5));
    const endY = Math.min(size, Math.ceil((s - north) / pixel - .5));
    for (let row = firstY; row < endY; row++) {
      const sampleY = (north + (row + .5) * pixel - n) * scale;
      for (let column = firstX; column < endX; column++) {
        const height = elevationAt(grid, (west + (column + .5) * pixel - w) * scale, sampleY);
        if (height === undefined) continue;
        const encoded = Math.max(0, Math.min(0xffffff, Math.round((height * metresPerRow[row] + 10_000) * 10)));
        const offset = (row * size + column) * 4;
        rgba[offset] = encoded >>> 16;
        rgba[offset + 1] = encoded >>> 8 & 255;
        rgba[offset + 2] = encoded & 255;
      }
    }
  }
  return rgba;
}

export function createTerrainDrape({map, maplibre, base, dataset, getManifest, signal}) {
  const pages = new Map(), grids = new Map();
  const path = new RegExp(`^${PROTOCOL}://tiles/(7|8|9|10|11|12|13)/(\\d{1,4})/(\\d{1,4})/(\\d+)$`);
  const empty = {data: new ArrayBuffer()};
  let wanted = false;
  let active = null;
  let coverage = NO_TERRAIN, publishedCoverage = NO_TERRAIN, revision = 0, published = -1, refresh = 0;
  const tileUrl = () => `${PROTOCOL}://tiles/{z}/{x}/{y}/${published}`;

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
    const signature = `${ground.key}/${ground.ground.sha256}/${ground.validity.sha256}`;
    const grid = await cached(grids, signature, 24, () => readGround(ground, async descriptor =>
      decodePayload(await fetchCompressed(base, descriptor, requestSignal), descriptor, requestSignal)));
    controller.signal.throwIfAborted();
    requestSignal.throwIfAborted();
    return [{...grid, bounds: tileCoordinates(ground.key.slice('terrain:'.length)).bounds}];
  }

  async function loadTile({url}, controller) {
    const match = path.exec(url);
    if (!match || !wanted || !active) return empty;
    const [zoom, x, y, version] = match.slice(1).map(Number);
    if (x >= 2 ** zoom || y >= 2 ** zoom) return empty;
    if (version !== published) throw new DOMException('지형 범위가 변경되었습니다.', 'AbortError');
    const tiles = publishedCoverage ?? await fallbackTiles(zoom, x, y, controller);
    controller.signal.throwIfAborted();
    if (version !== published) throw new DOMException('지형 범위가 변경되었습니다.', 'AbortError');
    const pixels = new ImageData(terrainRgb(tiles, [zoom, x, y]), DEM_SIZE, DEM_SIZE);
    const data = await createImageBitmap(pixels, {colorSpaceConversion: 'none'});
    if (controller.signal.aborted || !wanted || version !== published) {
      data.close();
      throw new DOMException('지형 범위가 변경되었습니다.', 'AbortError');
    }
    return {data};
  }

  function apply() {
    const enabled = wanted && getManifest();
    const current = map.getTerrain();
    if (!enabled) {
      published = -1;
      publishedCoverage = NO_TERRAIN;
      if (current?.source === SOURCE) map.setTerrain(null);
      return;
    }
    const source = map.getSource(SOURCE);
    if (!source && coverage?.length === 0) return;
    const previous = published;
    published = revision;
    publishedCoverage = coverage;
    if (!source) {
      // MapLibre uses the parent DEM for each rendered terrain tile. A
      // 128px source tile keeps that parent close to the WebGPU grid level.
      map.addSource(SOURCE, {type: 'raster-dem', tiles: [tileUrl()],
        encoding: 'mapbox', tileSize: 128, minzoom: 7, maxzoom: 13, bounds: enabled.geographicBounds});
    } else if (previous !== published) source.setTiles([tileUrl()]);
    if (current?.source !== SOURCE) map.setTerrain({source: SOURCE, exaggeration: 1});
  }

  maplibre.addProtocol(PROTOCOL, loadTile);
  signal.addEventListener('abort', () => {
    if (refresh) cancelAnimationFrame(refresh);
    active?.abort();
    maplibre.removeProtocol(PROTOCOL);
  }, {once:true});
  return {
    setEnabled(enabled, tiles) {
      const next = enabled ? tiles : NO_TERRAIN;
      if (coverage !== next) {
        coverage = next;
        revision++;
      }
      if (wanted !== enabled) {
        wanted = enabled;
        if (enabled) active = new AbortController();
        else {
          active?.abort();
          active = null;
          // A rapidly re-enabled source must be able to retry canceled tiles.
          pages.clear();
          grids.clear();
        }
      }
      if (!enabled || map.getTerrain()?.source !== SOURCE || !map.getSource(SOURCE)) {
        if (refresh) cancelAnimationFrame(refresh);
        refresh = 0;
        apply();
      } else if (published !== revision && !refresh) {
        refresh = requestAnimationFrame(() => {refresh = 0; apply();});
      }
    },
  };
}

import {decodePayload,fetchCompressed} from './resources.js?v=stream-validation';
import {GRID_SIZE,readGround,readNode} from './terrain-data.js?v=urban-terrain';

const SIZE = GRID_SIZE - 1;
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
  const wa = aWeight * validity[a], wb = bWeight * validity[b], wc = cWeight * validity[c];
  const weight = wa + wb + wc;
  return weight ? (heights[a] * wa + heights[b] * wb + heights[c] * wc) / weight : 0;
}

function elevationAt(grid, x, y) {
  const column = Math.min(SIZE - 1, Math.floor(x));
  const row = Math.min(SIZE - 1, Math.floor(y));
  const dx = x - column, dy = y - row;
  const nw = row * GRID_SIZE + column, ne = nw + 1, sw = nw + GRID_SIZE, se = sw + 1;
  return dx + dy <= 1
    ? triangleHeight(grid, nw, sw, ne, 1 - dx - dy, dy, dx)
    : triangleHeight(grid, ne, sw, se, 1 - dy, 1 - dx, dx + dy - 1);
}

export function terrainRgb(grid, [level, x, y], [sourceLevel, sourceX, sourceY]) {
  const ratio = 2 ** (sourceLevel - level);
  const rowScale = 2 ** -level;
  const xOffset = (x * ratio - sourceX) * SIZE;
  const yOffset = (y * ratio - sourceY) * SIZE;
  const rgba = new Uint8ClampedArray(SIZE * SIZE * 4);
  for (let row = 0; row < SIZE; row++) {
    const worldY = (y + (row + .5) / SIZE) * rowScale;
    const metres = CIRCUMFERENCE / Math.cosh(Math.PI * (1 - 2 * worldY));
    const sampleY = yOffset + (row + .5) * ratio;
    for (let column = 0; column < SIZE; column++) {
      const height = elevationAt(grid, xOffset + (column + .5) * ratio, sampleY) * metres;
      const encoded = Math.max(0, Math.min(0xffffff, Math.round((height + 10_000) * 10)));
      const offset = (row * SIZE + column) * 4;
      rgba[offset] = encoded >>> 16;
      rgba[offset + 1] = encoded >>> 8 & 255;
      rgba[offset + 2] = encoded & 255;
      rgba[offset + 3] = 255;
    }
  }
  return rgba;
}

export function createTerrainDrape({map, maplibre, base, dataset, getManifest, signal}) {
  const pages = new Map(), grids = new Map();
  const path = new RegExp(`^${PROTOCOL}://tiles/(7|8|9|10|11|12|13)/(\\d{1,4})/(\\d{1,4})$`);
  const empty = {data: new ArrayBuffer()};
  let wanted = false;
  let active = null;

  async function loadTile({url}, controller) {
    const match = path.exec(url);
    if (!match || !wanted || !active) return empty;
    const [zoom, x, y] = match.slice(1).map(Number);
    if (x >= 2 ** zoom || y >= 2 ** zoom) return empty;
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
    if (!ground) return empty;
    controller.signal.throwIfAborted();
    const signature = `${ground.key}/${ground.ground.sha256}/${ground.validity.sha256}`;
    const grid = await cached(grids, signature, 24, () => readGround(ground, async descriptor =>
      decodePayload(await fetchCompressed(base, descriptor, requestSignal), descriptor, requestSignal)));
    controller.signal.throwIfAborted();
    requestSignal.throwIfAborted();
    const source = ground.key.slice('terrain:'.length).split('/').map(Number);
    const pixels = new ImageData(terrainRgb(grid, [zoom, x, y], source), SIZE, SIZE);
    return {data: await createImageBitmap(pixels, {colorSpaceConversion: 'none'})};
  }

  function apply() {
    const enabled = wanted && getManifest();
    const current = map.getTerrain();
    if (!enabled) {
      if (current?.source === SOURCE) map.setTerrain(null);
      return;
    }
    if (!map.getSource(SOURCE)) {
      map.addSource(SOURCE, {type: 'raster-dem', tiles: [`${PROTOCOL}://tiles/{z}/{x}/{y}`],
        encoding: 'mapbox', tileSize: 256, minzoom: 7, maxzoom: 13, bounds: enabled.geographicBounds});
    }
    if (current?.source !== SOURCE) map.setTerrain({source: SOURCE, exaggeration: 1});
  }

  maplibre.addProtocol(PROTOCOL, loadTile);
  signal.addEventListener('abort', () => {
    active?.abort();
    maplibre.removeProtocol(PROTOCOL);
  }, {once:true});
  return {
    setEnabled(enabled) {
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
      apply();
    },
  };
}

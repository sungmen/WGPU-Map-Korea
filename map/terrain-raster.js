import {GRID_SIZE} from './terrain-data.js?v=urban-terrain';

const CELLS = GRID_SIZE - 1;
// Oversample the native 128-cell grid before MapLibre's bilinear filter.
export const DEM_SIZE = 512;
// Terrain-RGB encodes zero metres as 100,000.
const FLAT_PIXEL = new Uint32Array(Uint8Array.of(1, 134, 160, 255).buffer)[0];
const CIRCUMFERENCE = 2 * Math.PI * 6_371_008.8;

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

export function terrainSources(tiles, [level, x, y]) {
  const side = 2 ** -level;
  const west = x * side, north = y * side;
  const east = west + side, south = north + side;
  return tiles.filter(({bounds: [w, n, e, s]}) => w < east && e > west && n < south && s > north)
    .sort(({bounds: a}, {bounds: b}) =>
      (b[2] - b[0]) - (a[2] - a[0]) || a[0] - b[0] || a[1] - b[1]);
}

export function terrainRgb(tiles, [level, x, y], fillGaps = false) {
  const size = DEM_SIZE;
  const side = 2 ** -level;
  const pixel = side / size;
  const west = x * side, north = y * side;
  const pixels = new Uint32Array(size * size).fill(FLAT_PIXEL);
  const rgba = new Uint8ClampedArray(pixels.buffer);
  const sources = terrainSources(tiles, [level, x, y]);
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
        if (height === undefined) {
          // An inactive parent only fills uncovered areas. Preserve genuine
          // no-data triangles inside active grids, including coastal edges.
          if (fillGaps && grid !== sources[0]) pixels[row * size + column] = FLAT_PIXEL;
          continue;
        }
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

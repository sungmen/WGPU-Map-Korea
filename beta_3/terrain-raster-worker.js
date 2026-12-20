import {DEM_SIZE,terrainRgb} from './terrain-raster.js?v=dem-coverage';

// Replace one 1 MiB RGBA slot with at most twelve 129² × 5 byte grids.
const rasters = new Map(), grids = new Map();

function remember(cache, key, value, limit) {
  cache.delete(key);
  cache.set(key, value);
  if (cache.size > limit) cache.delete(cache.keys().next().value);
}

self.onmessage = async ({data:{id, key, tiles, tokens, coords, fillGaps}}) => {
  try {
    // Resolve the entire job before updating the LRU: a batch may need a
    // previously retained grid even after inserting more than twelve others.
    const sources = tiles.map((tile, i) => tile ?? grids.get(tokens[i]));
    const pixels = rasters.get(key) ?? terrainRgb(sources, coords, fillGaps);
    sources.forEach((grid, i) => remember(grids, tokens[i], grid, 12));
    remember(rasters, key, pixels, 11);
    const image = await createImageBitmap(new ImageData(pixels, DEM_SIZE, DEM_SIZE), {colorSpaceConversion:'none'});
    self.postMessage({id, image, retained:[...grids.keys()]}, [image]);
  } catch {
    self.postMessage({id, error:true});
  }
};

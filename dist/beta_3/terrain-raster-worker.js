import {DEM_SIZE,terrainRgb} from './terrain-raster.js?v=incremental-dem';

const CACHE_TILES = 12;
const cache = new Map();

self.onmessage = async ({data:{id, key, tiles, coords}}) => {
  try {
    const pixels = cache.get(key) ?? terrainRgb(tiles, coords);
    cache.delete(key);
    cache.set(key, pixels);
    if (cache.size > CACHE_TILES) cache.delete(cache.keys().next().value);
    const image = await createImageBitmap(new ImageData(pixels, DEM_SIZE, DEM_SIZE), {colorSpaceConversion:'none'});
    self.postMessage({id, image}, [image]);
  } catch {
    self.postMessage({id, error:true});
  }
};

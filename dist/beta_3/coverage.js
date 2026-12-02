import {DatasetRequestError,decodePayload,fetchCompressed,fetchPage} from './resources.js?v=stream-validation';

const MODES = ['buildings', 'terrain'];
const LABELS = {buildings: '건물', terrain: '지형'};
const COLORS = {buildings: '#53458c', terrain: '#137184'};
const MIN_LEVEL = 7;
const MAX_LEVEL = 13;
const MAX_NODES = 40_000;
const MAX_VISIBLE_CELLS = 900;
const MERCATOR_LATITUDE = 85.0511287798066;
const emptyFeatures = {type: 'FeatureCollection', features: []};

function mercator(lng, lat) {
  const radians = Math.max(-MERCATOR_LATITUDE, Math.min(MERCATOR_LATITUDE, lat)) * Math.PI / 180;
  return [(lng + 180) / 360, (1 - Math.asinh(Math.tan(radians)) / Math.PI) / 2];
}

function latitude(y) {
  return Math.atan(Math.sinh(Math.PI * (1 - 2 * y))) * 180 / Math.PI;
}

function tileAt(fraction, count) {
  return Math.max(0, Math.min(count - 1, Math.floor(fraction * count)));
}

export function createCoverageIndex(value, dataset) {
  const {version, datasetId, rootZoom, leafZoom, tiles} = value ?? {};
  if (version !== 1 || datasetId !== dataset || !Number.isInteger(rootZoom) || !Number.isInteger(leafZoom) ||
      rootZoom < MIN_LEVEL || leafZoom > MAX_LEVEL || leafZoom < rootZoom ||
      !Array.isArray(tiles) || tiles.length > MAX_NODES) {
    throw new Error('자료 범위 목록의 형식이 올바르지 않습니다.');
  }

  const fineCount = 2 ** leafZoom;
  const rootWidth = 2 ** (leafZoom - rootZoom);
  const roots = new Map();
  const seen = new Set();
  for (const row of tiles) {
    if (!Array.isArray(row) || row.length !== 4 || !row.every(Number.isInteger)) {
      throw new Error('자료 범위 타일의 형식이 올바르지 않습니다.');
    }
    const [z, x, y, mask] = row;
    if (z < rootZoom || z > leafZoom || x < 0 || x >= 2 ** z || y < 0 || y >= 2 ** z || mask < 1 || mask > 3) {
      throw new Error('자료 범위 타일의 좌표 또는 종류가 올바르지 않습니다.');
    }
    const key = `${z}/${x}/${y}`;
    if (seen.has(key)) throw new Error('자료 범위 타일이 중복되었습니다.');
    seen.add(key);
    const width = 2 ** (leafZoom - z);
    const startX = x * width;
    const startY = y * width;
    const rootKey = Math.floor(startX / rootWidth) + Math.floor(startY / rootWidth) * 2 ** rootZoom;
    let root = roots.get(rootKey);
    if (!root) {
      if (roots.size >= 64) throw new Error('자료 범위 루트가 너무 많습니다.');
      root = Array.from(MODES, () => new Uint8Array(rootWidth * rootWidth));
      roots.set(rootKey, root);
    }
    const offset = startX % rootWidth + startY % rootWidth * rootWidth;
    for (const [index, values] of root.entries()) {
      if ((mask & (1 << index)) === 0) continue;
      for (let row = 0; row < width; row++) {
        const start = offset + row * rootWidth;
        for (let cell = start; cell < start + width; cell++) {
          values[cell] = Math.max(z, values[cell]);
        }
      }
    }
  }

  function layerAndOffset(x, y) {
    const rootKey = Math.floor(x / rootWidth) + Math.floor(y / rootWidth) * 2 ** rootZoom;
    return [roots.get(rootKey), x % rootWidth + y % rootWidth * rootWidth];
  }

  function at(lng, lat) {
    if (!Number.isFinite(lng) || !Number.isFinite(lat) || Math.abs(lng) > 180 || Math.abs(lat) > MERCATOR_LATITUDE) {
      return {buildings: 0, terrain: 0};
    }
    const [x, y] = mercator(lng, lat);
    const [root, offset] = layerAndOffset(tileAt(x, fineCount), tileAt(y, fineCount));
    return {buildings: root?.[0][offset] ?? 0, terrain: root?.[1][offset] ?? 0};
  }

  function quality(mode, x, y, width) {
    const [root, offset] = layerAndOffset(x, y);
    if (!root) return 0;
    const values = root[mode];
    let classes = 0;
    for (let row = 0; row < width && classes !== 3; row++) {
      const start = offset + row * rootWidth;
      for (let cell = start; cell < start + width && classes !== 3; cell++) {
        const level = values[cell];
        if (level > 0) classes |= level === leafZoom ? 2 : 1;
      }
    }
    return classes;
  }

  function features(mode, {west, east, south, north}, zoom) {
    const modeIndex = MODES.indexOf(mode);
    if (modeIndex < 0 || ![west, east, south, north, zoom].every(Number.isFinite)) return emptyFeatures;
    const [left, top] = mercator(west, north);
    const [right, bottom] = mercator(east, south);
    const boundsAt = level => {
      const count = 2 ** level;
      return [tileAt(left, count), tileAt(top, count), tileAt(right, count), tileAt(bottom, count)];
    };
    let level = Math.max(rootZoom, Math.min(leafZoom, Math.floor(zoom) + 2));
    let [x1, y1, x2, y2] = boundsAt(level);
    while (level > rootZoom && (x2 - x1 + 1) * (y2 - y1 + 1) > MAX_VISIBLE_CELLS) {
      [x1, y1, x2, y2] = boundsAt(--level);
    }
    const scale = 2 ** level;
    const width = 2 ** (leafZoom - level);
    const features = [];
    // Iterate stored roots even when an extreme camera view spans the whole world.
    for (const key of roots.keys()) {
      const rootScale = 2 ** rootZoom;
      const cellsPerRoot = 2 ** (level - rootZoom);
      const xStart = (key % rootScale) * cellsPerRoot;
      const yStart = Math.floor(key / rootScale) * cellsPerRoot;
      for (let y = Math.max(y1, yStart); y <= Math.min(y2, yStart + cellsPerRoot - 1); y++) {
        for (let x = Math.max(x1, xStart); x <= Math.min(x2, xStart + cellsPerRoot - 1); x++) {
          const grade = quality(modeIndex, x * width, y * width, width);
          if (!grade) continue;
          const west = x * 360 / scale - 180;
          const east = (x + 1) * 360 / scale - 180;
          const north = latitude(y / scale);
          const south = latitude((y + 1) / scale);
          features.push({type: 'Feature', properties: {grade}, geometry: {type: 'Polygon',
            coordinates: [[[west, south], [east, south], [east, north], [west, north], [west, south]]]}});
        }
      }
    }
    return {type: 'FeatureCollection', features};
  }

  return {at, features, finest: leafZoom};
}

export function connectCoverage({map, controls, legend, status, panelStatus, key, retry, base,
  dataset, getManifest, isMapReady, signal}) {
  const inputs = [...controls.querySelectorAll('input[type="checkbox"]')];
  let index, pending;
  let state = 'off';
  function report(next, text) {
    state = next;
    legend.dataset.state = next;
    legend.hidden = next === 'off';
    key.hidden = next !== 'ready';
    retry.hidden = next !== 'network-error' && next !== 'invalid';
    if (status.textContent !== text) status.textContent = text;
    panelStatus.textContent = text;
  }

  function render(selection) {
    if (!isMapReady()) return;
    const style = map.getStyle();
    if (!style?.layers) return;
    const bounds = map.getBounds();
    const view = {west: bounds.getWest(), east: bounds.getEast(), south: bounds.getSouth(), north: bounds.getNorth()};
    const zoom = map.getZoom();
    for (const mode of MODES) {
      const id = `dataset-coverage-${mode}`;
      const selected = selection.includes(mode);
      const source = map.getSource(id);
      if (!selected) {
        if (source) map.setLayoutProperty(id, 'visibility', 'none');
        continue;
      }
      const data = index.features(mode, view, zoom);
      if (source) source.setData(data);
      else {
        const before = style.layers.find(layer => layer.type !== 'raster')?.id;
        map.addSource(id, {type: 'geojson', data});
        map.addLayer({
          id, type: 'fill', source: id,
          paint: {
            'fill-color': COLORS[mode],
            'fill-outline-color': COLORS[mode],
            'fill-opacity': ['match', ['get', 'grade'], 2, 0.33, 3, 0.23, 0.13],
          },
        }, before);
      }
      map.setLayoutProperty(id, 'visibility', 'visible');
    }
  }

  const selection = () => inputs.filter(input => input.checked).map(input => input.value);
  function refresh() {
    const modes = selection();
    if (!index || modes.length === 0) return;
    const {lng, lat} = map.getCenter();
    const levels = index.at(lng, lat);
    const labels = modes.map(mode => {
      const level = levels[mode];
      return LABELS[mode] + ' ' + (level ? `${level === index.finest ? '상세' : '기본'} z${level}` : '수록 타일 없음');
    });
    report('ready', '지도 중심 · ' + labels.join(' / '));
    for (const swatch of key.querySelectorAll('[data-coverage-mode]')) {
      swatch.hidden = !modes.includes(swatch.dataset.coverageMode);
    }
    render(modes);
  }

  async function download() {
    const controller = new AbortController();
    pending = controller;
    const requestSignal = AbortSignal.any([signal, controller.signal]);
    report('pending', '3D 자료 범위를 불러오는 중');
    try {
      const manifest = getManifest() ?? (await fetchPage(base, 'manifest.json', requestSignal, 256 * 1024)).value;
      requestSignal.throwIfAborted();
      if (manifest?.datasetId !== dataset || manifest.coverageError) {
        throw new Error('자료 범위 목록을 검증할 수 없습니다.');
      }
      if (!manifest.coverage) {
        report('unavailable', '이 데이터 버전에는 3D 범위 목록이 없습니다.');
        return;
      }
      const bytes = await fetchCompressed(base, manifest.coverage, requestSignal);
      const raw = await decodePayload(bytes, manifest.coverage, requestSignal);
      requestSignal.throwIfAborted();
      index = createCoverageIndex(JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(raw)), dataset);
      refresh();
    } catch (error) {
      if (requestSignal.aborted) return;
      const network = error instanceof DatasetRequestError || error?.name === 'TimeoutError';
      report(network ? 'network-error' : 'invalid', network
        ? '3D 자료 범위를 불러오지 못했습니다.'
        : '3D 자료 범위 목록을 검증하지 못했습니다.');
    } finally {
      if (pending === controller) pending = null;
    }
  }

  function toggle() {
    if (selection().length === 0) {
      pending?.abort();
      pending = null;
      report('off', '');
      if (index) render([]);
    } else if (index) refresh();
    else if (!pending && state === 'off') void download();
  }

  controls.addEventListener('change', toggle, {signal});
  retry.addEventListener('click', () => {if (!pending && selection().length) void download();}, {signal});
  map.on('moveend', refresh);
  map.on('style.load', refresh);
  signal.addEventListener('abort', () => {
    map.off('moveend', refresh);
    map.off('style.load', refresh);
  }, {once: true});
  toggle();
}

import {MIB, datasetUrl, fetchPageBytes, verifyPageBytes} from './resources.js?v=stream-validation';

const encoding = new TextDecoder('utf-8', {fatal: true});
const networkPath = /^\.\.\/(data\/metro\/[A-Za-z0-9_-]+)\/network\.geojson$/u;
const colorPattern = /^#[0-9a-f]{6}$/iu;

function coordinate(value) {
  return Array.isArray(value) && value.length === 2 && value.every(Number.isFinite) &&
    Math.abs(value[0]) <= 180 && Math.abs(value[1]) <= 90;
}

function featureCollection(features) {
  return {type: 'FeatureCollection', features};
}

function text(value) {
  return typeof value === 'string' && value.length <= 180 ? value.trim() : '';
}

function routeDetails(raw) {
  const id = text(raw?.id), name = text(raw?.name), color = raw?.color;
  if (!id || !name || typeof color !== 'string' || !colorPattern.test(color)) throw new Error('도시철도 호선 정보가 유효하지 않습니다.');
  const network = text(raw.network), mode = text(raw.mode);
  return {id, name, color, ...(network && {network}), ...(mode && {mode})};
}

function trackDirections(features) {
  const endpoints = new Map();
  const adjacent = new Map();
  const directions = new Map();
  for (const [{geometry}, routes] of features) {
    if (geometry.type !== 'LineString' || routes.length < 2) continue;
    adjacent.set(geometry, []);
    const routeIds = routes.map(route => route.id);
    for (const [end, position] of [geometry.coordinates[0], geometry.coordinates.at(-1)].entries()) {
      const key = JSON.stringify([routeIds, position]);
      if (!endpoints.has(key)) endpoints.set(key, []);
      endpoints.get(key).push([geometry, end]);
    }
  }
  for (const ends of endpoints.values()) {
    if (ends.length !== 2) continue;
    const [[a, aEnd], [b, bEnd]] = ends;
    if (a === b) continue;
    const sign = aEnd === bEnd ? -1 : 1;
    adjacent.get(a).push([b, sign]);
    adjacent.get(b).push([a, sign]);
  }
  for (const start of adjacent.keys()) {
    if (directions.has(start)) continue;
    directions.set(start, 1);
    const pending = [start];
    while (pending.length) {
      const current = pending.pop();
      for (const [next, sign] of adjacent.get(current)) {
        if (directions.has(next)) continue;
        directions.set(next, directions.get(current) * sign);
        pending.push(next);
      }
    }
  }
  return directions;
}

export function buildMetroNetwork(raw) {
  if (raw?.type !== 'FeatureCollection' || !Array.isArray(raw.features) || raw.features.length > 20_000) {
    throw new Error('도시철도 자료 형식이 유효하지 않습니다.');
  }
  const catalog = new Map();
  const features = [];
  for (const feature of raw.features) {
    const {geometry, properties} = feature ?? {};
    const point = geometry?.type === 'Point';
    const validGeometry = point ? coordinate(geometry.coordinates) : geometry?.type === 'LineString' &&
      Array.isArray(geometry.coordinates) && geometry.coordinates.length >= 2 && geometry.coordinates.every(coordinate);
    if (feature?.type !== 'Feature' || !validGeometry || !Array.isArray(properties?.routes) ||
        properties.routes.length < 1 || properties.routes.length > 64) throw new Error('도시철도 형상 또는 노선이 유효하지 않습니다.');
    const routes = properties.routes.map(routeDetails).sort((a, b) => a.id === b.id ? 0 : a.id < b.id ? -1 : 1);
    if (new Set(routes.map(route => route.id)).size !== routes.length) throw new Error('도시철도 호선이 중복되었습니다.');
    for (const route of routes) {
      const region = route.id.includes(':') ? route.id.split(':', 1)[0] : '기타';
      const item = {...route, network: route.network || region};
      const previous = catalog.get(route.id);
      if (previous && ['name', 'color', 'network', 'mode'].some(key => previous[key] !== item[key])) {
        throw new Error('도시철도 호선 정보가 일치하지 않습니다.');
      }
      catalog.set(route.id, item);
    }
    let station;
    if (point) {
      const kind = properties.osm_type ?? 'node';
      const id = properties.osm_id;
      if (!['node', 'way', 'relation'].includes(kind) || !Number.isSafeInteger(id) || id < 1) {
        throw new Error('도시철도 역 식별자가 유효하지 않습니다.');
      }
      const name = text(properties.name);
      station = {stationId: `${kind}/${id}`, name: kind === 'way' && /^\d+$/u.test(name) ? '' : name,
        network: text(properties.network), mode: text(properties.mode), transfer: routes.length > 1};
    }
    features.push([{geometry, station}, routes]);
  }
  const stations = features.flatMap(([{geometry, station}, routes]) => {
    if (!station?.name) return [];
    const [lng, lat] = geometry.coordinates;
    const networks = new Set(routes.map(route => catalog.get(route.id).network));
    const detail = [...networks, ...routes.map(route => route.name)].join(' · ');
    return [{type: 'station', id: station.stationId, name: station.name, lng, lat, detail}];
  });
  let complete;
  function display(selected) {
    const all = selected.size === catalog.size && [...selected].every(id => catalog.has(id));
    if (all && complete) return complete;
    const visible = all ? features : features.flatMap(([feature, routes]) => {
      const members = routes.filter(route => selected.has(route.id));
      return members.length ? [[feature, members]] : [];
    });
    const directions = trackDirections(visible);
    const data = featureCollection(visible.flatMap(([{geometry, station}, routes]) => {
      if (station) return [{type: 'Feature', geometry, properties: {...station, routes,
        color: routes.length === 1 ? routes[0].color : '#344556'}}];
      const direction = directions.get(geometry) ?? 1;
      return routes.map((route, index) => ({type: 'Feature', geometry, properties: {
        name: route.name, routeId: route.id, color: route.color, offset: (index - (routes.length - 1) / 2) * direction}}));
    }));
    if (all) complete = data;
    return data;
  }
  return {routes: [...catalog.values()], stations, display};
}

// A cancelled search releases its wait without cancelling the shared map download.
function waitForNetwork(pending, signal) {
  if (!signal) return pending;
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const cancel = () => reject(signal.reason);
    signal.addEventListener('abort', cancel, {once: true});
    pending.then(resolve, reject).finally(() => signal.removeEventListener('abort', cancel));
  });
}

export function createMetroNetworkLoader(base, descriptor, signal) {
  const {path, byteLength, sha256, licensePath} = descriptor;
  const match = typeof path === 'string' && path.match(networkPath);
  if (!match || !Number.isSafeInteger(byteLength) || byteLength < 1 || byteLength > 4 * MIB ||
      typeof sha256 !== 'string' || !/^[0-9a-f]{64}$/u.test(sha256) ||
      licensePath != null && licensePath !== `../${match[1]}/DATA-LICENSE.txt`) {
    throw new Error('도시철도 배포 목록이 유효하지 않습니다.');
  }
  const rawPath = path.slice(3);
  let pending;
  let failed = false;
  function load() {
    return pending ??= (async () => {
      const bytes = await fetchPageBytes(base, rawPath, signal, byteLength);
      await verifyPageBytes(bytes, byteLength, sha256, signal);
      return buildMetroNetwork(JSON.parse(encoding.decode(bytes)));
    })().catch(error => {failed = true; throw error;});
  }
  return {
    load,
    retry() {
      if (failed) {pending = null; failed = false;}
      return load();
    },
    async stationRecords(searchSignal) {
      searchSignal?.throwIfAborted();
      return (await waitForNetwork(load(), searchSignal)).stations;
    },
    networkHref: datasetUrl(base, rawPath),
    licenseHref: licensePath ? datasetUrl(base, licensePath.slice(3)) : null
  };
}

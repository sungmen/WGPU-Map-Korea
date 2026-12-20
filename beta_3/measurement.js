import {createTerrainProfileSampler,MAX_PROFILE_SAMPLES} from './measurement-ground.js?v=urban-terrain';
import {inMapBounds} from './map-view-link.js';

const MAX_WAYPOINTS = 24;
const EARTH_RADIUS_METRES = 6_371_008.8;
const MIN_PROFILE_STEP_METRES = 30;
const degreesToRadians = Math.PI / 180;
const metres = new Intl.NumberFormat('ko-KR', {maximumFractionDigits: 1});
const kilometres = new Intl.NumberFormat('ko-KR', {maximumFractionDigits: 2});
const SVG = 'http://www.w3.org/2000/svg';

export function horizontalDistance(a, b) {
  const halfLatitude = (b.lat - a.lat) * degreesToRadians / 2;
  const halfLongitude = (b.lng - a.lng) * degreesToRadians / 2;
  const h = Math.sin(halfLatitude) ** 2 + Math.cos(a.lat * degreesToRadians) *
    Math.cos(b.lat * degreesToRadians) * Math.sin(halfLongitude) ** 2;
  return 2 * EARTH_RADIUS_METRES * Math.asin(Math.sqrt(Math.min(1, h)));
}

function interpolate(a, b, fraction) {
  // In Mercator, the rendered route is a straight line between its waypoints.
  const mercatorY = latitude => Math.asinh(Math.tan(latitude * degreesToRadians));
  const start = mercatorY(a.lat);
  const end = mercatorY(b.lat);
  return {lng: a.lng + (b.lng - a.lng) * fraction,
    lat: Math.atan(Math.sinh(start + (end - start) * fraction)) / degreesToRadians};
}

export function measurementPath(waypoints) {
  if (waypoints.length < 2) return {distance: 0, samples: []};
  const lengths = waypoints.slice(1).map((point, i) => horizontalDistance(waypoints[i], point));
  const distance = lengths.reduce((total, current) => total + current, 0);
  const step = Math.max(MIN_PROFILE_STEP_METRES, distance / (MAX_PROFILE_SAMPLES - waypoints.length));
  const samples = [{...waypoints[0], distance: 0}];
  let offset = 0;
  for (const [i, length] of lengths.entries()) {
    const count = Math.max(1, Math.ceil(length / step));
    const a = waypoints[i], b = waypoints[i + 1];
    for (let j = 1; j <= count; j++) {
      const fraction = j / count;
      const point = j === count ? b : interpolate(a, b, fraction);
      const along = j === count ? length : horizontalDistance(a, point);
      samples.push({...point, distance: offset + Math.min(along, length)});
    }
    offset += length;
  }
  return {distance, samples};
}

export function profileGeometry(points, heights, distance) {
  const valid = heights.filter(Number.isFinite);
  if (valid.length === 0) return null;
  const minimum = Math.min(...valid), maximum = Math.max(...valid);
  const flat = maximum === minimum;
  const segments = [];
  let segment = [];
  for (const [index, height] of heights.entries()) {
    if (!Number.isFinite(height)) {
      if (segment.length) segments.push(segment);
      segment = [];
      continue;
    }
    const x = 33 + 239 * (distance ? points[index].distance / distance : 0);
    const y = flat ? 43 : 76 - 65 * (height - minimum) / (maximum - minimum);
    segment.push([x.toFixed(1), y.toFixed(1)]);
  }
  if (segment.length) segments.push(segment);
  return {minimum, maximum, segments};
}

function distanceText(distance) {
  return distance >= 1_000 ? kilometres.format(distance / 1_000) + ' km' : metres.format(distance) + ' m';
}

function heightText(height) {
  return metres.format(Math.abs(height) < .05 ? 0 : height) + ' m';
}

export function projectMeasurementRoute(waypoints, samples, project) {
  const toScreen = ({lng, lat}) => project([lng, lat]);
  const valid = point => Number.isFinite(point?.x) && Number.isFinite(point?.y);
  const markers = waypoints.map(toScreen);
  const segments = samples.length ? samples.map(toScreen) : markers;
  let joined = false;
  const commands = [];
  for (const point of segments) {
    if (!valid(point)) {
      joined = false;
      continue;
    }
    commands.push(`${joined ? 'L' : 'M'}${point.x},${point.y}`);
    joined = true;
  }
  return {path: commands.join(''), markers: markers.filter(valid)};
}

export function connectMeasurement({map, panel, toggle, crosshair, route, getManifest, getModule,
  base, dataset, signal, onStart, onExit}) {
  const doc = panel.ownerDocument;
  const find = id => panel.querySelector('#measure-' + id);
  const center = find('center'), undo = find('undo'), reset = find('reset'), close = find('exit');
  const retry = find('retry'), help = find('help'), distance = find('distance');
  const delta = find('elevation-difference'), profile = find('profile'), status = find('profile-status');
  const summary = find('profile-summary'), sampleTable = find('sample-table'), rows = find('samples');
  const line = find('profile-line'), dots = find('profile-dots'), high = find('high'), low = find('low');
  const end = find('profile-end');
  const routePaths = route.querySelectorAll('path');
  const routeMarkers = route.querySelector('g');
  let active = false;
  let pending = null;
  let sampler;
  let routeSamples = [];
  const waypoints = [];
  const listen = (target, type, handler) => target.addEventListener(type, handler, {signal});

  function replaceProfile(nextState, text) {
    profile.dataset.state = nextState;
    profile.toggleAttribute('hidden', true);
    sampleTable.hidden = true;
    retry.hidden = nextState !== 'error' && nextState !== 'partial-error';
    status.textContent = text;
    delta.textContent = '—';
  }

  function showProfile(path, terrain) {
    const heights = terrain.map(sample => sample.height);
    const start = heights[0], finish = heights.at(-1);
    const geometry = profileGeometry(path.samples, heights, path.distance);
    const failed = terrain.filter(sample => sample.state === 'error').length;
    const limited = terrain.some(sample => sample.state === 'limited');
    const validCount = heights.filter(Number.isFinite).length;
    if (!geometry) {
      replaceProfile(failed ? 'error' : limited ? 'limited' : 'missing', failed
        ? '고도 자료를 불러오지 못했습니다.'
        : limited ? '샘플 제한에 도달했습니다. 더 짧은 경로를 선택하세요.' : '경로에 유효한 고도 자료가 없습니다.');
      return;
    }
    const {minimum, maximum, segments} = geometry;
    replaceProfile(failed ? 'partial-error' : limited ? 'limited' : validCount < heights.length ? 'partial' : 'ready',
      failed ? `일부 고도를 불러오지 못했습니다. 유효 표본 ${validCount}/${heights.length}` :
      limited ? `샘플 제한 · 유효 표본 ${validCount}/${heights.length}` :
      `유효 표본 ${validCount}/${heights.length}`);
    if (Number.isFinite(start) && Number.isFinite(finish)) {
      const difference = finish - start;
      delta.textContent = (difference >= .05 ? '+' : '') + heightText(difference);
    }
    profile.toggleAttribute('hidden', false);
    sampleTable.hidden = false;
    high.textContent = heightText(maximum);
    low.textContent = heightText(minimum);
    end.textContent = distanceText(path.distance);
    summary.textContent = `수평 거리 ${distanceText(path.distance)}, 최저 ${heightText(minimum)}, 최고 ${heightText(maximum)}. ` +
      `유효 표본 ${validCount}/${heights.length}. 자료가 없는 구간은 비워 두었습니다.`;
    line.setAttribute('d', segments.map(segment => 'M' + segment.map(point => point.join(',')).join('L')).join(''));
    dots.replaceChildren(...segments.filter(segment => segment.length === 1).map(([[x, y]]) => {
      const dot = doc.createElementNS(SVG, 'circle');
      dot.setAttribute('cx', x);
      dot.setAttribute('cy', y);
      dot.setAttribute('r', '2');
      return dot;
    }));
    const sampleRows = doc.createDocumentFragment();
    for (const [index, sample] of terrain.entries()) {
      const row = doc.createElement('tr');
      const value = Number.isFinite(sample.height) ? heightText(sample.height) :
        sample.state === 'error' ? '로드 실패' : sample.state === 'limited' ? '표본 제한' : '자료 없음';
      for (const text of [distanceText(path.samples[index].distance), value, sample.level ? 'z' + sample.level : '—']) {
        const cell = doc.createElement('td');
        cell.textContent = text;
        row.append(cell);
      }
      sampleRows.append(row);
    }
    rows.replaceChildren(sampleRows);
  }

  function redraw() {
    if (!active || !waypoints.length) return;
    // The native terrain may change the projection of interior points as well as the endpoints.
    const points = projectMeasurementRoute(waypoints, map.getTerrain() ? routeSamples : [], point => map.project(point));
    for (const element of routePaths) element.setAttribute('d', points.path);
    while (routeMarkers.children.length > points.markers.length) routeMarkers.lastElementChild.remove();
    for (const [i, {x, y}] of points.markers.entries()) {
      let marker = routeMarkers.children[i];
      if (!marker) {
        marker = doc.createElementNS(SVG, 'circle');
        marker.setAttribute('r', '5');
        routeMarkers.append(marker);
      }
      marker.setAttribute('cx', x);
      marker.setAttribute('cy', y);
    }
  }

  function refreshTerrain({sourceId}) {
    const terrain = map.getTerrain();
    if (terrain && sourceId === terrain.source) redraw();
  }

  function update() {
    pending?.abort();
    pending = null;
    const path = measurementPath(waypoints);
    routeSamples = path.samples;
    route.toggleAttribute('hidden', !waypoints.length);
    redraw();
    undo.disabled = reset.disabled = waypoints.length === 0;
    center.disabled = waypoints.length >= MAX_WAYPOINTS;
    help.textContent = waypoints.length >= MAX_WAYPOINTS ? '지점 한도에 도달했습니다. 마지막 지점을 지울 수 있습니다.' :
      waypoints.length === 0 ? '지도 또는 중심점 추가로 측정을 시작하세요.' :
      waypoints.length === 1 ? '두 번째 지점을 추가하세요.' : `지점 ${waypoints.length}개`;
    distance.textContent = path.samples.length ? distanceText(path.distance) : '—';
    if (!path.samples.length) {
      replaceProfile('idle', '');
      return;
    }

    const controller = new AbortController();
    pending = controller;
    const requestSignal = AbortSignal.any([signal, controller.signal]);
    replaceProfile('pending', '고도 단면을 불러오는 중');
    sampler ??= createTerrainProfileSampler({base, dataset, getManifest, getModule});
    void sampler(path.samples, requestSignal).then(terrain => {
      if (!requestSignal.aborted && pending === controller) showProfile(path, terrain);
    }).catch(() => {
      if (!requestSignal.aborted && pending === controller) replaceProfile('error', '고도 자료를 불러오지 못했습니다.');
    }).finally(() => {
      if (pending === controller) pending = null;
    });
  }

  function addPoint({lng, lat}) {
    if (!active || waypoints.length >= MAX_WAYPOINTS || !inMapBounds(lng, lat)) return;
    waypoints.push({lng, lat});
    update();
  }

  function exit(focus = false) {
    if (!active) return;
    active = false;
    waypoints.length = 0;
    panel.hidden = crosshair.hidden = true;
    toggle.setAttribute('aria-pressed', 'false');
    onExit();
    update();
    if (focus) toggle.focus({preventScroll: true});
  }

  listen(toggle, 'click', () => {
    if (active) {
      exit(true);
      return;
    }
    active = true;
    onStart(event => addPoint(event.lngLat));
    panel.hidden = crosshair.hidden = false;
    toggle.setAttribute('aria-pressed', 'true');
    update();
    center.focus({preventScroll: true});
  });
  listen(center, 'click', () => addPoint(map.getCenter()));
  listen(undo, 'click', () => {waypoints.pop();update();});
  listen(reset, 'click', () => {waypoints.length = 0;update();});
  listen(close, 'click', () => exit(true));
  listen(retry, 'click', update);
  const redrawEvents = ['move', 'resize', 'style.load', 'terrain'];
  for (const event of redrawEvents) map.on(event, redraw);
  map.on('sourcedata', refreshTerrain);
  signal.addEventListener('abort', () => {
    pending?.abort();
    for (const event of redrawEvents) map.off(event, redraw);
    map.off('sourcedata', refreshTerrain);
  }, {once: true});
  return {get active() {return active;}, exit};
}

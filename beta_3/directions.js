import {inMapBounds} from './map-view-link.js';

const MAX_RESPONSE = 1024 * 1024;
const SVG = 'http://www.w3.org/2000/svg';
const invalidRoute = '길찾기 서버에서 유효한 경로를 받지 못했습니다.';

export function routingBase(value, origin) {
  const url = new URL(value, origin);
  const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname);
  if ((url.protocol !== 'https:' && !(local && url.protocol === 'http:')) ||
      url.username || url.password || url.search || url.hash) throw new Error('길찾기 서버 주소가 유효하지 않습니다.');
  if (!url.pathname.endsWith('/')) url.pathname += '/';
  return url;
}

export async function requestDrivingRoute(base, start, end, signal, fetcher = fetch) {
  if (![start, end].every(point => point && inMapBounds(point.lng, point.lat))) {
    throw new Error('지도 범위 안의 출발지와 도착지를 선택하세요.');
  }
  const point = ({lng, lat}) => `${lng.toFixed(6)},${lat.toFixed(6)}`;
  const url = new URL(`route/v1/driving/${point(start)};${point(end)}`, base);
  url.search = 'overview=simplified&geometries=geojson&steps=false&radiuses=150;150';
  const response = await fetcher(url.href, {signal, credentials: 'omit', cache: 'no-store', redirect: 'error'});
  if (!response.body) throw new Error('길찾기 응답을 받지 못했습니다.');
  let size = 0;
  const limited = response.body.pipeThrough(new TransformStream({
    transform(chunk, output) {
      size += chunk.byteLength;
      if (size > MAX_RESPONSE) throw new Error('길찾기 응답이 너무 큽니다.');
      output.enqueue(chunk);
    }
  }), {signal});
  let result;
  try {result = await new Response(limited).json();}
  catch(error) {
    signal?.throwIfAborted();
    if (error instanceof SyntaxError) throw new Error(invalidRoute, {cause: error});
    throw error;
  }
  if (!result || typeof result !== 'object') throw new Error(invalidRoute);
  if (result.code === 'NoSegment') throw new Error('선택한 지점 근처에 자동차 도로가 없습니다.');
  if (result.code === 'NoRoute') throw new Error('두 지점을 잇는 자동차 경로가 없습니다.');
  const route = result.routes?.[0];
  const coordinates = route?.geometry?.coordinates;
  if (!response.ok || result.code !== 'Ok' || !Number.isFinite(route?.distance) || route.distance < 0 ||
      !Number.isFinite(route?.duration) || route.duration < 0 || route.geometry?.type !== 'LineString' ||
      !Array.isArray(coordinates) || coordinates.length < 2 || coordinates.length > 20_000 ||
      coordinates.some(point => !Array.isArray(point) || point.length !== 2 || !point.every(Number.isFinite) ||
        Math.abs(point[0]) > 180 || Math.abs(point[1]) > 90)) {
    throw new Error(invalidRoute);
  }
  return {coordinates, metres: route.distance, seconds: route.duration};
}

const km = new Intl.NumberFormat('ko-KR', {maximumFractionDigits: 1});
const metres = new Intl.NumberFormat('ko-KR', {maximumFractionDigits: 0});
const endpoints = ['start', 'end'];
const labels = {start: '출발지', end: '도착지'};

export function connectDirections({map, panel, toggle, shape, base, signal, getPin, onPickMode, reduced}) {
  const doc = panel.ownerDocument;
  const find = id => panel.querySelector('#route-' + id);
  const outputs = Object.fromEntries(endpoints.map(key => [key, find(key)]));
  const picker = find('pick-actions'), fromCenter = find('center'), fromPin = find('pin');
  const calculate = find('calculate'), clear = find('clear'), status = find('status');
  const paths = shape.querySelectorAll('path');
  const markers = shape.querySelector('g');
  const points = {start: null, end: null};
  let picking = null, pending = null, route = null, frame = 0;
  const listen = (target, event, callback) => target.addEventListener(event, callback, {signal});
  const renderMarkers = Object.fromEntries(endpoints.map(key => {
    const marker = doc.createElementNS(SVG, 'circle');
    marker.classList.add('route-map-' + key);
    marker.setAttribute('r', '6');
    markers.append(marker);
    return [key, marker];
  }));

  function draw() {
    frame = 0;
    shape.toggleAttribute('hidden', !points.start && !points.end);
    const line = route ? route.coordinates.map(([lng, lat]) => map.project([lng, lat]))
      .map(({x, y}, i) => `${i ? 'L' : 'M'}${x.toFixed(1)},${y.toFixed(1)}`).join('') : '';
    for (const element of paths) element.setAttribute('d', line);
    for (const key of endpoints) {
      const marker = renderMarkers[key];
      const point = points[key];
      marker.toggleAttribute('hidden', !point);
      if (point) {
        const roadPoint = key === 'start' ? route?.coordinates[0] : route?.coordinates.at(-1);
        const {x, y} = map.project(roadPoint ?? [point.lng, point.lat]);
        marker.setAttribute('cx', x);
        marker.setAttribute('cy', y);
      }
    }
  }
  function redraw() {
    if (!frame && (points.start || points.end)) frame = requestAnimationFrame(draw);
  }
  function routeSummary() {
    const distance = route.metres < 1000 ? metres.format(route.metres) + ' m' : km.format(route.metres / 1000) + ' km';
    const time = route.seconds < 60 ? Math.round(route.seconds) + '초' : Math.round(route.seconds / 60) + '분';
    return `${distance} · 약 ${time}`;
  }
  function sync() {
    picker.hidden = !picking;
    fromPin.disabled = !getPin();
    calculate.disabled = !points.start || !points.end || !!pending;
    clear.disabled = !points.start && !points.end;
    for (const key of endpoints) {
      panel.querySelector(`[data-route-pick="${key}"]`).setAttribute('aria-pressed', String(picking === key));
      const point = points[key];
      outputs[key].textContent = point ? point.name ?? `${point.lat.toFixed(5)}, ${point.lng.toFixed(5)}` : '선택 전';
    }
  }
  function cancelPick() {
    if (!picking) return;
    picking = null;
    onPickMode(null);
    sync();
    status.textContent = route ? routeSummary() : pending ? '자동차 경로를 찾는 중' : '';
  }
  function cancelRequest() {
    const controller = pending;
    pending = null;
    controller?.abort();
    return Boolean(controller);
  }
  function setPoint(point) {
    if (!picking || !point || !inMapBounds(point.lng, point.lat)) return;
    points[picking] = {lng: point.lng, lat: point.lat, name: point.name};
    cancelPick();
    cancelRequest();
    route = null;
    status.textContent = '';
    sync(); draw();
  }
  for (const button of panel.querySelectorAll('[data-route-pick]')) {
    listen(button, 'click', () => {
      if (picking === button.dataset.routePick) {cancelPick(); return;}
      cancelRequest();
      picking = button.dataset.routePick;
      onPickMode(event => setPoint(event.lngLat));
      sync();
      status.textContent = `${labels[picking]} 위치를 지도에서 선택하세요.`;
    });
  }
  listen(fromCenter, 'click', () => setPoint(map.getCenter()));
  listen(fromPin, 'click', () => setPoint(getPin()));
  listen(clear, 'click', () => {
    cancelPick();
    cancelRequest();
    route = null;
    points.start = points.end = null;
    status.textContent = '';
    sync(); draw();
  });
  listen(calculate, 'click', async () => {
    if (pending || !points.start || !points.end) return;
    cancelPick();
    const controller = new AbortController();
    pending = controller; route = null;
    sync(); draw();
    status.textContent = '자동차 경로를 찾는 중';
    try {
      const next = await requestDrivingRoute(base, points.start, points.end,
        AbortSignal.any([signal, controller.signal, AbortSignal.timeout(10_000)]));
      if (pending !== controller || signal.aborted) return;
      route = next;
      status.textContent = routeSummary();
      const bounds = route.coordinates.reduce(([west, south, east, north], [lng, lat]) =>
        [Math.min(west, lng), Math.min(south, lat), Math.max(east, lng), Math.max(north, lat)],
      [Infinity, Infinity, -Infinity, -Infinity]);
      map.fitBounds(bounds, {padding: 64, maxZoom: 16, pitch: map.getPitch(), bearing: map.getBearing(), duration: reduced ? 0 : 520});
      draw();
    } catch (error) {
      if (pending === controller && !signal.aborted) {
        status.textContent = error?.name === 'TimeoutError' ? '길찾기 시간이 초과됐습니다. 다시 시도해 주세요.'
          : error instanceof TypeError ? '길찾기 서버에 연결할 수 없습니다.' : error.message;
      }
    } finally {
      if (pending === controller) {pending = null; sync();}
    }
  });
  listen(panel, 'beforetoggle', event => {
    if (event.newState === 'closed') {
      cancelPick();
      if (cancelRequest()) {
        status.textContent = '';
        sync();
      }
    } else sync();
    toggle.setAttribute('aria-expanded', String(event.newState === 'open'));
  });
  listen(find('close'), 'click', () => toggle.focus({preventScroll: true}));
  const redrawEvents = ['move', 'resize', 'terrain'];
  for (const event of redrawEvents) map.on(event, redraw);
  const terrainChanged = ({sourceId}) => {if (sourceId === map.getTerrain()?.source) redraw();};
  map.on('sourcedata', terrainChanged);
  signal.addEventListener('abort', () => {
    for (const event of redrawEvents) map.off(event, redraw);
    map.off('sourcedata', terrainChanged);
    if (frame) cancelAnimationFrame(frame);
    cancelRequest();
  }, {once: true});
  toggle.hidden = false;
  sync();
  return {
    cancelPick, pinChanged: sync, get picking() {return picking !== null;},
    close({restoreFocus = true} = {}) {
      if (!panel.matches(':popover-open')) return false;
      panel.hidePopover();
      if (restoreFocus) toggle.focus({preventScroll:true});
      return true;
    },
  };
}

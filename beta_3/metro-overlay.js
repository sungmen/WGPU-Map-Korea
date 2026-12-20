import {createDetailList, osmElementHref} from './feature-details.js?v=registered-height';

const source = 'local-national-metro';
const railLayers = ['metro-outline', 'metro-line', 'metro-station'];
const emptyRail = {type: 'FeatureCollection', features: []};
const regions = ['수도권 전철', '부산 도시철도', '대구 도시철도', '대전 도시철도', '광주 도시철도'];
const routeOrder = new Intl.Collator('ko', {numeric: true});
const stationLabelZoom = 13;
const stationLabelHeight = 20;
const stationMarkGap = 13;
const railPaint = {
  'line-color': ['get', 'color'],
  'line-opacity': 0.96,
  'line-width': ['interpolate', ['linear'], ['zoom'], 7, 1.35, 12, 2.5, 15, 3.9, 19, 4.5],
  'line-offset': ['interpolate', ['linear'], ['zoom'], 7, ['*', ['get', 'offset'], 2], 15, ['*', ['get', 'offset'], 5]]
};

function initialRoutes(routes, params) {
  const requested = params.getAll('route');
  if (requested.length) return new Set(routes.filter(route => requested.includes(route.id)).map(route => route.id));
  const legacyRoute = '수도권 전철:' + params.get('line');
  return new Set(routes.some(route => route.id === legacyRoute) ? [legacyRoute] : routes.map(route => route.id));
}

function makeButton(label, className) {
  const button = document.createElement('button');
  button.type = 'button';
  button.textContent = label;
  if (className) button.className = className;
  return button;
}

function makeLineChoice(route, onToggle, onOnly) {
  const row = document.createElement('div');
  row.className = 'metro-line-row';
  const choice = makeButton('', 'metro-line-choice');
  choice.dataset.route = route.id;
  const swatch = document.createElement('span');
  swatch.className = 'metro-line-swatch';
  swatch.style.setProperty('--line-color', route.color);
  swatch.setAttribute('aria-hidden', 'true');
  const name = document.createElement('span');
  name.className = 'metro-line-name';
  name.textContent = route.name;
  const mark = document.createElement('span');
  mark.className = 'metro-line-mark';
  mark.setAttribute('aria-hidden', 'true');
  choice.append(swatch, name, mark);
  const only = makeButton('단독', 'metro-line-only');
  only.setAttribute('aria-label', route.name + '만 보기');
  choice.addEventListener('click', () => onToggle(route.id));
  only.addEventListener('click', () => onOnly(route.id));
  row.append(choice, only);
  return {row, choice, only};
}

function updateRouteLegend(legend, routes, allSelected) {
  legend.hidden = routes.length === 0;
  if (routes.length > 3) {
    const count = document.createElement('li');
    count.className = 'metro-legend-count';
    count.textContent = allSelected ? '전체 호선' : `${routes.length}개 호선`;
    legend.replaceChildren(count);
    return;
  }
  legend.replaceChildren(...routes.map(route => {
    const item = document.createElement('li');
    item.className = 'metro-legend-item';
    item.title = route.name;
    const swatch = document.createElement('span');
    swatch.className = 'metro-legend-swatch';
    swatch.style.setProperty('--line-color', route.color);
    swatch.setAttribute('aria-hidden', 'true');
    item.append(swatch, route.name.replace(/^서울 지하철 /, ''));
    return item;
  }));
}

function connectRoutePicker(picker, routes, params, onChange) {
  const count = picker.querySelector('#metro-picker-count');
  const legend = picker.ownerDocument.querySelector('#metro-legend');
  const all = picker.querySelector('#metro-select-all');
  const none = picker.querySelector('#metro-clear');
  const groups = picker.querySelector('#metro-lines');
  const regionControls = picker.querySelector('#metro-regions');
  const lines = new Map(), sections = new Map(), regionButtons = new Map(), routesByRegion = new Map();
  let selected = initialRoutes(routes, params);

  function update() {
    const visible = routes.filter(route => selected.has(route.id));
    const single = visible.length === 1 ? visible[0] : null;
    const allSelected = selected.size === routes.length;
    count.textContent = `${allSelected ? '전체 ' : ''}${selected.size}개 호선 표시 중`;
    updateRouteLegend(legend, visible, allSelected);
    all.disabled = allSelected;
    none.disabled = selected.size === 0;
    for (const [id, {choice, only}] of lines) {
      choice.setAttribute('aria-pressed', String(selected.has(id)));
      only.setAttribute('aria-current', String(single?.id === id));
    }
  }

  function change(next) {
    selected = next;
    const url = new URL(location.href);
    url.searchParams.delete('line');
    url.searchParams.delete('route');
    if (selected.size === 0) url.searchParams.set('route', '');
    else if (selected.size !== routes.length) {
      for (const route of routes) if (selected.has(route.id)) url.searchParams.append('route', route.id);
    }
    history.replaceState(history.state, '', url);
    update();
    onChange(selected);
  }

  function toggle(id) {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    change(next);
  }

  function selectRegion(region) {
    for (const [key, button] of regionButtons) button.setAttribute('aria-pressed', String(key === region));
    for (const [key, section] of sections) section.hidden = region !== '' && region !== key;
    groups.scrollTop = 0;
  }

  for (const route of routes) {
    if (!routesByRegion.has(route.network)) routesByRegion.set(route.network, []);
    routesByRegion.get(route.network).push(route);
  }
  const orderedRegions = [...routesByRegion.keys()].sort((a, b) =>
    (regions.includes(a) ? regions.indexOf(a) : regions.length) -
    (regions.includes(b) ? regions.indexOf(b) : regions.length) || routeOrder.compare(a, b));
  for (const region of ['', ...orderedRegions]) {
    const button = makeButton(region ? region.replace(/ (도시철도|전철)$/, '') : '전체');
    button.addEventListener('click', () => selectRegion(region));
    regionButtons.set(region, button);
    regionControls.append(button);
    if (!region) continue;

    const section = document.createElement('section');
    section.className = 'metro-line-group';
    const title = document.createElement('h3');
    title.textContent = region;
    const grid = document.createElement('div');
    grid.className = 'metro-line-grid';
    const regionalRoutes = routesByRegion.get(region).sort((a, b) => routeOrder.compare(a.id, b.id));
    for (const route of regionalRoutes) {
      const line = makeLineChoice(route, toggle, id => change(new Set([id])));
      lines.set(route.id, line);
      grid.append(line.row);
    }
    section.append(title, grid);
    sections.set(region, section);
    groups.append(section);
  }
  selectRegion('');
  all.addEventListener('click', () => change(new Set(routes.map(route => route.id))));
  none.addEventListener('click', () => change(new Set()));
  update();
  return () => selected;
}

function stationLabelBounds(x, y, width, height) {
  return {left: x, top: y, right: x + width, bottom: y + height};
}

function nearby(a, b) {
  const gap = 4;
  return a.left < b.right + gap && a.right > b.left - gap &&
    a.top < b.bottom + gap && a.bottom > b.top - gap;
}

function createStationLabels(map) {
  const container = map.getContainer();
  const doc = container.ownerDocument;
  const layer = doc.createElement('div');
  layer.id = 'metro-station-labels';
  layer.className = 'metro-station-labels';
  layer.setAttribute('aria-hidden', 'true');
  container.append(layer);

  const size = doc.createElement('canvas').getContext('2d');
  const font = getComputedStyle(layer);
  size.font = `${font.fontWeight} ${font.fontSize} ${font.fontFamily}`;
  const nameWidths = new Map();
  const controls = [...doc.querySelectorAll('.map-tools, .source-note, .maplibregl-ctrl-scale, .maplibregl-ctrl-attrib, ' +
    '#selection, #message, #metro-legend, #coverage-legend, #measure-panel, #region-picker, #layer-controls, #share-panel, #metro-picker')];
  const observed = new ResizeObserver(schedule);
  controls.forEach(element => observed.observe(element));
  let stations = [];
  let placed = [];
  let frame = 0;

  function clear() {
    cancelAnimationFrame(frame);
    frame = 0;
    placed = [];
    layer.replaceChildren();
  }

  function draw() {
    frame = 0;
    if (map.isMoving() || map.getZoom() < stationLabelZoom || !stations.length) return;
    const {left, top, width, height} = container.getBoundingClientRect();
    const compact = width <= 700;
    const limit = compact ? 10 : 22;
    const viewportGap = compact ? 8 : 12;
    const geographicBounds = map.getBounds();
    const visible = [];
    for (const station of stations) {
      const coords = station.geometry.coordinates;
      if (!geographicBounds.contains(coords)) continue;
      const {x, y} = map.project(coords);
      if (!(x >= 0 && x <= width && y >= 0 && y <= height)) continue;
      const distance = (x - width / 2) ** 2 + (y - height / 2) ** 2;
      visible.push({station, x, y, distance});
    }
    visible.sort((a, b) => Number(b.station.properties.transfer) - Number(a.station.properties.transfer) ||
      a.distance - b.distance || a.station.properties.stationId.localeCompare(b.station.properties.stationId));

    const obstacles = [];
    for (const element of [...controls, doc.querySelector('#map-pin'), doc.querySelector('.metro-station-popup')]) {
      if (!element) continue;
      const rect = element.getBoundingClientRect();
      if (rect.width && rect.height) obstacles.push(stationLabelBounds(rect.left - left, rect.top - top, rect.width, rect.height));
    }
    for (const {x, y} of visible) obstacles.push(stationLabelBounds(x - 8, y - 8, 16, 16));

    const fragment = doc.createDocumentFragment();
    placed = [];
    for (const {station, x, y} of visible) {
      const {name, stationId, transfer} = station.properties;
      if (!name) continue;
      if (!nameWidths.has(name)) nameWidths.set(name, Math.ceil(size.measureText(name).width) + 11);
      const labelWidth = Math.min(nameWidths.get(name), compact ? 136 : 164);
      const positions = [
        [x + stationMarkGap, y - stationLabelHeight / 2],
        [x - stationMarkGap - labelWidth, y - stationLabelHeight / 2],
        [x - labelWidth / 2, y + stationMarkGap],
        [x - labelWidth / 2, y - stationMarkGap - stationLabelHeight],
      ];
      const box = positions
        .map(([px, py]) => stationLabelBounds(Math.round(px), Math.round(py), labelWidth, stationLabelHeight))
        .find(candidate => candidate.left >= viewportGap && candidate.right <= width - viewportGap &&
          candidate.top >= viewportGap && candidate.bottom <= height - viewportGap &&
          !obstacles.some(occupied => nearby(candidate, occupied)));
      if (!box) continue;
      const label = doc.createElement('span');
      label.className = 'metro-station-label';
      label.dataset.stationId = stationId;
      label.dataset.transfer = String(transfer);
      label.style.width = `${labelWidth}px`;
      label.style.transform = `translate(${box.left}px, ${box.top}px)`;
      label.textContent = name;
      fragment.append(label);
      obstacles.push(box);
      placed.push({station, box});
      if (placed.length === limit) break;
    }
    layer.replaceChildren(fragment);
  }

  function schedule() {
    if (!frame) frame = requestAnimationFrame(draw);
  }

  map.on('movestart', clear);
  map.on('moveend', schedule);
  map.on('resize', schedule);
  const pins = new MutationObserver(schedule);
  pins.observe(map.getCanvasContainer(), {childList: true});
  map.once('remove', () => {
    observed.disconnect();
    pins.disconnect();
    clear();
    layer.remove();
  });
  return {
    schedule,
    setStations(next) {
      stations = next;
      clear();
      if (stations.length) schedule();
    },
    hit({x, y}) {
      return placed.find(({box}) => x >= box.left && x <= box.right && y >= box.top && y <= box.bottom)?.station;
    }
  };
}

function createStationDetails(doc, {name, stationId, network, mode, routes}) {
  const panel = doc.createElement('div');
  panel.className = 'metro-station-detail';
  panel.dataset.stationId = stationId;
  const title = doc.createElement('strong');
  title.textContent = name || '역 이름 미상';
  const fields = [{key: 'id', label: 'OSM ID', value: stationId, href: osmElementHref(stationId)}];
  if (typeof network === 'string' && network.trim()) fields.push({key: 'network', label: '철도망', value: network});
  if (typeof mode === 'string' && mode.trim()) fields.push({key: 'mode', label: '교통 유형', value: mode});
  const lines = doc.createElement('ul');
  lines.className = 'metro-station-routes';
  lines.setAttribute('aria-label', '표시 중인 호선');
  for (const route of routes) {
    const row = doc.createElement('li');
    row.className = 'metro-station-route';
    row.dataset.route = route.id;
    const swatch = doc.createElement('span');
    swatch.className = 'metro-station-route-swatch';
    swatch.style.setProperty('--line-color', route.color);
    swatch.setAttribute('aria-hidden', 'true');
    const description = doc.createElement('span');
    description.textContent = route.name;
    const tags = [route.network === network ? null : route.network, route.mode === mode ? null : route.mode].filter(Boolean);
    if (tags.length) {
      const detail = doc.createElement('small');
      detail.textContent = tags.join(' · ');
      description.append(detail);
    }
    row.append(swatch, description);
    lines.append(row);
  }
  panel.append(title, createDetailList(doc, fields), lines);
  return panel;
}

export function installMetroOverlay({map, maplibre, picker, trigger, attribution, loader, params, canInspect, signal}) {
  const error = picker.querySelector('#metro-error');
  const retry = picker.querySelector('#metro-retry');
  const count = picker.querySelector('#metro-picker-count');
  let network, getSelected, selectionRevision = 0;
  let stationLabels;
  let popup;
  let activeStations = new Map();

  function dismissPopup() {
    if (popup?.isOpen()) popup.remove();
  }
  // Register before the app's inspection handler so the previous popup closes
  // before this same click can open a different station's popup.
  map.on('click', dismissPopup);

  function reportFailure() {
    error.textContent = '도시철도 자료를 불러오지 못했습니다.';
    error.hidden = retry.hidden = false;
  }

  async function loadSelection(selected) {
    const rail = map.getSource(source);
    if (!rail || !selected) return;
    const revision = ++selectionRevision;
    activeStations = new Map();
    stationLabels.setStations([]);
    popup.remove();
    error.hidden = retry.hidden = true;
    try {
      const data = selected.size ? network.display(selected) : emptyRail;
      const stations = data.features.filter(feature => feature.geometry.type === 'Point');
      // An old marker can remain on screen while MapLibre's worker swaps data.
      // Only allow its click if it belongs to the new selection and use new routes.
      activeStations = new Map(stations.map(station => [station.properties.stationId, station]));
      await rail.setData(data);
      if (signal.aborted || selectionRevision !== revision) return;
      stationLabels.setStations(stations);
    } catch {
      if (!signal.aborted && selectionRevision === revision) {
        activeStations.clear();
        reportFailure();
      }
    }
  }

  async function start(retrying = false) {
    error.hidden = retry.hidden = true;
    if (!getSelected) count.textContent = '도시철도 자료 불러오는 중';
    try {
      network = await (retrying ? loader.retry() : loader.load());
      if (signal.aborted) return;
      getSelected ??= connectRoutePicker(picker, network.routes, params, loadSelection);
      await loadSelection(getSelected());
    } catch {
      if (!signal.aborted) {
        count.textContent = '';
        reportFailure();
      }
    }
  }

  trigger.hidden = false;
  picker.addEventListener('beforetoggle', event => {
    trigger.setAttribute('aria-expanded', String(event.newState === 'open'));
  }, {signal});
  retry.addEventListener('click', () => void start(true), {signal});
  map.once('style.load', () => {
    const filter = geometry => ['==', ['geometry-type'], geometry];
    const joins = {'line-join': 'round', 'line-cap': 'round'};
    const transfer = (single, multiple) => ['case', ['boolean', ['get', 'transfer'], false], multiple, single];
    map.addSource(source, {type: 'geojson', data: emptyRail, attribution});
    map.addLayer({id: railLayers[0], type: 'line', source, filter: filter('LineString'), layout: joins, paint: {
      ...railPaint, 'line-color': '#fff', 'line-opacity': 0.90,
      'line-width': ['interpolate', ['linear'], ['zoom'], 7, 2.7, 12, 4.3, 15, 6, 19, 7]
    }});
    map.addLayer({id: railLayers[1], type: 'line', source, filter: filter('LineString'), layout: joins, paint: railPaint});
    map.addLayer({id: railLayers[2], type: 'circle', source, filter: filter('Point'), minzoom: 10, paint: {
      'circle-color': '#fff',
      'circle-radius': ['interpolate', ['linear'], ['zoom'], 10, transfer(2.5, 3.2), 13, transfer(3.4, 4.4),
        16, transfer(4.4, 5.4), 19, transfer(5.2, 6.2)],
      'circle-stroke-color': ['get', 'color'],
      'circle-stroke-width': ['interpolate', ['linear'], ['zoom'], 10, 1.2, 13, 1.6, 16, 2, 19, 2.2]
    }});
    stationLabels = createStationLabels(map);
    popup = new maplibre.Popup({className: 'metro-station-popup', closeOnClick: false, focusAfterOpen: false,
      maxWidth: 'min(270px, calc(100vw - 32px))'});
    popup.on('open', stationLabels.schedule);
    popup.on('close', stationLabels.schedule);
    void loadSelection(getSelected?.());
  });
  map.once('remove', () => map.off('click', dismissPopup));
  void start();

  return event => {
    if (!activeStations.size || !canInspect(event)) return false;
    const mark = map.queryRenderedFeatures(event.point, {layers: [railLayers[2]]})
      .map(feature => activeStations.get(feature.properties.stationId)).find(Boolean);
    const station = mark ?? stationLabels.hit(event.point);
    if (!station) return false;
    const panel = createStationDetails(picker.ownerDocument, station.properties);
    popup.setLngLat(station.geometry.coordinates).setDOMContent(panel).addTo(map);
    const popupElement = popup.getElement();
    const close = popupElement.querySelector('.maplibregl-popup-close-button');
    const focusMap = () => map.getCanvas().focus({preventScroll: true});
    close?.addEventListener('click', focusMap, {capture: true, once: true});
    close?.focus({preventScroll: true});
    popupElement.addEventListener('keydown', event => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      popup.remove();
      focusMap();
    });
    return true;
  };
}

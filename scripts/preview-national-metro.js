const source = 'local-national-metro';
const railLayers = ['metro-outline', 'metro-line', 'metro-station'];
const emptyRail = {type: 'FeatureCollection', features: []};
const regions = ['수도권 전철', '부산 도시철도', '대구 도시철도', '대전 도시철도', '광주 도시철도'];
const routeOrder = new Intl.Collator('ko', {numeric: true});
const railPaint = {
  'line-color': ['get', 'color'],
  'line-opacity': 0.94,
  'line-width': ['interpolate', ['linear'], ['zoom'], 7, 1.5, 15, 4],
  'line-offset': ['interpolate', ['linear'], ['zoom'], 7, ['*', ['get', 'offset'], 2], 15, ['*', ['get', 'offset'], 5]]
};

function initialRoutes(routes, params) {
  const requested = params.getAll('route');
  if (requested.length) return new Set(routes.filter(route => requested.includes(route.id)).map(route => route.id));
  const legacyRoute = '수도권 전철:' + params.get('line');
  return new Set(routes.some(route => route.id === legacyRoute) ? [legacyRoute] : routes.map(route => route.id));
}

function routeUrl(selected, total) {
  if (selected.size === total) return '/local-metro.geojson';
  const filters = new URLSearchParams();
  for (const id of selected) filters.append('route', id);
  return '/local-metro.geojson?' + filters;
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
  const trigger = picker.ownerDocument.querySelector('#metro-toggle');
  const all = picker.querySelector('#metro-select-all');
  const none = picker.querySelector('#metro-clear');
  const groups = picker.querySelector('#metro-lines');
  const regionControls = picker.querySelector('#metro-regions');
  const lines = new Map(), sections = new Map(), regionButtons = new Map(), routesByRegion = new Map();
  let selected = initialRoutes(routes, params);

  picker.addEventListener('beforetoggle', event => {
    trigger.setAttribute('aria-expanded', String(event.newState === 'open'));
  });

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

export function installMetroOverlay(map, maplibre, picker, attribution, routes, params, canInspect) {
  const error = picker.querySelector('#metro-error');
  let loadController;
  let popup;
  function loadSelection(selected) {
    const rail = map.getSource(source);
    if (!rail) return;
    loadController?.abort();
    popup.remove();
    error.hidden = true;
    if (!selected.size) {
      rail.setData(emptyRail);
      return;
    }
    const controller = new AbortController();
    loadController = controller;
    void (async () => {
      try {
        const response = await fetch(routeUrl(selected, routes.length), {signal: controller.signal});
        if (!response.ok) throw new Error(`도시철도 요청 실패 (${response.status})`);
        const data = await response.json();
        if (!controller.signal.aborted) rail.setData(data);
      } catch {
        if (!controller.signal.aborted) {
          rail.setData(emptyRail);
          error.textContent = '호선을 불러오지 못했습니다. 다시 선택해 주세요.';
          error.hidden = false;
        }
      }
    })();
  }
  const getSelected = connectRoutePicker(picker, routes, params, loadSelection);
  map.once('style.load', () => {
    const filter = geometry => ['==', ['geometry-type'], geometry];
    const joins = {'line-join': 'round', 'line-cap': 'round'};
    map.addSource(source, {type: 'geojson', data: emptyRail, attribution});
    map.addLayer({id: railLayers[0], type: 'line', source, filter: filter('LineString'), layout: joins, paint: {
      ...railPaint, 'line-color': '#fff', 'line-opacity': 0.82,
      'line-width': ['interpolate', ['linear'], ['zoom'], 7, 3, 15, 7]
    }});
    map.addLayer({id: railLayers[1], type: 'line', source, filter: filter('LineString'), layout: joins, paint: railPaint});
    map.addLayer({id: railLayers[2], type: 'circle', source, filter: filter('Point'), minzoom: 10, paint: {
      'circle-color': '#fff', 'circle-radius': 3.5, 'circle-stroke-color': ['get', 'color'], 'circle-stroke-width': 1.8
    }});
    popup = new maplibre.Popup();
    loadSelection(getSelected());
    map.on('click', railLayers[2], event => {
      if (!canInspect(event)) return;
      const station = event.features?.[0];
      if (!station) return;
      const panel = document.createElement('div');
      const label = document.createElement('strong');
      label.textContent = station.properties.name || '역 이름 미상';
      panel.append(label);
      for (const route of JSON.parse(station.properties.routes)) {
        const row = document.createElement('div');
        const swatch = document.createElement('span');
        swatch.style.cssText = 'display:inline-block;width:.7em;height:.7em;border-radius:50%;margin-right:.4em';
        swatch.style.backgroundColor = route.color;
        row.append(swatch, route.name);
        panel.append(row);
      }
      popup.setLngLat(station.geometry.coordinates).setDOMContent(panel).addTo(map);
      popup.getElement().style.zIndex = '3';
    });
  });
}

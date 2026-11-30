const source = 'local-national-metro';
const railLayers = ['metro-outline', 'metro-line', 'metro-station'];
const railPaint = {
  'line-color': ['get', 'color'],
  'line-opacity': 0.94,
  'line-width': ['interpolate', ['linear'], ['zoom'], 7, 1.5, 15, 4],
  'line-offset': ['interpolate', ['linear'], ['zoom'], 7, ['*', ['get', 'offset'], 2], 15, ['*', ['get', 'offset'], 5]]
};

export function installMetroOverlay(map, maplibre, check, attribution, view) {
  if (view) check.nextElementSibling.textContent = view.label;
  map.once('style.load', () => {
    const filter = geometry => ['==', ['geometry-type'], geometry];
    const joins = {'line-join': 'round', 'line-cap': 'round'};
    map.addSource(source, {type: 'geojson', data: view?.url ?? '/local-metro.geojson', attribution});
    map.addLayer({id: railLayers[0], type: 'line', source, filter: filter('LineString'), layout: joins, paint: {
      ...railPaint, 'line-color': '#fff', 'line-opacity': 0.82,
      'line-width': ['interpolate', ['linear'], ['zoom'], 7, 3, 15, 7]
    }});
    map.addLayer({id: railLayers[1], type: 'line', source, filter: filter('LineString'), layout: joins, paint: railPaint});
    map.addLayer({id: railLayers[2], type: 'circle', source, filter: filter('Point'), minzoom: 10, paint: {
      'circle-color': '#fff', 'circle-radius': 3.5, 'circle-stroke-color': ['get', 'color'], 'circle-stroke-width': 1.8
    }});
    const popup = new maplibre.Popup();
    const setVisibility = () => {
      for (const layer of railLayers) map.setLayoutProperty(layer, 'visibility', check.checked ? 'visible' : 'none');
      if (!check.checked) popup.remove();
    };
    check.addEventListener('change', setVisibility);
    setVisibility();
    map.on('click', railLayers[2], event => {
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

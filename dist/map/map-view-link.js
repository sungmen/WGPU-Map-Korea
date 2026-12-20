export const MAP_VIEW_LIMITS = {
  minZoom: 6,
  maxZoom: 19,
  maxPitch: 80,
  maxBounds: [[123.8, 32.05], [132.75, 39.05]],
};

function parameter(params, key) {
  const values = params.getAll(key);
  return values.length === 1 ? values[0] : null;
}

function numbers(raw, count) {
  if (!raw || raw.length > 128) return null;
  const fields = raw.split(',');
  if (fields.length !== count || fields.some(field => !/^-?\d+(?:\.\d+)?$/.test(field))) return null;
  const values = fields.map(Number);
  return values.every(Number.isFinite) ? values : null;
}

export function inMapBounds(lng, lat) {
  const [[west, south], [east, north]] = MAP_VIEW_LIMITS.maxBounds;
  return Number.isFinite(lng) && Number.isFinite(lat) && lng >= west && lng <= east && lat >= south && lat <= north;
}

export function readViewLink(params) {
  const empty = {camera: null, pin: null, layers: null};
  const values = numbers(parameter(params, 'view'), 5);
  if (!values) return empty;
  const [lng, lat, zoom, bearing, pitch] = values;
  const {minZoom, maxZoom, maxPitch} = MAP_VIEW_LIMITS;
  if (!inMapBounds(lng, lat) || zoom < minZoom || zoom > maxZoom ||
      bearing < -180 || bearing > 180 || pitch < 0 || pitch > maxPitch) return empty;

  const point = numbers(parameter(params, 'pin'), 2);
  const pin = point && inMapBounds(...point) ? {lng: point[0], lat: point[1]} : null;
  const flags = parameter(params, 'layers');
  const layers = /^[01]{3}$/.test(flags ?? '')
    ? {ground: flags[0] === '1', buildings: flags[1] === '1', slope: flags[2] === '1'} : null;
  return {camera: {center: [lng, lat], zoom, bearing, pitch}, pin, layers};
}

export function makeViewLink(href, view, pin, layers) {
  const url = new URL(href);
  const retained = new Set(['dataset', 'place', 'line', 'route']);
  for (const key of [...url.searchParams.keys()]) {
    if (!retained.has(key)) url.searchParams.delete(key);
  }
  url.hash = '';
  const position = ({lng, lat}) => [lng.toFixed(6), lat.toFixed(6)];
  const bearing = (view.bearing % 360 + 540) % 360 - 180;
  url.searchParams.set('view', [...position(view.center), view.zoom.toFixed(3),
    bearing.toFixed(2), view.pitch.toFixed(2)].join(','));
  if (pin && inMapBounds(pin.lng, pin.lat)) url.searchParams.set('pin', position(pin).join(','));
  if (layers) {
    url.searchParams.set('layers', [layers.ground, layers.buildings, layers.slope].map(value => value ? '1' : '0').join(''));
  }
  return url.href;
}

export function createMapClickMode() {
  let action = null;
  return {
    get active() { return action !== null; },
    set(next) { action = next; },
    canInspect: event => action === null && !event.defaultPrevented,
    handle(event) {
      if (action === null || event.defaultPrevented) return false;
      // Delegated MapLibre listeners receive the same click, including this flag.
      event.preventDefault();
      action(event);
      return true;
    },
  };
}

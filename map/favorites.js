import {inMapBounds} from './map-view-link.js';

const keyPrefix = 'wgpumap:favorites:v1:';

function normalizeLocation(location, addedAt) {
  const {lng, lat, name} = location ?? {};
  if (!inMapBounds(lng, lat)) return null;
  const longitude = lng.toFixed(6), latitude = lat.toFixed(6);
  const title = typeof name === 'string' ? name.trim() : '';
  return Object.freeze({type: 'favorite', id: `${longitude},${latitude}`, lng: Number(longitude), lat: Number(latitude),
    name: title || '지도 중심', addedAt});
}

export function createFavoritesStore(getStorage = () => globalThis.localStorage, clock = Date.now) {
  let records = new Map();
  let storage;
  try {storage = getStorage();} catch {storage = null;}

  function refresh() {
    if (!storage) return;
    try {
      const next = new Map();
      for (let i = 0; i < storage.length; i++) {
        const key = storage.key(i);
        if (!key?.startsWith(keyPrefix)) continue;
        const raw = storage.getItem(key);
        if (!raw) continue;
        let item;
        try {item = JSON.parse(raw);} catch {continue;}
        if (!Number.isSafeInteger(item?.addedAt) || item.addedAt < 0) continue;
        const favorite = normalizeLocation(item, item.addedAt);
        if (favorite && key === keyPrefix + favorite.id) next.set(favorite.id, favorite);
      }
      records = next;
    } catch {
      storage = null;
    }
  }

  refresh();
  return {
    refresh,
    get persistent() {return Boolean(storage);},
    get records() {return [...records.values()].sort((a, b) => b.addedAt - a.addedAt || a.id.localeCompare(b.id));},
    add(location) {
      const favorite = normalizeLocation(location, clock());
      if (!favorite) return 'invalid';
      refresh();
      if (records.has(favorite.id)) return 'duplicate';
      records.set(favorite.id, favorite);
      try {storage?.setItem(keyPrefix + favorite.id, JSON.stringify(favorite));} catch {storage = null;}
      return 'added';
    },
    remove(id) {
      refresh();
      if (!records.delete(id)) return false;
      try {storage?.removeItem(keyPrefix + id);} catch {storage = null;}
      return true;
    }
  };
}

export function connectFavorites({panel, getPin, getCenter, onSelect, signal}) {
  const doc = panel.ownerDocument;
  const view = doc.defaultView;
  const store = createFavoritesStore(() => view.localStorage);
  const group = panel.querySelector('.place-favorites');
  const list = group.querySelector('#favorite-list');
  const status = group.querySelector('#favorite-status');
  const savePin = group.querySelector('#favorite-save-pin');
  const saveCenter = group.querySelector('#favorite-save-center');
  const listen = (target, type, listener) => target.addEventListener(type, listener, {signal});

  function button(label, className) {
    const element = doc.createElement('button');
    element.type = 'button';
    element.className = className;
    element.textContent = label;
    return element;
  }

  function render(message = '') {
    const records = store.records;
    const rows = doc.createDocumentFragment();
    for (const [index, favorite] of records.entries()) {
      const row = doc.createElement('li');
      row.dataset.favoriteId = favorite.id;
      const select = button(favorite.name, 'favorite-select');
      const coordinates = doc.createElement('small');
      coordinates.textContent = `${favorite.lat.toFixed(5)}, ${favorite.lng.toFixed(5)}`;
      select.append(coordinates);
      const remove = button('삭제', 'favorite-remove');
      remove.setAttribute('aria-label', `${favorite.name} 즐겨찾기 삭제`);
      select.addEventListener('click', () => onSelect(favorite));
      remove.addEventListener('click', () => {
        const restoreFocus = doc.activeElement === remove;
        store.remove(favorite.id);
        render('즐겨찾기를 삭제했습니다.');
        if (restoreFocus) {
          const buttons = list.querySelectorAll('.favorite-remove');
          (buttons[Math.min(index, buttons.length - 1)] ?? saveCenter).focus({preventScroll: true});
        }
      });
      row.append(select, remove);
      rows.append(row);
    }
    list.replaceChildren(rows);
    savePin.disabled = !getPin();
    const text = message || (records.length ? '' : '저장한 위치가 없습니다.');
    status.textContent = [text, store.persistent ? '' : '브라우저 저장소를 사용할 수 없어 이 탭에서만 유지됩니다.']
      .filter(Boolean).join(' ');
  }

  function save(location) {
    const messages = {added: '즐겨찾기를 저장했습니다.', duplicate: '이미 저장한 위치입니다.', invalid: '지도 범위 안의 위치를 선택해 주세요.'};
    render(messages[store.add(location)]);
  }

  listen(savePin, 'click', () => save(getPin()));
  listen(saveCenter, 'click', () => {
    const {lng, lat} = getCenter();
    save({lng, lat});
  });
  listen(panel, 'beforetoggle', event => {
    if (event.newState !== 'open') return;
    store.refresh();
    render();
  });
  listen(view, 'storage', event => {
    if (event.key !== null && !event.key?.startsWith(keyPrefix)) return;
    store.refresh();
    render();
  });
  render();
}

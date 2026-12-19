import {decodePayload, fetchCompressed, fetchPage, validateDescriptor} from './resources.js?v=retry-limits';

const indexPath = 'search/index.json';
const publicTypes = new Set(['building', 'address', 'poi']);
const labels = {place: '지역', building: '건물', address: 'OSM 주소', station: '역', poi: '장소'};
const collator = new Intl.Collator('ko', {numeric: true});
const decoder = new TextDecoder('utf-8', {fatal: true});

// OSM names a station without "역" ("강남", "회현(남대문시장)"); people search
// and read it with the suffix, before any parenthesized line or exit name.
export function placeDisplayName(record) {
  if (record.type !== 'station') return record.name;
  const match = record.name.match(/^(.*?)(\s*\(.*\))?$/u);
  const base = match[1], rest = match[2] ?? '';
  return !base || base.endsWith('역') ? record.name : `${base}역${rest}`;
}

// Distance from the map center tells apart results that share a name or have
// no address better than raw coordinates do.
export function distanceLabel(center, record) {
  if (!center) return '';
  const rad = Math.PI / 180, dLat = (record.lat - center.lat) * rad, dLng = (record.lng - center.lng) * rad;
  const a = Math.sin(dLat / 2) ** 2 + Math.cos(center.lat * rad) * Math.cos(record.lat * rad) * Math.sin(dLng / 2) ** 2;
  const meters = 2 * 6371008.8 * Math.asin(Math.min(1, Math.sqrt(a)));
  const text = meters < 1000 ? `${Math.max(10, Math.round(meters / 10) * 10)}m`
    : `${(meters / 1000).toFixed(meters < 10000 ? 1 : 0)}km`;
  return `화면 중심에서 ${text}`;
}

export function searchWords(value) {
  return value.normalize('NFKC').toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? [];
}

export function searchBucket(word) {
  const [first, second] = word;
  return ((first.codePointAt(0) * 31 + second.codePointAt(0)) & 511).toString(16).padStart(3, '0');
}

function queryBuckets(words) {
  const terms = words.filter(word => [...word].length >= 2 && !/^\p{Nd}+$/u.test(word));
  if (!terms.length) {
    const compact = words.join('');
    return [...compact].length >= 2 ? [searchBucket(compact)] : [];
  }
  const road = terms.find(word => /(?:로|길)$/.test(word));
  return road ? [searchBucket(road)] : [...new Set([terms[0], terms.at(-1)].filter(Boolean).map(searchBucket))];
}

function decodeRecords(value, types) {
  if (!Array.isArray(value)) throw new Error('검색 자료 형식이 잘못되었습니다.');
  return value.map(record => {
    if (!Array.isArray(record) || record.length !== 6) throw new Error('검색 결과가 유효하지 않습니다.');
    const [type, id, name, lng, lat, detail] = record;
    if (!types.has(type) || typeof id !== 'string' || typeof name !== 'string' || !name ||
        typeof detail !== 'string' || !Number.isFinite(lng) || !Number.isFinite(lat) ||
        Math.abs(lng) > 180 || Math.abs(lat) > 90) throw new Error('검색 결과가 유효하지 않습니다.');
    return {type, id, name, lng, lat, detail};
  });
}

function rank(result, words, phrase, compact) {
  const nameWords = searchWords(result.name);
  const name = nameWords.join(' ');
  const joinedName = nameWords.join('');
  if (name === phrase) return 0;
  if (joinedName === compact) return 1;
  const last = nameWords.at(-1);
  const stationAlias = result.type === 'station' && last ? (last.endsWith('역') ? last.slice(0, -1) : last + '역') : '';
  const alias = stationAlias ? [...nameWords.slice(0, -1), stationAlias] : [];
  if (alias.length && (alias.join(' ') === phrase || alias.join('') === compact)) return 1;
  if (name.startsWith(phrase) || joinedName.startsWith(compact)) return 2;
  const nameTerms = [...nameWords, ...alias, joinedName];
  if (words.every(word => nameTerms.some(term => term.startsWith(word)))) return 3;
  const terms = [...nameTerms, ...searchWords(result.detail)];
  if (words.every(word => terms.some(term => term.startsWith(word)))) return 4;
  if (!result.detail && result.type === 'address') {
    const road = words.findIndex(word => /(?:로|길)$/.test(word));
    if (road > 0 && name.startsWith(words.slice(road).join(' '))) return 5;
  }
  return Infinity;
}

function compareHits(a, b) {
  return a.score - b.score || a.distance - b.distance || collator.compare(a.record.name, b.record.name);
}

export function rankPlaceResults(records, words, center) {
  const phrase = words.join(' '), compact = words.join('');
  const hits = new Map();
  for (const record of records) {
    const score = rank(record, words, phrase, compact);
    if (!Number.isFinite(score)) continue;
    const type = record.type === 'building' || record.type === 'poi' ? 'osm' : record.type;
    const key = `${type}/${record.id}`;
    const distance = (record.lng - center.lng) ** 2 + (record.lat - center.lat) ** 2;
    const hit = {record, score, distance};
    const previous = hits.get(key);
    if (!previous || compareHits(hit, previous) < 0) hits.set(key, hit);
  }
  return [...hits.values()].sort(compareHits).slice(0, 14).map(hit => hit.record);
}

export function createPlaceSearch({base, presets, stationRecords = () => []}) {
  let catalog;
  const shards = new Map();

  async function descriptors(signal) {
    if (catalog) return catalog;
    const {value} = await fetchPage(base, indexPath, signal, 256 * 1024);
    if (value?.version !== 1 || !value.shards || Array.isArray(value.shards) ||
        typeof value.shards !== 'object' || Object.keys(value.shards).length > 512) throw new Error('검색 목록이 유효하지 않습니다.');
    for (const [key, descriptor] of Object.entries(value.shards)) {
      validateDescriptor(descriptor);
      if (!/^[01][0-9a-f]{2}$/.test(key) || descriptor.url !== `search/${key}-${descriptor.sha256.slice(0, 16)}.json.gz`)
        throw new Error('검색 자료 경로가 유효하지 않습니다.');
    }
    catalog = value.shards;
    return catalog;
  }

  async function loadShard(key, descriptor, signal) {
    if (!descriptor) return [];
    if (shards.has(key)) {
      const records = shards.get(key);
      shards.delete(key);
      shards.set(key, records);
      return records;
    }
    const compressed = await fetchCompressed(base, descriptor, signal);
    const raw = await decodePayload(compressed, descriptor, signal);
    const records = decodeRecords(JSON.parse(decoder.decode(raw)), publicTypes);
    if (shards.size === 8) shards.delete(shards.keys().next().value);
    shards.set(key, records);
    return records;
  }

  return async function search(query, center, signal) {
    const words = searchWords(query);
    if (!words.length) return {results: [], incomplete: false};
    const sourceSignal = AbortSignal.any([signal, AbortSignal.timeout(2_000)]);
    const keys = queryBuckets(words);
    const places = keys.length ? descriptors(sourceSignal) : null;
    const sources = await Promise.allSettled([
      ...keys.map(key => places.then(entries => loadShard(key, entries[key], sourceSignal))),
      Promise.resolve().then(() => stationRecords(sourceSignal)),
    ]);
    signal.throwIfAborted();
    const records = [...presets, ...sources.flatMap(entry => entry.status === 'fulfilled' ? entry.value : [])];
    return {results: rankPlaceResults(records, words, center), incomplete: sources.some(entry => entry.status === 'rejected')};
  };
}

export function connectPlaceSearch({panel, input, results, status, search, getCenter, onSelect, onDismiss, signal}) {
  let timer, request, composing = false;
  const listen = (target, type, callback) => target.addEventListener(type, callback, {signal});

  function cancel() {
    clearTimeout(timer);
    request?.abort();
  }

  function show(records, incomplete, center) {
    const counts = new Map();
    for (const {type, name} of records) {
      const key = `${type}/${name}`;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    results.replaceChildren(...records.map(record => {
      const row = document.createElement('li');
      const button = document.createElement('button');
      const name = document.createElement('strong');
      const detail = document.createElement('small');
      button.type = 'button';
      const shown = {...record, name: placeDisplayName(record)};
      name.textContent = shown.name;
      const hint = !record.detail || counts.get(`${record.type}/${record.name}`) > 1 ? distanceLabel(center, record) : '';
      detail.textContent = [labels[record.type], record.detail, hint].filter(Boolean).join(' · ');
      button.append(name, detail);
      button.addEventListener('click', () => onSelect(shown));
      row.append(button);
      return row;
    }));
    const summary = records.length ? `검색 결과 ${records.length}개` : '검색 결과가 없습니다.';
    status.textContent = incomplete ? `${summary} 일부 검색 자료를 불러오지 못했습니다.` : summary;
  }

  function schedule() {
    cancel();
    results.replaceChildren();
    const query = input.value.trim();
    if (!query || composing) {
      status.textContent = '';
      return;
    }
    status.textContent = '검색 중…';
    const controller = new AbortController();
    request = controller;
    timer = setTimeout(async () => {
      try {
        const center = getCenter();
        const found = await search(query, center, controller.signal);
        if (!controller.signal.aborted) show(found.results, found.incomplete, center);
      } catch {
        if (!controller.signal.aborted) show([], true);
      }
    }, 170);
  }

  listen(input, 'input', schedule);
  listen(input, 'compositionstart', () => { composing = true; schedule(); });
  listen(input, 'compositionend', () => { composing = false; schedule(); });
  listen(panel, 'beforetoggle', event => {
    if (event.newState === 'closed') cancel();
    else if (input.value.trim()) schedule();
  });
  listen(panel, 'keydown', event => {
    if (event.isComposing || composing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      panel.hidePopover();
      onDismiss();
      return;
    }
    const buttons = [...results.querySelectorAll('button')];
    const index = buttons.indexOf(event.target);
    if (!buttons.length || (event.target !== input && index < 0)) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      buttons[Math.min(index + 1, buttons.length - 1)].focus();
    } else if (event.key === 'ArrowUp' && index >= 0) {
      event.preventDefault();
      (buttons[index - 1] ?? input).focus();
    } else if (event.key === 'Enter' && event.target === input) {
      event.preventDefault();
      buttons[0].click();
    }
  });
  signal.addEventListener('abort', cancel, {once: true});
}

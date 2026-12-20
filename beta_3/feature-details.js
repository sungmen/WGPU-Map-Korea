const missing = '데이터 없음';
const numberFormat = new Intl.NumberFormat('ko-KR', {maximumFractionDigits: 3});
const positiveNumber = value => typeof value === 'number' && Number.isFinite(value) && value > 0;

export function osmElementHref(id) {
  if (typeof id !== 'string' || !/^(?:node|way|relation)\/[1-9][0-9]{0,18}$/u.test(id)) return null;
  return 'https://www.openstreetmap.org/' + id;
}

export function buildingDetails(building) {
  const name = typeof building.name === 'string' ? building.name.trim() : '';
  let heightSource = missing;
  if (building.source === 'OSM height') heightSource = 'OSM 높이 태그';
  if (building.source === 'building:levels') heightSource = '층수 × 3m 추정';
  if (building.source === 'vworld-building-register') heightSource = '국토교통부 GIS건물통합정보 등록 높이';
  const height = heightSource !== missing && positiveNumber(building.height)
    ? numberFormat.format(building.height) + ' m' : missing;
  const levels = positiveNumber(building.levels) ? numberFormat.format(building.levels) + '층' : missing;
  const area = positiveNumber(building.areaMeters2) ? numberFormat.format(building.areaMeters2) + ' m²' : missing;
  const gis = typeof building.globalId === 'string' && building.globalId.startsWith('gis/');
  const fields = [
    {key: 'id', label: gis ? 'GIS 도형 ID' : 'OSM ID', value: typeof building.globalId === 'string' && building.globalId ? building.globalId : missing,
      href: osmElementHref(building.globalId)},
    {key: 'height', label: '높이', value: height},
    {key: 'height-source', label: '높이 근거', value: height === missing ? missing : heightSource},
    {key: 'levels', label: '층수', value: levels}
  ];
  if (building.source === 'unknown') fields.push({key: 'actual-size', label: '실제 크기', value: missing});
  fields.push({key: 'area', label: '지도 외곽선 면적', value: area});
  return {name: name || '이름 없는 건물', fields};
}

export function createDetailList(doc, fields) {
  const list = doc.createElement('dl');
  list.className = 'feature-details';
  for (const {key, label, value, href} of fields) {
    const term = doc.createElement('dt');
    const detail = doc.createElement('dd');
    term.textContent = label;
    detail.dataset.field = key;
    if (href) {
      const link = doc.createElement('a');
      link.className = 'feature-source-link';
      link.href = href;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      link.textContent = value;
      detail.append(link);
    } else {
      detail.textContent = value;
    }
    list.append(term, detail);
  }
  return list;
}

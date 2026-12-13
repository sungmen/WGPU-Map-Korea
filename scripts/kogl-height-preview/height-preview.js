const params=new URLSearchParams(location.search);
const registered=params.get('dataset')!=='height-osm';
const title=registered?'공공누리 등록 높이':'기존 OSM·추정 높이';
document.title=title;
document.querySelector('.topbar h1').textContent=title;
const original=document.querySelector('.source-copy');
const note=document.createElement('p');
note.className='source-copy';
note.textContent=registered
  ?'건물 높이는 국토교통부 GIS건물통합정보의 등록 높이입니다. 공공누리 제1유형을 적용합니다. 높이가 등록된 건물을 OpenStreetMap 외곽선 위에 표시합니다.'
  :'공공누리 등록 높이판과 같은 건물 외곽선을 표시합니다. 높이는 OSM 높이 태그, 층수 또는 기존 아파트·빌라 추정 규칙을 사용합니다.';
original.before(note);
original.hidden=true;

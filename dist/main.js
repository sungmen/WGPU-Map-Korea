import {cross,inPolygon,queryBuildings,summary} from './geometry.js';
const $=selector=>document.querySelector(selector);
const canvas=$('#map'),section=$('.map-section'),detail=$('#detail'),box=$('#selection-box');
let renderer,data,mode='select',selection=null,selected=[],drag=null,matrix,frame=0,failed=false;
const camera={x:0,z:70,span:2100,pitch:Math.PI*0.30,yaw:0};
const fmt=number=>number===null?'—':`${Number(number.toFixed(1))}m`;
const number=number=>number.toLocaleString('ko-KR');
const displayName=building=>building.name || `건물 ${building.source_id.split('/')[1]}`;
const kindName=kind=>({registered:'OSM 등록 높이',estimated:'층수 기반 추정',unknown:'높이 정보 없음'})[kind];

function basis() {
  const {yaw,pitch}=camera,c=Math.cos(yaw),s=Math.sin(yaw),p=Math.sin(pitch),q=Math.cos(pitch);
  return {right:[c,0,s],up:[s*p,q,-c*p],back:[-s*q,p,c*q]};
}
function updateCamera() {
  const {right:r,up:u,back:b}=basis(),aspect=canvas.clientWidth/canvas.clientHeight;
  const sx=2/(camera.span*aspect),sy=2/camera.span,far=8000,distance=4000;
  matrix=new Float32Array([
    sx*r[0],sy*u[0],-b[0]/far,0,
    sx*r[1],sy*u[1],-b[1]/far,0,
    sx*r[2],sy*u[2],-b[2]/far,0,
    -sx*(r[0]*camera.x+r[2]*camera.z),-sy*(u[0]*camera.x+u[2]*camera.z),
    (distance+b[0]*camera.x+b[2]*camera.z)/far,1
  ]);
}
function ground(screenX,screenY) {
  const width=canvas.clientWidth,height=canvas.clientHeight,aspect=width/height;
  const a=(screenX/width*2-1)*camera.span*aspect/2;
  const b=(1-screenY/height*2)*camera.span/2/Math.sin(camera.pitch);
  return [camera.x+a*Math.cos(camera.yaw)+b*Math.sin(camera.yaw),camera.z+a*Math.sin(camera.yaw)-b*Math.cos(camera.yaw)];
}
function project(x,y,z) {
  return [(matrix[0]*x+matrix[4]*y+matrix[8]*z+matrix[12]+1)*canvas.clientWidth/2,
    (1-matrix[1]*x-matrix[5]*y-matrix[9]*z-matrix[13])*canvas.clientHeight/2];
}
function positionLabels() {
  if(!data || !matrix) return;
  for(const label of $('#labels').children) {
    const point=project(Number(label.dataset.x),2,Number(label.dataset.z));
    label.style.left=`${point[0]}px`;label.style.top=`${point[1]}px`;
    label.hidden=point[0]<40||point[0]>canvas.clientWidth-40||point[1]<60||point[1]>canvas.clientHeight-80;
  }
  const pixels=canvas.clientWidth/(camera.span*canvas.clientWidth/canvas.clientHeight)*200;
  $('#scale-bar').style.width=`${pixels}px`;$('#scale-label').textContent='200m';
}
function redraw() {
  if(frame || failed || !renderer) return;
  frame=requestAnimationFrame(()=>{
    frame=0;updateCamera();
    const values=new Float32Array(20);values.set(matrix);values[16]=selection!==null?1:0;
    try {if(!renderer.render(values)) redraw();positionLabels();}catch(error){fail(error);}
  });
}
function resize() {
  const ratio=Math.min(devicePixelRatio||1,2);
  const width=Math.max(1,Math.round(canvas.clientWidth*ratio)),height=Math.max(1,Math.round(canvas.clientHeight*ratio));
  if(canvas.width!==width||canvas.height!==height){canvas.width=width;canvas.height=height;renderer?.resize(width,height);}
  redraw();
}
function setMode(next) {
  mode=next;canvas.classList.toggle('pan',next==='pan');
  for(const [id,key] of [['#select-mode','select'],['#pan-mode','pan']]) {
    $(id).classList.toggle('active',next===key);$(id).setAttribute('aria-pressed',String(next===key));
  }
  $('#map-hint').textContent=next==='select'?'영역을 드래그하세요 · 휠로 확대·축소 · 건물 클릭':'드래그해서 이동 · 휠로 확대·축소 · 건물 클릭';
}
function setView(top) {
  camera.pitch=top?Math.PI/2:Math.PI*.30;
  for(const [id,value] of [['#view-2d',top],['#view-3d',!top]]) {$(id).classList.toggle('active',value);$(id).setAttribute('aria-pressed',String(value));}
  redraw();
}
function listRows(buildings) {
  const list=$('#building-list');list.replaceChildren();
  const sorted=[...buildings].sort((a,b)=>(b.height??-1)-(a.height??-1)).slice(0,40);
  if(!sorted.length){const empty=document.createElement('p');empty.className='empty-list';empty.textContent='선택한 영역에 등록된 건물이 없습니다.';list.append(empty);return;}
  sorted.forEach((building,index)=>{
    const row=document.createElement('button');row.className='building-row';row.dataset.id=building.id;
    const rank=document.createElement('span');rank.className='rank';rank.textContent=String(index+1).padStart(2,'0');
    const text=document.createElement('span');text.className='building-text';
    const name=document.createElement('b');name.textContent=displayName(building);
    const sub=document.createElement('small');sub.textContent=kindName(building.kind)+(building.levels?` · ${building.levels}층`:'');text.append(name,sub);
    const height=document.createElement('strong');height.textContent=(building.kind==='estimated'?'≈ ':'')+fmt(building.height);
    row.append(rank,text,height);row.addEventListener('click',()=>showDetail(building));list.append(row);
  });
}
function showStats(buildings) {
  const stats=summary(buildings),active=selection!==null;
  $('#scope-title').textContent=active?'선택한 영역':'전체 지역';$('#list-title').textContent=active?'선택한 건물':'높은 건물 둘러보기';$('#clear').hidden=!active;
  $('#total').textContent=number(stats.total);$('#registered-count').textContent=number(stats.registered);
  $('#estimated-count').textContent=number(stats.estimated);$('#unknown-count').textContent=number(stats.unknown);
  $('#max-height').textContent=fmt(stats.max);$('#average-height').textContent=fmt(stats.mean);
  const known=stats.registered+stats.estimated,ratio=known?stats.registered/known*100:0;
  $('#coverage-bar').style.width=`${stats.total?known/stats.total*100:0}%`;
  $('#coverage-bar').style.background=`linear-gradient(90deg,#57c5ad ${ratio}%,#d7a16c ${ratio}%)`;
  $('#sample-note').textContent=`높이 등록값 ${number(stats.registered)}개 기준 · 추정값 제외`;
  const histogram=$('#histogram');histogram.replaceChildren();
  const max=Math.max(...stats.histogram,1);
  stats.histogram.forEach(count=>{const column=document.createElement('div'),bar=document.createElement('i'),label=document.createElement('span');
    column.style.height=`${Math.max(4,count/max*100)}%`;bar.style.height='100%';label.textContent=String(count);column.append(label,bar);histogram.append(column);});
  listRows(buildings);
  $('#announcement').textContent=`${active?'선택한 영역':'전체 지역'} 건물 ${stats.total}개, 등록 높이 ${stats.registered}개, 추정 ${stats.estimated}개, 정보 없음 ${stats.unknown}개`;
}
function selectArea(polygon) {
  selection=polygon;selected=queryBuildings(data.buildings,polygon);
  renderer.select(new Uint32Array(selected.map(b=>b.id)));detail.hidden=true;showStats(selected);redraw();
}
function clearSelection() {selection=null;selected=[];renderer.select(new Uint32Array());detail.hidden=true;showStats(data.buildings);redraw();}
function showDetail(building) {
  detail.replaceChildren();detail.hidden=false;
  const close=document.createElement('button');close.className='close';close.textContent='×';close.setAttribute('aria-label','건물 정보 닫기');close.onclick=()=>{detail.hidden=true;};
  const name=document.createElement('h3');name.textContent=displayName(building);
  const tag=document.createElement('span');tag.className='detail-tag '+(building.kind==='estimated'?'estimate':building.kind==='unknown'?'no-height':'');tag.textContent=kindName(building.kind);
  const height=document.createElement('div');height.className='detail-height';height.textContent=(building.kind==='estimated'?'약 ':'')+fmt(building.height);
  const description=document.createElement('p');description.textContent=building.kind==='estimated'?`${building.levels}층 × 3.0m로 추정한 높이입니다.`:building.kind==='registered'?'OpenStreetMap에 등록된 건물 높이입니다.':'건물 외곽선만 표시합니다. 높이는 확인되지 않았습니다.';
  const source=document.createElement('p');source.textContent='지면 고도 제외 · '+building.source_id;
  detail.append(close,name,tag,height,description,source);
  renderer.select(new Uint32Array([...new Set([...selected.map(b=>b.id),building.id])]));redraw();
}

function pickBuilding(point) {
  const g=ground(...point),{back}=basis(),sine=Math.sin(camera.pitch),k=[back[0]/sine,back[2]/sine];
  let nearest=null,highest=-1;
  for(const building of data.buildings) {
    const h=building.height??1.5,roof=[g[0]+k[0]*h,g[1]+k[1]*h];
    let hit=building.polygons.some(rings=>inPolygon(roof,rings))?h:-1;
    for(const rings of building.polygons) for(const ring of rings) for(let i=0;i<ring.length-1;i++) {
      const a=ring[i],b=ring[i+1],edge=[b[0]-a[0],b[1]-a[1]],denominator=cross(k,edge);
      if(Math.abs(denominator)<1e-8) continue;
      const offset=[a[0]-g[0],a[1]-g[1]],y=cross(offset,edge)/denominator,t=cross(offset,k)/denominator;
      if(y>=0&&y<=h&&t>=0&&t<=1)hit=Math.max(hit,y);
    }
    if(hit>highest){highest=hit;nearest=building;}
  }
  return nearest;
}
function pointerPoint(event){const rect=canvas.getBoundingClientRect();return [event.clientX-rect.left,event.clientY-rect.top];}
canvas.addEventListener('pointerdown',event=>{
  if(!renderer||event.button!==0)return;
  canvas.focus({preventScroll:true});const point=pointerPoint(event);
  drag={start:point,last:point,moved:false,camera:{x:camera.x,z:camera.z},id:event.pointerId};canvas.setPointerCapture(event.pointerId);canvas.classList.add('dragging');
});
canvas.addEventListener('pointermove',event=>{
  if(!drag)return;const point=pointerPoint(event);drag.last=point;
  drag.moved ||= Math.hypot(point[0]-drag.start[0],point[1]-drag.start[1])>=5;
  if(!drag.moved)return;
  if(mode==='pan') {
    camera.x=drag.camera.x;camera.z=drag.camera.z;const a=ground(...drag.start),b=ground(...point);
    camera.x+=a[0]-b[0];camera.z+=a[1]-b[1];clampCamera();redraw();
  } else {
    box.hidden=false;box.style.left=`${Math.min(point[0],drag.start[0])}px`;box.style.top=`${Math.min(point[1],drag.start[1])}px`;
    box.style.width=`${Math.abs(point[0]-drag.start[0])}px`;box.style.height=`${Math.abs(point[1]-drag.start[1])}px`;
  }
});
function finishDrag(event,cancel=false) {
  if(!drag)return;const current=drag;drag=null;box.hidden=true;canvas.classList.remove('dragging');
  if(canvas.hasPointerCapture(current.id))canvas.releasePointerCapture(current.id);
  if(cancel)return;
  if(!current.moved){const building=pickBuilding(current.start);if(building)showDetail(building);return;}
  if(mode==='select') {
    const [a,b]=[current.start,current.last],x0=Math.min(a[0],b[0]),x1=Math.max(a[0],b[0]),y0=Math.min(a[1],b[1]),y1=Math.max(a[1],b[1]);
    if(x1-x0>=5&&y1-y0>=5)selectArea([[x0,y0],[x1,y0],[x1,y1],[x0,y1]].map(p=>ground(...p)));
  }
}
canvas.addEventListener('pointerup',event=>finishDrag(event));canvas.addEventListener('pointercancel',event=>finishDrag(event,true));
canvas.addEventListener('lostpointercapture',event=>{if(drag)finishDrag(event,true);});
function clampCamera(){camera.x=Math.max(-1100,Math.min(1100,camera.x));camera.z=Math.max(-1100,Math.min(1100,camera.z));}
function zoom(factor,point=[canvas.clientWidth/2,canvas.clientHeight/2]) {
  const before=ground(...point);camera.span=Math.max(300,Math.min(4200,camera.span*factor));const after=ground(...point);
  camera.x+=before[0]-after[0];camera.z+=before[1]-after[1];clampCamera();redraw();
}
canvas.addEventListener('wheel',event=>{event.preventDefault();if(!renderer||drag)return;zoom(Math.exp(Math.max(-180,Math.min(180,event.deltaY))*.0015),pointerPoint(event));},{passive:false});
document.addEventListener('keydown',event=>{
  if(!renderer)return;
  if(event.key==='Escape'){finishDrag(event,true);clearSelection();}
  if(event.target!==canvas)return;
  const step=camera.span*.06;
  if(event.key==='ArrowLeft')camera.x-=step;else if(event.key==='ArrowRight')camera.x+=step;else if(event.key==='ArrowUp')camera.z-=step;else if(event.key==='ArrowDown')camera.z+=step;else if(event.key==='+')zoom(.8);else if(event.key==='-')zoom(1.25);else return;
  event.preventDefault();clampCamera();redraw();
});
$('#select-mode').onclick=()=>setMode('select');$('#pan-mode').onclick=()=>setMode('pan');
$('#view-3d').onclick=()=>setView(false);$('#view-2d').onclick=()=>setView(true);
$('#zoom-in').onclick=()=>zoom(.8);$('#zoom-out').onclick=()=>zoom(1.25);
$('#clear').onclick=clearSelection;
$('#reset').onclick=()=>{Object.assign(camera,{x:0,z:70,span:2100,yaw:0});setView(false);clearSelection();};
$('#example').onclick=()=>selectArea([[-300,-300],[300,-300],[300,300],[-300,300]]);

function fail(error) {
  failed=true;cancelAnimationFrame(frame);$('#loading').hidden=true;$('#status').textContent='지도를 표시할 수 없습니다';$('#status-dot').className='';
  $('#error').hidden=false;$('#error').textContent=`지도를 불러오지 못했습니다. WebGPU를 지원하는 브라우저에서 다시 열어 주세요. ${String(error?.message??error)}`;
  for(const button of section.querySelectorAll('button'))button.disabled=true;
  console.error(error);
}
async function start() {
  if(!navigator.gpu||!isSecureContext)throw new Error('WebGPU 연결을 사용할 수 없습니다.');
  for(const button of section.querySelectorAll('button'))button.disabled=true;
  resize();
  const [metadata,mesh,module]=await Promise.all([
    fetch('./data/local.json').then(r=>{if(!r.ok)throw new Error('건물 데이터 요청 실패');return r.json();}),
    fetch('./data/scene.bin').then(r=>{if(!r.ok)throw new Error('지도 데이터 요청 실패');return r.arrayBuffer();}),
    import('./pkg/korea_map.js')]);
  data=metadata;await module.default();renderer=await module.MapRenderer.create(canvas,data.buildings.length);
  renderer.upload_mesh(new Float32Array(mesh));
  const labels=$('#labels'),station=document.createElement('div');station.className='map-label station-label';station.dataset.x='0';station.dataset.z='0';
  const badge=document.createElement('span');badge.className='line-badge';badge.textContent='5';station.append(badge,document.createTextNode('기준역'));labels.append(station);
  const names=new Set();for(const place of data.places){if(names.has(place.name)||place.name.length>18)continue;names.add(place.name);const label=document.createElement('div');label.className='map-label';label.dataset.x=place.x;label.dataset.z=place.z;label.textContent=place.name;labels.append(label);}
  showStats(data.buildings);new ResizeObserver(resize).observe(section);redraw();
  $('#loading').hidden=true;$('#status').textContent='지도 준비 완료';$('#status-dot').className='ready';
  for(const button of section.querySelectorAll('button'))button.disabled=false;
}
start().catch(fail);

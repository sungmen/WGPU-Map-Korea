const EPS = 1e-7;
export const cross = (a,b) => a[0]*b[1]-a[1]*b[0];
const sub = (a,b) => [a[0]-b[0],a[1]-b[1]];
function onSegment(point,a,b) {
  return Math.abs(cross(sub(point,a),sub(b,a)))<EPS && point[0]>=Math.min(a[0],b[0])-EPS && point[0]<=Math.max(a[0],b[0])+EPS && point[1]>=Math.min(a[1],b[1])-EPS && point[1]<=Math.max(a[1],b[1])+EPS;
}
export function inRing(point,ring) {
  let result=false;
  for(let i=0,j=ring.length-1;i<ring.length;j=i++) {
    const a=ring[j],b=ring[i];
    if(onSegment(point,a,b)) return true;
    if((a[1]>point[1])!==(b[1]>point[1]) && point[0]<(b[0]-a[0])*(point[1]-a[1])/(b[1]-a[1])+a[0]) result=!result;
  }
  return result;
}
export function inPolygon(point,rings) {
  return inRing(point,rings[0]) && !rings.slice(1).some(hole=>inRing(point,hole));
}
export function segmentsIntersect(a,b,c,d) {
  const ab=sub(b,a),cd=sub(d,c),o1=cross(ab,sub(c,a)),o2=cross(ab,sub(d,a)),o3=cross(cd,sub(a,c)),o4=cross(cd,sub(b,c));
  if(((o1>EPS && o2<-EPS)||(o1<-EPS && o2>EPS)) && ((o3>EPS && o4<-EPS)||(o3<-EPS && o4>EPS))) return true;
  return onSegment(c,a,b)||onSegment(d,a,b)||onSegment(a,c,d)||onSegment(b,c,d);
}
export function intersects(rings,selection) {
  if(rings[0].some(p=>inRing(p,selection)) || selection.some(p=>inPolygon(p,rings))) return true;
  for(const ring of rings) for(let i=0;i<ring.length;i++) for(let j=0;j<selection.length;j++) {
    if(segmentsIntersect(ring[i],ring[(i+1)%ring.length],selection[j],selection[(j+1)%selection.length])) return true;
  }
  return false;
}
export function queryBuildings(buildings,selection) {
  const xs=selection.map(p=>p[0]),zs=selection.map(p=>p[1]),bounds=[Math.min(...xs),Math.min(...zs),Math.max(...xs),Math.max(...zs)];
  return buildings.filter(b=>b.bounds[0]<=bounds[2] && b.bounds[2]>=bounds[0] && b.bounds[1]<=bounds[3] && b.bounds[3]>=bounds[1] && b.polygons.some(rings=>intersects(rings,selection)));
}
export function summary(buildings) {
  const registered=buildings.filter(b=>b.kind==='registered' && b.height!==null),estimated=buildings.filter(b=>b.kind==='estimated' && b.height!==null);
  const values=registered.map(b=>b.height),histogram=[0,0,0,0];
  for(const building of [...registered,...estimated]) histogram[building.height<10?0:building.height<30?1:building.height<60?2:3]++;
  return {total:buildings.length,registered:registered.length,estimated:estimated.length,unknown:buildings.length-registered.length-estimated.length,max:values.length?Math.max(...values):null,mean:values.length?values.reduce((a,b)=>a+b,0)/values.length:null,histogram};
}

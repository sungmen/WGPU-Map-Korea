import {EARTH_CIRCUMFERENCE,mercator,metersToMercator,localToLngLat} from './projection.js';

const EARTH_RADIUS=EARTH_CIRCUMFERENCE/(2*Math.PI);
const MERCATOR_LATITUDE_LIMIT=85.0511287798066;
const RIBBON_COLOR=[1,.55,.12];
// The whole ribbon is bounded to 24,576 vertices (983,040 bytes). Long paths
// use a coarser spacing than `step`; each distinct input segment is retained.
export const MAX_MEASUREMENT_SEGMENTS=4096;

function coordinate(point,name='coordinate',latitudeLimit=90) {
  if(!Array.isArray(point)||point.length!==2||!Number.isFinite(point[0])||!Number.isFinite(point[1])) {
    throw new TypeError(`${name} must contain a finite longitude and latitude`);
  }
  if(Math.abs(point[0])>180||Math.abs(point[1])>latitudeLimit) {
    throw new RangeError(`${name} is outside the supported longitude/latitude range`);
  }
  return point;
}

function pointsArray(points,latitudeLimit=90) {
  if(!Array.isArray(points))throw new TypeError('points must be an array');
  for(let i=0;i<points.length;i++)coordinate(points[i],`points[${i}]`,latitudeLimit);
}

function wrappedDelta(value) {
  return value-Math.round(value);
}

// Great-circle distance, using the same mean Earth radius as the map projection.
// Normalize the longitude difference so a date-line crossing stays short.
export function distanceMeters(start,end) {
  coordinate(start,'start');coordinate(end,'end');
  const radians=Math.PI/180;
  const deltaLatitude=(end[1]-start[1])*radians;
  const deltaLongitude=wrappedDelta((end[0]-start[0])/360)*2*Math.PI;
  const a=Math.sin(deltaLatitude/2)**2+
    Math.cos(start[1]*radians)*Math.cos(end[1]*radians)*Math.sin(deltaLongitude/2)**2;
  const clamped=Math.min(1,Math.max(0,a));
  return 2*EARTH_RADIUS*Math.atan2(Math.sqrt(clamped),Math.sqrt(1-clamped));
}

export function pathDistance(points) {
  pointsArray(points);
  let distance=0;
  for(let i=1;i<points.length;i++)distance+=distanceMeters(points[i-1],points[i]);
  return distance;
}

export function formatDistance(distance) {
  if(!Number.isFinite(distance)||distance<0)throw new RangeError('distance must be finite and nonnegative');
  return distance<1000?`${Math.round(distance)} m`:`${(distance/1000).toFixed(2)} km`;
}

function finiteFloat(value,name) {
  if(!Number.isFinite(value)||!Number.isFinite(Math.fround(value))) {
    throw new RangeError(`${name} cannot be represented by a finite GPU float`);
  }
  return value;
}

export function measurementMesh(points,center,groundFn,{width=2,lift=1.5,step=30}={}) {
  pointsArray(points,MERCATOR_LATITUDE_LIMIT);
  coordinate([center?.lon,center?.lat],'center',MERCATOR_LATITUDE_LIMIT);
  if(typeof groundFn!=='function')throw new TypeError('groundFn must be a function');
  if(!Number.isFinite(width)||width<=0||!Number.isFinite(step)||step<=0||!Number.isFinite(lift)||lift<0) {
    throw new RangeError('width and step must be positive; lift must be nonnegative');
  }
  finiteFloat(width,'width');finiteFloat(lift,'lift');
  if(points.length<2)return new Float32Array();

  const origin=mercator(center.lon,center.lat),scale=metersToMercator(center.lat);
  // Unwrap successive longitudes before converting to local meters. This avoids
  // a full-world ribbon when the path crosses ±180°.
  const local=[];
  let previousWorldX=null,unwrappedWorldX=null;
  for(const [lon,lat] of points) {
    const world=mercator(lon,lat);
    unwrappedWorldX=previousWorldX===null
      ?origin.x+wrappedDelta(world.x-origin.x)
      :unwrappedWorldX+wrappedDelta(world.x-previousWorldX);
    local.push([(unwrappedWorldX-origin.x)/scale,(world.y-origin.y)/scale]);
    previousWorldX=world.x;
  }

  const edges=[];
  let totalLength=0,requestedSegments=0;
  for(let i=1;i<local.length;i++) {
    const start=local[i-1],end=local[i],dx=end[0]-start[0],dz=end[1]-start[1];
    const length=Math.hypot(dx,dz);
    if(length<1e-6)continue;
    const count=Math.min(MAX_MEASUREMENT_SEGMENTS,Math.max(1,Math.ceil(length/step)));
    edges.push({start,end,dx,dz,length,count});
    totalLength+=length;requestedSegments+=count;
  }
  if(edges.length>MAX_MEASUREMENT_SEGMENTS) {
    throw new RangeError(`A ribbon supports at most ${MAX_MEASUREMENT_SEGMENTS} distinct input segments`);
  }
  if(!edges.length)return new Float32Array();
  if(requestedSegments>MAX_MEASUREMENT_SEGMENTS) {
    const extraBudget=MAX_MEASUREMENT_SEGMENTS-edges.length;
    // One segment per input edge plus proportional subdivisions. Flooring keeps
    // the total under the cap without dropping the final edge of a long path.
    for(const edge of edges)edge.count=1+Math.floor(extraBudget*edge.length/totalLength);
  }

  const segmentCount=edges.reduce((sum,edge)=>sum+edge.count,0);
  const mesh=new Float32Array(segmentCount*6*10);
  let offset=0;
  function vertex(x,z) {
    const [unwrappedLon,lat]=localToLngLat(x,z,center);
    const lon=wrappedDelta(unwrappedLon/360)*360;
    const sampled=groundFn(lon,lat);
    const height=(Number.isFinite(sampled)?sampled:0)+lift;
    return [finiteFloat(x,'vertex X'),finiteFloat(height,'vertex height'),finiteFloat(z,'vertex Z')];
  }
  function append(point) {
    mesh.set([...point,0,1,0,...RIBBON_COLOR,0],offset);offset+=10;
  }
  for(const edge of edges) {
    const offsetX=-edge.dz/edge.length*width/2,offsetZ=edge.dx/edge.length*width/2;
    for(let i=0;i<edge.count;i++) {
      const t0=i/edge.count,t1=(i+1)/edge.count;
      const x0=edge.start[0]+edge.dx*t0,z0=edge.start[1]+edge.dz*t0;
      const x1=edge.start[0]+edge.dx*t1,z1=edge.start[1]+edge.dz*t1;
      const a=vertex(x0-offsetX,z0-offsetZ),b=vertex(x0+offsetX,z0+offsetZ);
      const c=vertex(x1-offsetX,z1-offsetZ),d=vertex(x1+offsetX,z1+offsetZ);
      append(a);append(b);append(c);append(c);append(b);append(d);
    }
  }
  return mesh;
}

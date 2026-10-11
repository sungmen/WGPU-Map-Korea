import test from 'node:test';
import assert from 'node:assert/strict';
import {distanceMeters,pathDistance,formatDistance,measurementMesh,MAX_MEASUREMENT_SEGMENTS} from '../dist/measurement.js';
import {EARTH_CIRCUMFERENCE,mercator,metersToMercator,localToLngLat} from '../dist/projection.js';

const center={lon:126.9779692,lat:37.5662952};
const origin=[center.lon,center.lat];
const close=(actual,expected,tolerance=1e-4)=>assert.ok(Math.abs(actual-expected)<tolerance,`${actual} ≠ ${expected}`);

test('Korean coordinates produce meter distances and repeated points stay at zero',()=>{
  close(distanceMeters(origin,[center.lon,center.lat+.001]),111.1950802335);
  close(distanceMeters(origin,[center.lon+.001,center.lat]),EARTH_CIRCUMFERENCE/360*.001*Math.cos(center.lat*Math.PI/180));
  assert.equal(distanceMeters(origin,origin),0);
  close(distanceMeters(origin,[center.lon+.001,center.lat]),distanceMeters([center.lon+.001,center.lat],origin));
});

test('antipodal, polar and date-line distances remain finite and use the short longitude crossing',()=>{
  close(distanceMeters([0,0],[180,0]),EARTH_CIRCUMFERENCE/2);
  close(distanceMeters([179.999,0],[-179.999,0]),222.390160467);
  assert.ok(distanceMeters([0,89.999],[180,89.999])<223);
  close(distanceMeters([45,-90],[-135,90]),EARTH_CIRCUMFERENCE/2);
  for(const end of [[179.999999,.000001],[180,0],[-179.999999,-.000001]]) {
    assert.ok(Number.isFinite(distanceMeters([0,0],end)));
  }
});

test('path totals preserve input and distance labels use meters or kilometers',()=>{
  const points=[origin,[center.lon,center.lat+.001],[center.lon+.001,center.lat+.001]];
  const before=structuredClone(points);
  close(pathDistance(points),distanceMeters(points[0],points[1])+distanceMeters(points[1],points[2]));
  assert.equal(pathDistance([]),0);assert.equal(pathDistance([origin]),0);
  assert.deepEqual(points,before);
  assert.equal(formatDistance(0),'0 m');assert.equal(formatDistance(111.195),'111 m');
  assert.equal(formatDistance(1000),'1.00 km');assert.equal(formatDistance(2345),'2.35 km');
});

test('ribbon triangles follow sampled ground plus lift in local meter coordinates',()=>{
  const points=[localToLngLat(0,0,center),localToLngLat(130,0,center)];
  const before=structuredClone(points),worldOrigin=mercator(center.lon,center.lat),scale=metersToMercator(center.lat);
  const ground=(lon,lat)=>{
    const point=mercator(lon,lat);
    return 32+(point.x-worldOrigin.x)/scale*.02+(point.y-worldOrigin.y)/scale*.01;
  };
  const mesh=measurementMesh(points,center,ground,{width:4,lift:2,step:50});
  assert.equal(mesh.length,3*6*10);
  assert.deepEqual(points,before);
  for(let i=0;i<mesh.length;i+=10) {
    const [x,y,z,nx,ny,nz,r,g,b,id]=mesh.slice(i,i+10);
    close(y,32+x*.02+z*.01+2);
    close(Math.abs(z),2);assert.deepEqual([nx,ny,nz],[0,1,0]);
    close(r,1);close(g,.55);close(b,.12);assert.equal(id,0);
  }
  for(let i=0;i<mesh.length;i+=30) {
    const a=mesh.slice(i,i+3),b=mesh.slice(i+10,i+13),c=mesh.slice(i+20,i+23);
    const crossY=(b[2]-a[2])*(c[0]-a[0])-(b[0]-a[0])*(c[2]-a[2]);
    assert.ok(crossY>0,'triangles face upward');
  }
});

test('missing terrain uses zero elevation and duplicates do not create zero-area triangles',()=>{
  const end=localToLngLat(10,0,center);
  for(const ground of [()=>null,()=>NaN,()=>Infinity]) {
    const mesh=measurementMesh([origin,origin,end,end],center,ground);
    assert.equal(mesh.length,60);
    for(let i=1;i<mesh.length;i+=10)close(mesh[i],1.5);
    assert.ok(mesh.every(Number.isFinite));
  }
  assert.equal(measurementMesh([],center,()=>0).length,0);
  assert.equal(measurementMesh([origin,origin],center,()=>0).length,0);
});

test('date-line ribbon stays local and terrain samples use wrapped geographic coordinates',()=>{
  const dateCenter={lon:179.999,lat:0},samples=[];
  const mesh=measurementMesh([[179.999,0],[-179.999,0]],dateCenter,(lon,lat)=>{
    samples.push([lon,lat]);return 12;
  });
  assert.ok(mesh.length>60&&mesh.length<600);
  for(let i=0;i<mesh.length;i+=10)assert.ok(Math.abs(mesh[i])<225);
  assert.ok(samples.every(([lon,lat])=>lon>=-180&&lon<=180&&Number.isFinite(lat)));
  assert.ok(samples.some(([lon])=>lon<0)&&samples.some(([lon])=>lon>0));
});

test('long or finely spaced ribbons stay bounded and keep the last segment',()=>{
  const points=[origin,localToLngLat(20000,0,center),localToLngLat(20000,10000,center)];
  const mesh=measurementMesh(points,center,()=>0,{step:.000001});
  assert.ok(mesh.length<=MAX_MEASUREMENT_SEGMENTS*60);
  assert.ok(mesh.length>MAX_MEASUREMENT_SEGMENTS*50);
  assert.ok(mesh.every(Number.isFinite));
  close(mesh.at(-8),10000,.01);
  const tooMany=Array.from({length:MAX_MEASUREMENT_SEGMENTS+2},(_,i)=>localToLngLat(i,0,center));
  assert.throws(()=>measurementMesh(tooMany,center,()=>0),/distinct input segments/);
});

test('invalid coordinates, mesh options and unrepresentable heights are rejected clearly',()=>{
  for(const points of [null,[null],[[NaN,0]],[[181,0]],[[0,91]],[[0,0,0]],[new Array(2)]]) {
    assert.throws(()=>pathDistance(points),/points|coordinate|range/);
  }
  assert.throws(()=>distanceMeters([0,0],[0,Infinity]),/finite/);
  for(const distance of [-1,NaN,Infinity])assert.throws(()=>formatDistance(distance),/nonnegative/);
  for(const options of [{width:0},{step:0},{lift:-1},{width:Infinity},{step:NaN},{width:Number.MAX_VALUE}]) {
    assert.throws(()=>measurementMesh([origin,localToLngLat(10,0,center)],center,()=>0,options),/positive|GPU float/);
  }
  assert.throws(()=>measurementMesh([[0,86],[0,85]],center,()=>0),/range/);
  assert.throws(()=>measurementMesh([origin],{lon:0,lat:90},()=>0),/range/);
  assert.throws(()=>measurementMesh([origin],center,null),/groundFn/);
  assert.throws(()=>measurementMesh([origin,localToLngLat(10,0,center)],center,()=>Number.MAX_VALUE),/vertex height/);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {MercatorCoordinate} from 'maplibre-gl';
import {mercator,metersToMercator,localToLngLat,overlayMatrix} from '../dist/projection.js';
const center={lon:126.9779692,lat:37.5662952};
const close=(a,b,tolerance=1e-10)=>assert.ok(Math.abs(a-b)<tolerance, `${a} ≠ ${b}`);
function multiply(matrix,point) {
  return [0,1,2,3].map(row=>point.reduce((sum,value,col)=>sum+value*matrix[col*4+row],0));
}
test('coordinates and meter height scale match the actual MapLibre provider',()=>{
  for(const [lon,lat] of [[center.lon,center.lat],[126.98,37.57],[126.5,33.5]]) {
    const expected=MercatorCoordinate.fromLngLat([lon,lat],100),actual=mercator(lon,lat);
    close(actual.x,expected.x);close(actual.y,expected.y);
    close(metersToMercator(lat)*100,expected.z,1e-14);
  }
});
test('local footprint positions roundtrip through MapLibre without a projection mismatch',()=>{
  const origin=MercatorCoordinate.fromLngLat([center.lon,center.lat]);
  for(const [x,z] of [[0,0],[-1100,1100],[1100,-1100],[235.3,-914.7]]) {
    const expected=new MercatorCoordinate(origin.x+x*origin.meterInMercatorCoordinateUnits(),origin.y+z*origin.meterInMercatorCoordinateUnits()).toLngLat();
    const actual=localToLngLat(x,z,center);
    close(actual[0],expected.lng);close(actual[1],expected.lat);
  }
});
test('camera composition preserves world location and converts the depth convention',()=>{
  // An independent world-to-clip matrix with camera translation and mixed axes.
  const base=new Float64Array([1e6,2e5,3e5,1e5,-2e5,8e5,-4e5,2e5,3e5,-1e5,7e5,0,-700000,-400000,0,1000000]);
  const local=overlayMatrix(base,center),scale=metersToMercator(center.lat),origin=mercator(center.lon,center.lat);
  for(const [x,height,z] of [[0,0,0],[950,119,-500],[-1100,0,1100]]) {
    const expected=multiply(base,[origin.x+x*scale,origin.y+z*scale,height*scale,1]);
    const actual=multiply(local,[x,height,z,1]);
    close(actual[0]/actual[3],expected[0]/expected[3],1e-6);
    close(actual[1]/actual[3],expected[1]/expected[3],1e-6);
    close(actual[2]/actual[3],(expected[2]/expected[3]+1)/2,1e-6);
  }
});

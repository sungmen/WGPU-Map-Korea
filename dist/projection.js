// Normalized Web Mercator, compatible with MapLibre's MercatorCoordinate.
export const EARTH_CIRCUMFERENCE = 2 * Math.PI * 6371008.8;
export function mercator(lon,lat) {
  const rad=lat*Math.PI/180;
  return {x:(lon+180)/360,y:(1-Math.log(Math.tan(Math.PI/4+rad/2))/Math.PI)/2};
}
export function metersToMercator(lat) {
  return 1/(EARTH_CIRCUMFERENCE*Math.cos(lat*Math.PI/180));
}
export function localToLngLat(x,z,center) {
  const origin=mercator(center.lon,center.lat),scale=metersToMercator(center.lat);
  return [(origin.x+x*scale)*360-180,Math.atan(Math.sinh(Math.PI*(1-2*(origin.y+z*scale))))*180/Math.PI];
}
// Compose in Float64 before uploading a local Float32 matrix: do not put global
// Mercator positions in Float32 vertex buffers. X=east, Y=up, Z=south.
export function overlayMatrix(mapMatrix,center) {
  const {x,y}=mercator(center.lon,center.lat),s=metersToMercator(center.lat);
  const result=new Float32Array(16);
  for(let row=0;row<4;row++) {
    result[row]=mapMatrix[row]*s;
    result[4+row]=mapMatrix[8+row]*s;
    result[8+row]=mapMatrix[4+row]*s;
    result[12+row]=mapMatrix[row]*x+mapMatrix[4+row]*y+mapMatrix[12+row];
  }
  // OpenGL clip Z [-W,+W] -> WebGPU clip Z [0,+W].
  for(let col=0;col<4;col++)result[col*4+2]=(result[col*4+2]+result[col*4+3])*.5;
  return result;
}

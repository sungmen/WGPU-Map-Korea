// Match the terrain fragment shader. Angles describe inclination of the
// surface plane, so the direction (up or down) of its normal does not matter.
export const SLOPE_STOPS=Object.freeze([
  Object.freeze({degrees:0,color:Object.freeze([.18,.64,.36])}),
  Object.freeze({degrees:15,color:Object.freeze([.98,.83,.20])}),
  Object.freeze({degrees:30,color:Object.freeze([.98,.46,.16])}),
  Object.freeze({degrees:45,color:Object.freeze([.87,.15,.19])})
]);

export function slopeDegrees(normal) {
  if(!normal||normal.length<3)return 0;
  const [x,y,z]=normal;
  if(![x,y,z].every(Number.isFinite))return 0;
  // Scaling first keeps extremely small or large unnormalized inputs stable.
  const scale=Math.max(Math.abs(x),Math.abs(y),Math.abs(z));
  if(scale===0)return 0;
  return Math.atan2(Math.hypot(x/scale,z/scale),Math.abs(y/scale))*180/Math.PI;
}

export function slopeColor(normal) {
  const degrees=slopeDegrees(normal);
  for(let index=1;index<SLOPE_STOPS.length;index++) {
    const start=SLOPE_STOPS[index-1],end=SLOPE_STOPS[index];
    if(degrees<=end.degrees) {
      const amount=(degrees-start.degrees)/(end.degrees-start.degrees);
      return start.color.map((value,channel)=>value+(end.color[channel]-value)*amount);
    }
  }
  return [...SLOPE_STOPS.at(-1).color];
}

// City surfaces precede contour triangles in the retained GPU mesh. A draw
// limit changes visibility without rebuilding or uploading that mesh again.
export function surfaceVertexCount(layer,contours=true) {
  const mesh=layer?.uploadedMesh??layer?.flatMesh??layer?.mesh;
  if(!Number.isSafeInteger(mesh?.length)||mesh.length<0)return 0;
  const full=Math.floor(mesh.length/30)*3; // ten floats per vertex; three per triangle
  const surface=layer.metadata?.surface_vertex_count;
  if(layer.id==='city'&&!contours&&Number.isSafeInteger(surface)&&surface>=0)
    return Math.min(full,Math.floor(surface/3)*3);
  return full;
}

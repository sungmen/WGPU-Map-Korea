import {mercator,metersToMercator} from './projection.js';

export function urbanWeight(x,z,metadata) {
  const distance=Math.min(metadata.extent_m-Math.abs(x),metadata.extent_m-Math.abs(z));
  const t=Math.max(0,Math.min(1,distance/metadata.edge_blend_m));
  return t*t*(3-2*t);
}
export function cityCoordinates(lon,lat,metadata) {
  const origin=mercator(metadata.origin.lon,metadata.origin.lat),point=mercator(lon,lat);
  const scale=metersToMercator(metadata.origin.lat);
  return [(point.x-origin.x)/scale,(point.y-origin.y)/scale];
}
export function urbanHeight(x,z,metadata,citySampler,surfaceSampler,regionalTerrain) {
  const weight=urbanWeight(x,z,metadata),estimate=citySampler.local(x,z);
  const original=regionalTerrain?(surfaceSampler?.local(x,z)??0):0;
  return original*(1-weight)+(estimate??0)*weight;
}
export function urbanSurfaceMesh(layer,metadata,citySampler,surfaceSampler,regionalTerrain) {
  const mesh=layer.flatMesh.slice();
  const height=(x,z)=>urbanHeight(x,z,metadata,citySampler,surfaceSampler,regionalTerrain);
  for(let offset=0;offset<mesh.length;offset+=10) {
    const x=mesh[offset],z=mesh[offset+2],weight=urbanWeight(x,z,metadata);
    if(layer.id==='terrain'&&weight===0)continue;
    const contour=mesh[offset+9]===-3;
    mesh[offset+1]=height(x,z)+(contour?.35:0);
    if(!contour) {
      const dx=(height(x+15,z)-height(x-15,z))/30,dz=(height(x,z+15)-height(x,z-15))/30;
      const length=Math.hypot(dx,1,dz);
      mesh[offset+3]=-dx/length;mesh[offset+4]=1/length;mesh[offset+5]=-dz/length;
    }
  }
  return mesh;
}

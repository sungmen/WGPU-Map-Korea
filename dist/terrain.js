import {mercator,metersToMercator} from './projection.js';

export function createTerrainSampler(metadata,heights) {
  const {grid_size:size,grid_step_m:step,extent_m:extent,origin}=metadata;
  if(heights.length!==size*size)throw new Error('Terrain grid size mismatch');
  const center=mercator(origin.lon,origin.lat),scale=metersToMercator(origin.lat);
  function local(x,z) {
    if(!Number.isFinite(x)||!Number.isFinite(z)||Math.abs(x)>extent||Math.abs(z)>extent)return null;
    const col=(x+extent)/step,row=(z+extent)/step;
    const x0=Math.min(Math.floor(col),size-2),z0=Math.min(Math.floor(row),size-2);
    const fx=col-x0,fz=row-z0;
    const a=heights[z0*size+x0],b=heights[z0*size+x0+1],c=heights[(z0+1)*size+x0],d=heights[(z0+1)*size+x0+1];
    if(![a,b,c,d].every(Number.isFinite))return null;
    return a*(1-fx)*(1-fz)+b*fx*(1-fz)+c*(1-fx)*fz+d*fx*fz;
  }
  function geographic(lon,lat) {
    const point=mercator(lon,lat);
    return local((point.x-center.x)/scale,(point.y-center.y)/scale);
  }
  // A local lower envelope helps avoid adding rooftop DSM heights to buildings.
  // It remains an estimate; this does not turn the surface raster into a DTM.
  function estimatedGround(x,z) {
    const samples=[];
    for(let dx=-120;dx<=120;dx+=60)for(let dz=-120;dz<=120;dz+=60) {
      const value=local(x+dx,z+dz);if(value!==null)samples.push(value);
    }
    return samples.length?Math.min(...samples):0;
  }
  return {local,geographic,estimatedGround};
}

export function elevateMesh(layer,sampler) {
  const mesh=layer.flatMesh.slice();
  const bases=new Map();
  if(layer.id==='buildings') {
    for(const building of layer.metadata.buildings) {
      const [x0,z0,x1,z1]=building.bounds;
      bases.set(building.id,sampler.estimatedGround((x0+x1)/2,(z0+z1)/2));
    }
  }
  for(let offset=0;offset<mesh.length;offset+=10) {
    // Subway relative heights already refer to reference-station ground (21.42 m).
    const base=bases.get(mesh[offset+9])??0;
    // Ground-contact vertices follow the surface; each roof keeps its original height and shape.
    const footing=layer.id==='buildings'&&Math.abs(mesh[offset+1])<.001&&sampler.local
      ?(sampler.local(mesh[offset],mesh[offset+2])??base):base;
    mesh[offset+1]+=layer.id==='subway'?21.42:footing;
  }
  return mesh;
}

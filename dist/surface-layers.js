import {elevateMesh} from './terrain.js';
import {urbanWeight,urbanHeight,urbanSurfaceMesh} from './city.js';

// Upload geometry for the current ground before revealing a selected layer.
// Selection order and asynchronous data arrival use the same synchronization path.
export function syncSurfaceLayers(layers,renderer,{regional,urban,cityMetadata,citySampler,terrainSampler}) {
  const ground=(x,z)=>urban&&urbanWeight(x,z,cityMetadata)>0
    ?urbanHeight(x,z,cityMetadata,citySampler,terrainSampler,regional)
    :regional?terrainSampler.estimatedGround(x,z):0;
  for(const layer of layers.filter(layer=>layer.state==='ready')) {
    const key=Number(regional)+'-'+Number(urban);
    layer.variants??=new Map();
    if(!layer.variants.has(key)) {
      let mesh=layer.flatMesh;
      if(urban&&(layer.id==='city'||layer.id==='terrain'))
        mesh=urbanSurfaceMesh(layer,cityMetadata,citySampler,terrainSampler,regional);
      if((regional||urban)&&(layer.id==='buildings'||layer.id==='subway'))
        mesh=elevateMesh(layer,{estimatedGround:ground,local:ground});
      layer.variants.set(key,mesh);
    }
    const mesh=layer.variants.get(key);
    if(layer.uploadedRenderer!==renderer||layer.uploadedMesh!==mesh) {
      renderer.upload_layer(layer.gpuId,mesh,layer.opacity,layer.emissive);
      layer.uploadedRenderer=renderer;
      layer.uploadedMesh=mesh;
      layer.meshUploaded=true;
    }
    renderer.set_layer_group?.(layer.gpuId,layer.id==='subway'?20:layer.id==='terrain'||layer.id==='city'||layer.id==='buildings'?0:layer.gpuId);
    renderer.set_layer_visible(layer.gpuId,layer.selected);
  }
}

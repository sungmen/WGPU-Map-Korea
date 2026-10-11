// Add future 3D data as another entry. Meshes share a camera, not selection or depth.
export const LAYER_DEFINITIONS=[
  {id:'terrain',gpuId:0,label:'산·지형',icon:'△',color:'#36865d',detail:'실제 고도 · 높이 배율 1×',
    meshUrl:'./data/terrain.bin',metadataUrl:'./data/terrain.json',opacity:.18,emissive:false},
  {id:'city',gpuId:5,label:'도시 지형',icon:'▦',color:'#3d9b9b',detail:'지면 추정 · 5m 등고선',
    meshUrl:'./data/city.bin',metadataUrl:'./data/city.json',opacity:.24,emissive:false},
  {id:'buildings',gpuId:10,label:'건물',icon:'▥',color:'#6c7f91',detail:'입체 건물',
    meshUrl:'./data/scene.bin',metadataUrl:'./data/local.json',opacity:.8,emissive:false},
  {id:'subway',gpuId:20,label:'지하철 · 5호선',icon:'5',color:'#a661f5',detail:'역간 높이 보간',
    meshUrl:'./data/subway.bin',metadataUrl:'./data/subway.json',opacity:1,emissive:true}
];
export function createLayerStates(definitions=LAYER_DEFINITIONS) {
  return definitions.map(definition=>({...definition,selected:true,state:'loading',metadata:null}));
}
export function selectLayer(layers,id,selected) {
  const layer=layers.find(layer=>layer.id===id);
  if(!layer)throw new Error('Unknown 3D layer: '+id);
  layer.selected=Boolean(selected);
  return layer;
}

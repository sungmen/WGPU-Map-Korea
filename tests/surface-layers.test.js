import test from 'node:test';
import assert from 'node:assert/strict';
import {createLayerStates,selectLayer} from '../dist/layers.js';
import {createTerrainSampler} from '../dist/terrain.js';
import {syncSurfaceLayers} from '../dist/surface-layers.js';
const cityMetadata={extent_m:10,edge_blend_m:2,grid_size:3,grid_step_m:10,origin:{lon:127,lat:37}};
const citySampler=createTerrainSampler(cityMetadata,new Float32Array([20,22,24,24,26,28,28,30,32]));
const flat=new Float32Array([-2,0,-2,0,1,0,1,1,1,1, 2,9,2,0,1,0,1,1,1,1]);
function mockRenderer() {
  const calls=[],meshes=new Map(),visibility=new Map();
  const renderer={
    upload_layer(id,mesh){calls.push(['upload',id]);meshes.set(id,mesh);},
    set_layer_visible(id,value){
      assert.ok(meshes.has(id),'geometry must be uploaded before its visibility is set');
      calls.push(['visible',id,value]);visibility.set(id,value);
    }
  };
  const uploadCount=()=>calls.filter(([operation])=>operation==='upload').length;
  return {renderer,calls,meshes,visibility,uploadCount};
}
function scene() {
  const layers=createLayerStates([{id:'city',gpuId:5,opacity:.24},{id:'buildings',gpuId:10,opacity:.8},{id:'subway',gpuId:20,opacity:1}]);
  layers.forEach(layer=>{layer.state='ready';layer.flatMesh=flat;layer.metadata={buildings:[{id:1,bounds:[-2,-2,2,2]}]};layer.selected=false;});
  const target=mockRenderer();
  const sync=(options={},renderer=target.renderer)=>syncSurfaceLayers(layers,renderer,{regional:false,urban:layers[0].selected&&layers[0].state==='ready',cityMetadata,citySampler,terrainSampler:null,...options});
  return {layers,...target,sync};
}
function assertGrounded(s) {
  assert.equal(s.visibility.get(10),true);
  const mesh=s.meshes.get(10);
  assert.ok(Math.abs(mesh[1]-citySampler.local(-2,-2))<.0001);
  assert.equal(mesh[11],35);
  assert.equal(flat[1],0);assert.equal(flat[11],9);
}
test('city-first and building-first selections place the same building on urban ground',()=>{
  for(const order of [['city','buildings'],['buildings','city']]) {
    const s=scene();
    for(const id of order){selectLayer(s.layers,id,true);s.sync();}
    assertGrounded(s);
    const uploads=s.uploadCount();
    selectLayer(s.layers,'buildings',false);s.sync();assert.equal(s.visibility.get(10),false);
    selectLayer(s.layers,'buildings',true);s.sync();assertGrounded(s);
    assert.equal(s.uploadCount(),uploads,'building visibility changes reuse the grounded GPU mesh');
    assert.equal(s.layers[0].selected,true);assert.equal(s.layers[2].selected,false);
  }
});
test('repeated synchronization and independent building/subway selections reuse GPU geometry',()=>{
  const s=scene();s.sync();
  assert.equal(s.uploadCount(),3);
  const initialMeshes=new Map(s.meshes);
  s.sync();
  selectLayer(s.layers,'buildings',true);s.sync();
  selectLayer(s.layers,'subway',true);s.sync();
  selectLayer(s.layers,'subway',false);s.sync();
  assert.equal(s.uploadCount(),3);
  assert.equal(s.visibility.get(10),true);assert.equal(s.visibility.get(20),false);
  assert.equal(s.layers[0].selected,false);assert.equal(s.layers[1].selected,true);
  for(const [id,mesh] of initialMeshes)assert.equal(s.meshes.get(id),mesh);
  assert.ok(s.layers.every(layer=>layer.meshUploaded));
});
test('a replacement renderer receives each cached mesh before applying visibility',()=>{
  const s=scene();selectLayer(s.layers,'city',true);selectLayer(s.layers,'buildings',true);s.sync();
  const replacement=mockRenderer();
  s.sync({},replacement.renderer);
  assert.equal(replacement.uploadCount(),3);
  for(const [id,mesh] of s.meshes)assert.equal(replacement.meshes.get(id),mesh);
  assert.equal(replacement.visibility.get(5),true);
  assert.equal(replacement.visibility.get(10),true);
  assert.equal(replacement.visibility.get(20),false);
  s.sync({},replacement.renderer);assert.equal(replacement.uploadCount(),3);
});
test('changing the terrain uploads changed geometry and returning to a cached variant restores it',()=>{
  const s=scene();selectLayer(s.layers,'buildings',true);s.sync();
  const terrainSampler={local:()=>40,estimatedGround:()=>40};
  s.sync({regional:true,terrainSampler});
  const elevated=s.meshes.get(10);
  assert.notEqual(elevated,flat);assert.equal(elevated[1],40);assert.equal(elevated[11],49);
  assert.equal(s.uploadCount(),5,'unchanged city geometry is reused while building and subway change');
  s.sync({regional:true,terrainSampler});assert.equal(s.uploadCount(),5);
  s.sync();assert.equal(s.meshes.get(10),flat);assert.equal(s.uploadCount(),7);
  s.sync({regional:true,terrainSampler});
  assert.equal(s.meshes.get(10),elevated,'CPU geometry variants remain cached');
  assert.equal(s.uploadCount(),9,'a cached variant must still replace different GPU geometry');
  assert.equal(s.visibility.get(10),true);assert.equal(s.visibility.get(20),false);
  assert.equal(flat[1],0);assert.equal(flat[11],9);
});
test('late urban data elevates an already selected building and disabling it restores flat geometry',()=>{
  const s=scene();s.layers[0].state='loading';
  selectLayer(s.layers,'city',true);selectLayer(s.layers,'buildings',true);s.sync();
  assert.equal(s.meshes.get(10)[1],0);assert.equal(s.meshes.has(5),false);
  s.layers[0].state='ready';s.sync();assertGrounded(s);
  selectLayer(s.layers,'city',false);s.sync();
  assert.equal(s.meshes.get(10),flat);assert.equal(s.visibility.get(10),true);
  selectLayer(s.layers,'city',true);s.sync();assertGrounded(s);
});

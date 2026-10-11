import test from 'node:test';
import assert from 'node:assert/strict';
import {createLayerStates,selectLayer} from '../dist/layers.js';
import {createTerrainSampler} from '../dist/terrain.js';
import {syncSurfaceLayers} from '../dist/surface-layers.js';
const cityMetadata={extent_m:10,edge_blend_m:2,grid_size:3,grid_step_m:10,origin:{lon:127,lat:37}};
const citySampler=createTerrainSampler(cityMetadata,new Float32Array([20,22,24,24,26,28,28,30,32]));
const flat=new Float32Array([-2,0,-2,0,1,0,1,1,1,1, 2,9,2,0,1,0,1,1,1,1]);
function scene() {
  const layers=createLayerStates([{id:'city',gpuId:5,opacity:.24},{id:'buildings',gpuId:10,opacity:.8},{id:'subway',gpuId:20,opacity:1}]);
  layers.forEach(layer=>{layer.state='ready';layer.flatMesh=flat;layer.metadata={buildings:[{id:1,bounds:[-2,-2,2,2]}]};layer.selected=false;});
  const calls=[],meshes=new Map(),visibility=new Map();
  const renderer={upload_layer(id,mesh){calls.push(['upload',id]);meshes.set(id,mesh);},set_layer_visible(id,value){calls.push(['visible',id,value]);visibility.set(id,value);}};
  const sync=()=>syncSurfaceLayers(layers,renderer,{regional:false,urban:layers[0].selected&&layers[0].state==='ready',cityMetadata,citySampler,terrainSampler:null});
  return {layers,renderer,calls,meshes,visibility,sync};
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
    for(let i=0;i<s.calls.length;i+=2) {
      assert.equal(s.calls[i][0],'upload');assert.equal(s.calls[i+1][0],'visible');
      assert.equal(s.calls[i][1],s.calls[i+1][1]);
    }
    selectLayer(s.layers,'buildings',false);s.sync();assert.equal(s.visibility.get(10),false);
    selectLayer(s.layers,'buildings',true);s.sync();assertGrounded(s);
    assert.equal(s.layers[0].selected,true);assert.equal(s.layers[2].selected,false);
  }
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

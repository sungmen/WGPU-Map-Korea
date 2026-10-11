import test from 'node:test';
import assert from 'node:assert/strict';
import {createLayerStates,selectLayer,LAYER_DEFINITIONS} from '../dist/layers.js';

test('every building/subway selection combination remains independently selectable',()=>{
  const layers=createLayerStates(LAYER_DEFINITIONS.filter(layer=>['buildings','subway'].includes(layer.id)));
  for(const [buildings,subway] of [[true,true],[false,true],[false,false],[true,false],[true,true]]) {
    selectLayer(layers,'buildings',buildings);
    selectLayer(layers,'subway',subway);
    assert.deepEqual(layers.map(layer=>layer.selected),[buildings,subway]);
  }
});

test('a future layer can join existing selections without changing their configuration',()=>{
  const definitions=LAYER_DEFINITIONS.filter(layer=>['buildings','subway'].includes(layer.id));
  const layers=createLayerStates([...definitions,{id:'roads',gpuId:30,opacity:.6}]);
  selectLayer(layers,'subway',false);
  selectLayer(layers,'roads',false);
  selectLayer(layers,'roads',true);
  assert.deepEqual(layers.map(layer=>layer.selected),[true,false,true]);
  assert.equal(layers[0].opacity,.8);
  assert.equal(layers[1].opacity,1);
  assert.equal(layers[2].opacity,.6);
  assert.deepEqual(createLayerStates(definitions).map(layer=>layer.selected),[true,true]);
});

test('terrain, building, and subway support all sixteen combinations without cancelling one another',()=>{
  const layers=createLayerStates();
  for(let flags=0;flags<16;flags++) {
    layers.forEach((layer,index)=>selectLayer(layers,layer.id,Boolean(flags&(1<<index))));
    assert.deepEqual(layers.map(layer=>layer.selected),[0,1,2,3].map(index=>Boolean(flags&(1<<index))));
  }
});

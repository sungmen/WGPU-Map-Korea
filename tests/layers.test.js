import test from 'node:test';
import assert from 'node:assert/strict';
import {createLayerStates,selectLayer,LAYER_DEFINITIONS} from '../dist/layers.js';

test('every building/subway selection combination remains independently selectable',()=>{
  const layers=createLayerStates();
  for(const [buildings,subway] of [[true,true],[false,true],[false,false],[true,false],[true,true]]) {
    selectLayer(layers,'buildings',buildings);
    selectLayer(layers,'subway',subway);
    assert.deepEqual(layers.map(layer=>layer.selected),[buildings,subway]);
  }
});

test('a future layer can join existing selections without changing their configuration',()=>{
  const layers=createLayerStates([...LAYER_DEFINITIONS,{id:'roads',gpuId:2,opacity:.6}]);
  selectLayer(layers,'subway',false);
  selectLayer(layers,'roads',false);
  selectLayer(layers,'roads',true);
  assert.deepEqual(layers.map(layer=>layer.selected),[true,false,true]);
  assert.equal(layers[0].opacity,.8);
  assert.equal(layers[1].opacity,1);
  assert.equal(layers[2].opacity,.6);
  assert.deepEqual(createLayerStates().map(layer=>layer.selected),[true,true]);
});

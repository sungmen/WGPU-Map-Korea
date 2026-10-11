import test from 'node:test';
import assert from 'node:assert/strict';
import {installMapSources} from '../dist/beta_2/map-sources.js';
function mockMap(){
  const sources=new Map(),layers=new Map(),calls=[];
  return {sources,layers,calls,getSource:id=>sources.get(id),getLayer:id=>layers.get(id),
    addSource(id,spec){calls.push(['source',id]);sources.set(id,spec);},
    addLayer(spec,beforeId){calls.push(['layer',spec.id,beforeId]);layers.set(spec.id,spec);}};
}
const specs={sources:{dem:{type:'raster-dem'},boundary:{type:'geojson'}},layers:[{id:'boundary-line',type:'line',source:'boundary'}],beforeId:'overlay'};
test('initial map setup installs sources before layers and later calls preserve existing settings',()=>{
  const map=mockMap();installMapSources(map,specs);assert.deepEqual(map.calls,[['source','dem'],['source','boundary'],['layer','boundary-line','overlay']]);
  const original=map.sources.get('dem');installMapSources(map,{...specs,sources:{dem:{type:'replacement'},boundary:{type:'replacement'}}});
  assert.equal(map.sources.get('dem'),original);assert.equal(map.calls.length,3);
});
test('a source failure can retry and complete the missing source and layer without recreating prior sources',()=>{
  const map=mockMap(),add=map.addSource;let fail=true;
  map.addSource=function(id,spec){if(id==='boundary'&&fail){fail=false;throw new Error('source installation failed');}add.call(this,id,spec);};
  assert.throws(()=>installMapSources(map,specs),/installation/);assert.equal(map.sources.size,1);assert.equal(map.layers.size,0);
  installMapSources(map,specs);assert.equal(map.sources.size,2);assert.equal(map.layers.size,1);assert.equal(map.calls.filter(call=>call[1]==='dem').length,1);
});
test('a layer failure retries only the missing layer while preserving all installed sources',()=>{
  const map=mockMap(),add=map.addLayer;let fail=true;
  map.addLayer=function(spec,before){if(fail){fail=false;throw new Error('layer installation failed');}add.call(this,spec,before);};
  assert.throws(()=>installMapSources(map,specs),/installation/);assert.equal(map.sources.size,2);assert.equal(map.layers.size,0);
  installMapSources(map,specs);assert.equal(map.layers.size,1);assert.equal(map.calls.filter(call=>call[0]==='source').length,2);
});

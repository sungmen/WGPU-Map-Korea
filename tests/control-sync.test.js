import test from 'node:test';
import assert from 'node:assert/strict';
import {createMapControlSync} from '../dist/beta_3/control-sync.js';
function harness(initialOverrides) {
  const nodes=new Map(),queued=[],cancelled=[],scope={disposed:false},applied=[];
  const state={layers:{ground:true,buildings:true,subway:false},opacity:{ground:.18,buildings:.92,subway:1},
    slope:false,quality:'balanced',pitch:60,background:'normal'};
  const query=id=>{if(!nodes.has(id))nodes.set(id,{value:'',checked:Boolean(state.layers[id.slice(1)]),hidden:false,textContent:'',attributes:{},classes:new Set(),
    classList:{toggle(name,enabled){const node=nodes.get(id);if(enabled)node.classes.add(name);else node.classes.delete(name);}},
    setAttribute(name,value){this.attributes[name]=value;}});return nodes.get(id);};
  const controls=createMapControlSync({query,getState:()=>state,scope,initialOverrides,apply:value=>{
    applied.push(value);for(const [id,p] of Object.entries(value.transparency))state.opacity[id]=1-p/100;
    state.layers=value.layers;state.slope=value.slope;state.quality=value.quality;state.pitch=value.pitch;
  },schedule:fn=>{queued.push(fn);return queued.length;},cancel:id=>cancelled.push(id)});
  return {nodes,query,queued,cancelled,scope,applied,state,controls};
}
test('fresh history document applies late restored controls and aligns values, labels and view buttons',()=>{
  const h=harness();h.controls.pageshow({persisted:false});
  // Restoration occurs after event dispatch, before the scheduled adapter.
  for(const [id,value] of Object.entries({'ground-opacity':'40','buildings-opacity':'85','subway-opacity':'25',pitch:'0',quality:'sharp'}))h.query('#'+id).value=value;
  h.query('#ground').checked=false;h.query('#subway').checked=true;h.query('#slope').checked=true;
  h.queued.shift()();assert.equal(h.applied.length,1);
  assert.deepEqual(h.state.layers,{ground:false,buildings:true,subway:true});assert.equal(h.state.slope,true);
  assert.ok(Math.abs(h.state.opacity.buildings-.15)<1e-12);assert.equal(h.state.pitch,0);assert.equal(h.state.quality,'sharp');
  for(const [id,value] of [['ground',40],['buildings',85],['subway',25]]){
    assert.equal(h.query('#'+id+'-opacity').value,String(value));assert.equal(h.query('#'+id+'-opacity-value').textContent,value+'%');
    assert.equal(h.query('#'+id).checked,h.state.layers[id]);
  }
  assert.equal(h.query('#pitch-value').value,'0°');assert.equal(h.query('#flat').attributes['aria-pressed'],'true');
  assert.equal(h.query('#tilt').attributes['aria-pressed'],'false');assert.equal(h.query('#slope-legend').hidden,true);
  assert.equal(h.query('#elevation-legend').hidden,true);
});
test('persisted page retains current app settings and only redraws controls',()=>{
  const h=harness();h.state.opacity={ground:.5,buildings:.25,subway:.75};h.state.pitch=35;
  h.state.quality='economy';h.state.background='satellite';h.state.layers={ground:false,buildings:false,subway:true};
  h.controls.pageshow({persisted:true});h.query('#buildings-opacity').value='99';h.query('#pitch').value='0';
  h.query('#ground').checked=true;h.query('#subway').checked=false;h.query('#slope').checked=true;h.queued.shift()();
  assert.equal(h.applied.length,0);assert.equal(h.query('#buildings-opacity').value,'75');assert.equal(h.query('#buildings-opacity-value').textContent,'75%');
  assert.equal(h.query('#pitch').value,'35');assert.equal(h.query('#pitch-value').value,'35°');assert.equal(h.query('#quality').value,'economy');
  assert.equal(h.query('#ground').checked,false);assert.equal(h.query('#subway').checked,true);assert.equal(h.query('#slope').checked,false);
  assert.equal(h.query('#satellite').attributes['aria-pressed'],'true');assert.equal(h.query('#normal').attributes['aria-pressed'],'false');
});
test('shared pitch and visibility override fresh form restoration while BFCache keeps later changes',()=>{
  const h=harness({layers:{ground:false,buildings:false},slope:false,pitch:0});
  h.controls.pageshow();
  h.query('#ground').checked=true;h.query('#buildings').checked=true;h.query('#subway').checked=true;
  h.query('#slope').checked=true;h.query('#pitch').value='50';h.query('#quality').value='sharp';h.query('#ground-opacity').value='42';
  h.queued.shift()();
  assert.deepEqual(h.applied[0],{layers:{ground:false,buildings:false,subway:true},
    transparency:{ground:42,buildings:8,subway:0},slope:false,quality:'sharp',pitch:0});
  assert.equal(h.query('#ground').checked,false);assert.equal(h.query('#pitch').value,'0');

  h.state.layers.ground=true;h.state.slope=true;h.state.pitch=35;
  h.controls.pageshow({persisted:true});h.queued.shift()();
  assert.equal(h.applied.length,1);assert.equal(h.query('#ground').checked,true);
  assert.equal(h.query('#slope').checked,true);assert.equal(h.query('#pitch').value,'35');
  assert.equal(h.query('#elevation-legend').hidden,true);assert.equal(h.query('#slope-legend').hidden,false);
  h.state.slope=false;h.controls.sync();
  assert.equal(h.query('#elevation-legend').hidden,false);assert.equal(h.query('#slope-legend').hidden,true);
});
test('invalid restored values use existing app settings instead of submitting invalid GPU or camera settings',()=>{
  const h=harness();for(const [id,value] of [['ground-opacity','101'],['buildings-opacity','NaN'],['subway-opacity',''],['pitch','81'],['quality','unknown']])h.query('#'+id).value=value;
  h.controls.pageshow();h.queued.shift()();assert.deepEqual(h.applied[0],{
    layers:{ground:true,buildings:true,subway:false},transparency:{ground:82,buildings:8,subway:0},
    slope:false,quality:'balanced',pitch:60
  });
});
test('closed scope and disposed adapter ignore pageshow and late scheduled work',()=>{
  const h=harness();h.controls.pageshow();h.scope.disposed=true;h.queued.shift()();
  assert.equal(h.controls.pageshow(),false);assert.equal(h.controls.sync(),false);assert.equal(h.applied.length,0);assert.equal(h.nodes.size,0);
  const next=harness();next.controls.pageshow();next.controls.dispose();next.controls.dispose();
  assert.deepEqual(next.cancelled,[1]);next.queued.shift()();assert.equal(next.applied.length,0);assert.equal(next.controls.pageshow({persisted:true}),false);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {MOTION_PLAN_MS,createFrameCamera,createPlanScheduler} from '../dist/beta_3/camera-frame.js';

const sample=(position=0)=>({bounds:[position,0,position+1,1],zoom:15+position/10,
  matrix:[1,0,0,0,0,1,0,0,0,0,1,0,position,0,0,1],width:1920,height:1080});

test('moveend before render cannot plan new bounds with the previous projection',()=>{
  const camera=createFrameCamera(),plans=[];
  const plan=()=>{const view=camera.current();if(!view)return;plans.push(view);camera.markPlanned(view.cameraRevision);};
  const first=camera.capture(sample());plan();assert.equal(camera.needsPlan,false);
  camera.invalidate(); // move, while the previous custom-render matrix exists
  camera.invalidate(); // synchronous moveend precedes the next render
  plan();assert.equal(plans.length,1);assert.equal(camera.current(),null);
  const next=camera.capture(sample(2));assert.equal(camera.needsPlan,true);plan();
  assert.equal(plans.length,2);assert.equal(camera.needsPlan,false);
  assert.deepEqual(next.bounds,[2,0,3,1]);assert.equal(next.matrix[12],2);
  assert.ok(next.cameraRevision>first.cameraRevision);
});

test('a pending throttled plan uses the most recent complete rendered camera',()=>{
  const camera=createFrameCamera();camera.capture(sample());
  // One pending timer can survive many movement events and custom renders.
  for(let position=1;position<=5;position++) {
    camera.invalidate();camera.capture(sample(position));
  }
  const planned=camera.current();assert.equal(planned.bounds[0],5);assert.equal(planned.matrix[12],5);
  assert.equal(camera.markPlanned(planned.cameraRevision),true);
  const repeated=camera.capture(sample(5));
  assert.equal(repeated,planned,'unchanged render frames reuse their camera snapshot');
  assert.equal(camera.needsCapture(sample(5).matrix,1920,1080),false,'steady frames skip allocating geographic bounds and Rust coordinate vectors');
  assert.equal(camera.needsPlan,false,'steady frames do not request repeated plans');
});

test('camera snapshots own their projection and cannot acknowledge a superseded revision',()=>{
  const camera=createFrameCamera(),input=sample(),first=camera.capture(input);
  input.matrix[12]=99;input.bounds[0]=99;
  assert.equal(first.matrix[12],0);assert.equal(first.bounds[0],0);
  assert.ok(Object.isFrozen(first)&&Object.isFrozen(first.matrix)&&Object.isFrozen(first.bounds));
  camera.invalidate();camera.capture(sample(1));
  assert.equal(camera.markPlanned(first.cameraRevision),false);assert.equal(camera.needsPlan,true);
});

test('moveend reuses identical frozen coordinates from a borrowed typed projection',()=>{
  const camera=createFrameCamera(),input=sample();
  input.matrix=new Float64Array(input.matrix);
  const first=camera.capture(input);
  camera.markPlanned(first.cameraRevision);
  camera.invalidate();
  const final=camera.capture(input);
  assert.equal(final.matrix,first.matrix);
  assert.equal(final.bounds,first.bounds);
  assert.ok(final.cameraRevision>first.cameraRevision);
  assert.equal(camera.needsPlan,true);

  input.matrix[12]=3;
  assert.equal(final.matrix[12],0);
  assert.equal(camera.needsCapture(input.matrix,input.width,input.height),true);
  assert.equal(camera.capture(input).matrix[12],3);
});

test('viewport or projection changes without a move event still require a fresh plan',()=>{
  const camera=createFrameCamera(),first=camera.capture(sample());camera.markPlanned(first.cameraRevision);
  assert.equal(camera.needsCapture(sample().matrix,800,600),true);
  const resized=camera.capture({...sample(),width:800,height:600});
  assert.ok(resized.cameraRevision>first.cameraRevision);assert.equal(camera.needsPlan,true);
  camera.markPlanned(resized.cameraRevision);
  const projection=sample();projection.width=800;projection.height=600;projection.matrix[0]=2;
  assert.equal(camera.needsCapture(projection.matrix,800,600),true);
  const next=camera.capture(projection);
  assert.ok(next.cameraRevision>resized.cameraRevision);assert.equal(camera.needsPlan,true);
});

test('hidden or invalid frames cannot leave a stale camera available to the planner',()=>{
  const camera=createFrameCamera(),first=camera.capture(sample());camera.markPlanned(first.cameraRevision);
  assert.equal(camera.capture({...sample(),width:0}),null);assert.equal(camera.current(),null);
  assert.equal(camera.capture({...sample(),matrix:new Array(16).fill(NaN)}),null);
  assert.equal(camera.needsPlan,false);
  assert.ok(camera.capture(sample()));assert.equal(camera.needsPlan,true);
});

function plannedScheduler() {
  const camera=createFrameCamera(),timers=new Map(),plans=[],state={moving:true,repaints:0,id:0};
  const scheduler=createPlanScheduler({camera,isMoving:()=>state.moving,repaint:()=>state.repaints++,
    plan(){scheduler.cancel();const view=camera.current();if(view){plans.push(view.cameraRevision);camera.markPlanned(view.cameraRevision);}},
    timers:{setTimeout:(run,delay)=>{timers.set(++state.id,{run,delay});return state.id;},clearTimeout:id=>timers.delete(id)}});
  const fire=()=>{const [[id,{run}]]=timers;timers.delete(id);run();};
  return {camera,scheduler,timers,plans,state,fire,delays:()=>[...timers.values()].map(t=>t.delay)};
}

test('movement plans stay spaced by the motion interval',()=>{
  const {camera,scheduler,delays,fire,plans}=plannedScheduler();
  camera.capture(sample());scheduler.schedule();
  for(let position=1;position<5;position++){camera.invalidate();scheduler.schedule();camera.capture(sample(position));scheduler.schedule();}
  assert.deepEqual(delays(),[MOTION_PLAN_MS],'one movement timer, not one per frame');
  fire();assert.equal(plans.length,1);assert.equal(camera.needsPlan,false);
});

test('the final camera at rest replaces a pending movement timer and is planned once',()=>{
  const {camera,scheduler,timers,delays,fire,plans,state}=plannedScheduler();
  camera.capture(sample(3));scheduler.schedule();assert.deepEqual(delays(),[MOTION_PLAN_MS]);
  state.moving=false;camera.invalidate();scheduler.schedule(); // moveend before the next render
  assert.deepEqual(delays(),[MOTION_PLAN_MS],'without a rendered camera the pending timer stays');
  camera.capture(sample(3));scheduler.schedule(); // the render restamps the same projection
  assert.deepEqual(delays(),[0]);
  scheduler.schedule();assert.equal(timers.size,1,'a settled plan is not rescheduled');
  fire();assert.equal(plans.length,1);assert.equal(plans[0],camera.current().cameraRevision);
  assert.equal(camera.needsPlan,false);
  scheduler.schedule();assert.deepEqual(delays(),[MOTION_PLAN_MS],'an acknowledged camera is not planned at once again');
});

test('a camera at rest without a pending timer is planned at once',()=>{
  const {camera,scheduler,delays,fire,plans,state}=plannedScheduler();
  camera.capture(sample());scheduler.schedule();fire();
  state.moving=false;camera.invalidate();camera.capture(sample(1));scheduler.schedule();
  assert.deepEqual(delays(),[0]);fire();assert.equal(plans.length,2);
});

test('repeated requests at rest without a new camera keep the motion interval',()=>{
  // The frame handler also asks while the stream has no plan; that must not
  // become a plan per frame.
  const {camera,scheduler,delays,fire,state}=plannedScheduler();
  state.moving=false;camera.capture(sample());scheduler.schedule();fire();
  assert.equal(camera.needsPlan,false);scheduler.schedule();
  assert.deepEqual(delays(),[MOTION_PLAN_MS]);
});

test('without a rendered camera the scheduler only asks for a render',()=>{
  const {scheduler,timers,state}=plannedScheduler();
  scheduler.schedule();state.moving=false;scheduler.schedule();
  assert.equal(timers.size,0);assert.equal(state.repaints,2);
  assert.equal(scheduler.pending,false);
});

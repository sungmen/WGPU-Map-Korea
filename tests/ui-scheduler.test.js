import test from 'node:test';import assert from 'node:assert/strict';
import{createCoalescedTask}from'../dist/beta_2/ui-scheduler.js';
test('camera movement coalesces DOM updates while permitting the next update',()=>{
 let run,count=0,schedules=0;const task=createCoalescedTask(()=>count++,{schedule:fn=>{run=fn;schedules++;return 1;}});
 for(let i=0;i<100;i++)task.request();assert.equal(schedules,1);run();assert.equal(count,1);
 task.request();assert.equal(schedules,2);run();assert.equal(count,2);
});
test('page teardown cancels pending DOM updates and forbids later scheduling',()=>{
 let run,cancelled=0,count=0;const task=createCoalescedTask(()=>count++,{schedule:fn=>{run=fn;return 9;},cancel:id=>{assert.equal(id,9);cancelled++;}});
 task.request();task.dispose();task.dispose();run();task.request();assert.equal(count,0);assert.equal(cancelled,1);
});

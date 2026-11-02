import {readFile,writeFile} from 'node:fs/promises';
import {dirname,resolve} from 'node:path';
import assert from 'node:assert/strict';

const input=process.argv[2];
if(!input)throw new Error('Usage: node scripts/summarize-national-movement.mjs <results.json>');
const report=JSON.parse(await readFile(input,'utf8'));
const summarize=values=>{
  const v=values.filter(Number.isFinite).sort((a,b)=>a-b),n=v.length;
  return n?{n,min:v[0],median:n%2?v[(n-1)/2]:(v[n/2-1]+v[n/2])/2,max:v.at(-1)}:{n:0,min:null,median:null,max:null};
};
for(const row of report.rows.filter(x=>x.settled&&!x.timedOut)){
  assert(row.firstNewMs!==null&&row.firstDestinationMs!==null,`Missing building frame: ${row.label}`);
  assert(row.sceneReadyMs<=row.settledMs-row.stableWindowMs+.01);
  assert.equal(row.pending,0);
  assert.equal(row.usage.network,0);
  assert.equal(row.usage.decode,0);
  assert(row.counts.displayed>0);
}
const labels=[...new Set(report.rows.map(row=>row.label))];
const groups=labels.map(label=>{
  const all=report.rows.filter(row=>row.label===label),rows=all.filter(row=>row.settled&&!row.timedOut);
  const stat=fn=>summarize(rows.map(fn));
  const phases=[...new Set(rows.flatMap(row=>Object.keys(row.phases)))];
  return {label,attempted:all.length,completed:rows.length,timedOut:all.filter(x=>x.timedOut).length,
    firstNewMs:stat(x=>x.firstNewMs),firstDestinationMs:stat(x=>x.firstDestinationMs),
    sceneReadyMs:stat(x=>x.sceneReadyMs),settledMs:stat(x=>x.settledMs),
    sceneReadyAfterMoveendMs:stat(x=>x.moveendMs===null?null:x.sceneReadyMs-x.moveendMs),
    requests:stat(x=>x.requestDelta),responseMiB:stat(x=>x.responseBytesDelta/1048576),
    displayed:stat(x=>x.counts.displayed),full:stat(x=>x.counts.full),roof:stat(x=>x.counts.roof),
    movingFrameP95Ms:stat(x=>x.movingFrameIntervals.count?x.movingFrameIntervals.p95:null),
    movingFrameMaxMs:stat(x=>x.maxMovingFrameIntervalMs),
    probeFrameP95Ms:stat(x=>x.probeCpu.frame.p95),
    probeTotalMs:stat(x=>x.probeCpu.frame.total+x.probeCpu.poll.total),
    budgetLimitedSamples:rows.filter(x=>Object.values(x.blocked).includes('budget')).length,
    phases:Object.fromEntries(phases.map(phase=>[phase,{count:stat(x=>x.phases[phase]?.count??0),totalMs:stat(x=>x.phases[phase]?.total??0),maxCallMs:stat(x=>x.phases[phase]?.max??0)}]))};
});
const failures={};
for(const request of report.failedRequests){const key=new URL(request.url).host+' '+request.error;failures[key]=(failures[key]??0)+1;}
const output={source:resolve(input),method:report.method,attempted:report.rows.length,completed:groups.reduce((n,g)=>n+g.completed,0),consoleAndPageErrors:report.errors.length,requestFailures:failures,groups};
await writeFile(resolve(dirname(input),'summary.json'),JSON.stringify(output,null,2)+'\n');
const columns=['label','completed','attempted','first_new_ms','first_destination_ms','scene_ready_ms','scene_ready_min_ms','scene_ready_max_ms','after_moveend_ms','requests','response_MiB','displayed_min','displayed_max','moving_frame_p95_ms','budget_limited_samples'];
const csv=groups.map(g=>[g.label,g.completed,g.attempted,g.firstNewMs.median,g.firstDestinationMs.median,g.sceneReadyMs.median,g.sceneReadyMs.min,g.sceneReadyMs.max,g.sceneReadyAfterMoveendMs.median,g.requests.median,g.responseMiB.median,g.displayed.min,g.displayed.max,g.movingFrameP95Ms.median,g.budgetLimitedSamples].map(v=>typeof v==='number'?Number(v.toFixed(3)):v??'').join(','));
await writeFile(resolve(dirname(input),'summary.csv'),[columns.join(','),...csv].join('\n')+'\n');
console.log(JSON.stringify({input,completed:output.completed,attempted:output.attempted,consoleAndPageErrors:output.consoleAndPageErrors,requestFailures:failures}));

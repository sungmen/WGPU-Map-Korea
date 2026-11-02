import {createHash} from 'node:crypto';

export function benchmarkConfig(env={}) {
  const rounds=Number(env.BENCH_ROUNDS??3);
  if(!Number.isSafeInteger(rounds)||rounds<1)throw new Error('BENCH_ROUNDS must be a positive safe integer');
  const url=new URL(env.BENCH_URL??'http://127.0.0.1:8091');
  if(!['http:','https:'].includes(url.protocol)||url.username||url.password||url.search||url.hash||url.pathname!=='/')
    throw new Error('BENCH_URL must be an HTTP(S) origin without credentials, query, or path');
  if(env.BENCH_BACKGROUND!==undefined&&!['on','off'].includes(env.BENCH_BACKGROUND))throw new Error('BENCH_BACKGROUND must be on or off');
  return {rounds,base:url.origin,background:env.BENCH_BACKGROUND??'on'};
}

export function requestIssue({url,error,status,kind},base) {
  let local=false,auxiliary=false;try{const parsed=new URL(url);local=parsed.origin===new URL(base).origin;auxiliary=parsed.pathname==='/favicon.ico';}catch{}
  const aborted=/ERR_ABORTED|NS_BINDING_ABORTED|AbortError|aborted/i.test(error??'');
  return {kind,url,error,status,scope:auxiliary?'auxiliary':local?'local':'background',aborted,
    fatal:local&&!auxiliary&&!aborted&&(kind==='http'?status>=400:kind==='requestfailed')};
}

export function classifySample(row,issues=row.issues??[]) {
  const reasons=[];
  if(row.timedOut)reasons.push('timeout');
  if(!row.settled)reasons.push('not-settled');
  if(!Number.isFinite(row.firstDestinationMs)||!(row.counts?.displayed>0))reasons.push('no-destination-building-frame');
  if(row.pending!==0||row.usage?.network!==0||row.usage?.decode!==0)reasons.push('work-still-pending');
  if(!Number.isFinite(row.sceneReadyMs)||!Number.isFinite(row.settledMs)||!Number.isFinite(row.stableWindowMs)||row.stableWindowMs<0||
    row.sceneReadyMs>row.settledMs-row.stableWindowMs+.01)reasons.push('invalid-quiet-window');
  const blocked=Object.values(row.blocked??{});
  if(blocked.some(reason=>String(reason).startsWith('failed')))reasons.push('failed-resource');
  if(issues.some(issue=>issue.fatal||issue.kind==='pageerror'))reasons.push('runtime-or-local-request-error');
  if(row.validationErrors?.length)reasons.push(...row.validationErrors);
  const validationErrors=[...new Set(reasons)],valid=validationErrors.length===0;
  return {valid,sampleStatus:valid?(blocked.includes('budget')?'budget-limited':'valid'):(row.timedOut?'timed-out':'failed'),validationErrors};
}

export async function verifyServedAssets(assets,base,fetcher=fetch) {
  const actual={};
  for(const {file,path,sha256} of assets) {
    const url=new URL(path,base).href,response=await fetcher(url,{cache:'no-store',signal:AbortSignal.timeout(15000)});
    if(!response.ok)throw new Error(`Asset preflight failed: ${url} HTTP ${response.status}`);
    const bytes=await response.arrayBuffer(),digest=createHash('sha256').update(new Uint8Array(bytes)).digest('hex');
    actual[file]={url,sha256:digest,byteLength:bytes.byteLength};
    if(digest!==sha256)throw new Error(`Served asset differs from measured checkout: ${file} (${url})`);
  }
  return actual;
}

// Setup and persistence errors must also close Chrome. Keep all failures visible
// when a save/close failure accompanies the original measurement error.
export async function withBenchmarkBrowser({report,save,launch,prepare=async()=>{}},run) {
  let browser;const failures=[];report.runStatus='running';
  try{await prepare();browser=await launch();await run(browser);report.runStatus='complete';}
  catch(error){failures.push(error);report.runStatus='incomplete';report.runError=String(error);}
  try{await browser?.close();}catch(error){failures.push(error);report.runStatus='incomplete';report.cleanupError=String(error);}
  try{await save();}catch(error){failures.push(error);}
  if(failures.length===1)throw failures[0];
  if(failures.length>1)throw new AggregateError(failures,'Benchmark and/or cleanup failed');
}

const summarize=values=>{
  const v=values.filter(Number.isFinite).sort((a,b)=>a-b),n=v.length;
  return n?{n,min:v[0],median:n%2?v[(n-1)/2]:(v[n/2-1]+v[n/2])/2,max:v.at(-1)}:{n:0,min:null,median:null,max:null};
};
export function summarizeBenchmark(report,source) {
  const inspected=(report.rows??[]).map(row=>({...row,...classifySample(row,[...(row.issues??[]),
    ...(report.events??[]).filter(event=>event.round===row.round&&event.action===row.label)])}));
  const labels=[...new Set(inspected.map(row=>row.label))];
  const groups=labels.map(label=>{
    const all=inspected.filter(row=>row.label===label),rows=all.filter(row=>row.valid),stat=fn=>summarize(rows.map(fn));
    const phases=[...new Set(rows.flatMap(row=>Object.keys(row.phases??{})))];
    return {label,attempted:all.length,completed:rows.length,failed:all.filter(row=>!row.valid).length,
      timedOut:all.filter(row=>row.timedOut).length,
      firstNewMs:stat(row=>row.firstNewMs),firstDestinationMs:stat(row=>row.firstDestinationMs),
      sceneReadyMs:stat(row=>row.sceneReadyMs),settledMs:stat(row=>row.settledMs),
      sceneReadyAfterMoveendMs:stat(row=>row.moveendMs==null?null:row.sceneReadyMs-row.moveendMs),
      requests:stat(row=>row.requestDelta),responseMiB:stat(row=>row.responseBytesDelta/1048576),
      displayed:stat(row=>row.counts.displayed),full:stat(row=>row.counts.full),roof:stat(row=>row.counts.roof),
      movingFrameP95Ms:stat(row=>row.movingFrameIntervals?.count?row.movingFrameIntervals.p95:null),
      movingFrameMaxMs:stat(row=>row.maxMovingFrameIntervalMs),probeFrameP95Ms:stat(row=>row.probeCpu?.frame?.p95),
      probeTotalMs:stat(row=>(row.probeCpu?.frame?.total??0)+(row.probeCpu?.poll?.total??0)),
      budgetLimitedSamples:rows.filter(row=>row.sampleStatus==='budget-limited').length,
      invalidSamples:all.filter(row=>!row.valid).map(row=>({round:row.round,reasons:row.validationErrors})),
      phases:Object.fromEntries(phases.map(phase=>[phase,{count:stat(row=>row.phases[phase]?.count??0),
        totalMs:stat(row=>row.phases[phase]?.total??0),maxCallMs:stat(row=>row.phases[phase]?.max??0)}]))};
  });
  const failures={};
  for(const request of report.failedRequests??[]){let host;try{host=new URL(request.url).host;}catch{host='invalid-url';}
    const key=host+' '+request.error;failures[key]=(failures[key]??0)+1;}
  return {source,method:report.method,runStatus:report.runStatus??'unrecorded',runError:report.runError??null,
    plannedSamples:report.plannedSamples??null,attempted:inspected.length,completed:inspected.filter(row=>row.valid).length,
    failed:inspected.filter(row=>!row.valid).length,consoleAndPageErrors:report.errors?.length??0,requestFailures:failures,groups};
}

export function summaryCsv(summary) {
  const columns=['label','completed','attempted','first_new_ms','first_destination_ms','scene_ready_ms','scene_ready_min_ms','scene_ready_max_ms','after_moveend_ms','requests','response_MiB','displayed_min','displayed_max','moving_frame_p95_ms','budget_limited_samples','failed'];
  const cell=value=>{const text=typeof value==='number'?String(Number(value.toFixed(3))):String(value??'');return /[",\n\r]/.test(text)?'"'+text.replaceAll('"','""')+'"':text;};
  const rows=summary.groups.map(g=>[g.label,g.completed,g.attempted,g.firstNewMs.median,g.firstDestinationMs.median,g.sceneReadyMs.median,
    g.sceneReadyMs.min,g.sceneReadyMs.max,g.sceneReadyAfterMoveendMs.median,g.requests.median,g.responseMiB.median,
    g.displayed.min,g.displayed.max,g.movingFrameP95Ms.median,g.budgetLimitedSamples,g.failed].map(cell).join(','));
  return [columns.join(','),...rows].join('\n')+'\n';
}

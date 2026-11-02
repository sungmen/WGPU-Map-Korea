// Benchmark-only instrumentation. The runner injects this module into main.js;
// production pages do not import it. Times below are CPU render-submission times,
// not GPU completion or display scan-out times.
export function installNationalMovementProbe(context) {
  const {map,getStream,getRuntime,getCamera,getRenderer,metrics,getModule}=context;
  const target=context.target??globalThis;
  const clock=context.clock??(()=>performance.now());
  const overheadClock=context.overheadClock??(()=>performance.now());
  const setTimer=context.setTimer??setTimeout;
  const clearTimer=context.clearTimer??clearTimeout;
  const stableWindowMs=context.stableWindowMs??350;
  const summarize=values=>{
    if(!values.length)return {count:0,total:0,median:0,p95:0,max:0};
    const ordered=[...values].sort((a,b)=>a-b);
    return {count:values.length,total:values.reduce((a,b)=>a+b,0),
      median:ordered[Math.floor((ordered.length-1)*.5)],
      p95:ordered[Math.ceil(ordered.length*.95)-1],max:ordered.at(-1)};
  };
  let active,disposed=false,lastSceneCache=null;
  function measured(sample,phase,fn) {
    const started=overheadClock();
    try{return fn();}finally{sample?.probeCpu[phase].push(overheadClock()-started);}
  }
  const counters=()=>{
    const value=metrics?.stats??{};
    return {requests:value.requests??0,responseBytes:value.responseBytes??0};
  };
  function scene() {
    const stream=getStream(),state=stream?.benchmarkState?.()??{},camera=getCamera();
    const current=camera?.current();
    // pending owns download AND queued/in-progress decode jobs. Runtime usage
    // serialization and the full stream.stats scan are reserved for snapshots.
    return {stream,state,current,moving:map.isMoving(),
      eligible:Boolean(state.plan&&current&&!camera.needsPlan&&!map.isMoving()&&state.pending===0)};
  }
  function buildings(current) {
    if(!lastSceneCache||lastSceneCache.stream!==current.stream||lastSceneCache.revision!==current.state.revision) {
      lastSceneCache={stream:current.stream,revision:current.state.revision,
        buildings:current.stream?.displayedBuildings?.()??[]};
    }
    return lastSceneCache.buildings;
  }
  function phaseSummary(sample) {
    const entries=(target.__nationalBenchTimings??[]).slice(sample.timingCursor);
    const phases={},carryIn={};
    for(const entry of entries) {
      const phase=entry.phase??entry.name??'unknown';
      const duration=entry.durationMs??entry.ms??entry.duration;
      const destination=Number.isFinite(entry.startedAt)&&entry.startedAt<sample.startedAt?carryIn:phases;
      if(Number.isFinite(duration)&&duration>=0)(destination[phase]??=[]).push(duration);
    }
    const summary=groups=>Object.fromEntries(Object.entries(groups).map(([key,values])=>[key,summarize(values)]));
    return {phases:summary(phases),carryInPhases:summary(carryIn)};
  }
  function resultCore(sample,extra={}) {
    const now=clock(),current=scene(),after=counters(),gpu=getRenderer()?.stats?.();
    const shown=buildings(current),stats=current.stream?.stats??{};
    const usage=getRuntime()?JSON.parse(getRuntime().usage_json()):null;
    const shownIds=new Set(shown.map(b=>b.globalId));
    const firstNewAfterMoveend=sample.firstNewMs===null||sample.moveendMs===null?null:
      sample.firstNewMs-sample.moveendMs;
    return {
      label:sample.label,probeVersion:'revision-3',actionMs:sample.startedAt,elapsedMs:now-sample.startedAt,
      moveendMs:sample.moveendMs,firstNewMs:sample.firstNewMs,
      firstNewAfterMoveendMs:firstNewAfterMoveend,
      firstDestinationMs:sample.firstDestinationMs,
      firstDestinationAfterMoveendMs:sample.firstDestinationMs===null||sample.moveendMs===null?null:
        sample.firstDestinationMs-sample.moveendMs,
      sceneReadyMs:sample.sceneReadyMs,settledMs:sample.settledMs,
      settledAfterMoveendMs:sample.settledMs===null||sample.moveendMs===null?null:sample.settledMs-sample.moveendMs,
      settled:sample.settledMs!==null,timedOut:false,stableWindowMs,
      counts:{baseline:sample.baseline.size,displayed:shownIds.size,
        newAtEnd:[...shownIds].filter(id=>!sample.baseline.has(id)).length,
        roof:shown.filter(b=>b.lod==='roof').length,
        full:shown.filter(b=>b.lod==='full').length,
        overview:stats.overviewCount??0,detail:stats.detailCount??0},
      firstNewCount:sample.firstNewCount,firstDestinationCount:sample.firstDestinationCount,
      blocked:current.state.plan?.blocked??{},renderNodes:current.state.plan?.renderNodes??[],
      pending:current.state.pending??0,resourceCount:stats.resourceCount??0,
      requestDelta:after.requests-sample.counters.requests,
      responseBytesDelta:after.responseBytes-sample.counters.responseBytes,
      usage,gpu:gpu?Array.from(gpu):null,
      footprintCpuOwnedBytes:stats.footprintCpuOwnedBytes??0,
      wasmBytes:getModule?.()?.wasm_memory_bytes?.()??null,
      movingFrameIntervals:summarize(sample.movingIntervals),
      maxMovingFrameIntervalMs:sample.movingIntervals.length?Math.max(...sample.movingIntervals):null,
      renderFrames:sample.renderFrames,...phaseSummary(sample),
      center:map.getCenter?.()??null,zoom:map.getZoom?.()??null,
      pitch:map.getPitch?.()??null,bearing:map.getBearing?.()??null,...extra
    };
  }
  function result(sample,extra={}) {
    const value=measured(sample,'snapshot',()=>resultCore(sample,extra));
    value.probeCpu=Object.fromEntries(Object.entries(sample.probeCpu).map(([key,values])=>[key,summarize(values)]));
    return value;
  }
  function begin(label='movement',options={}) {
    if(disposed)throw new Error('National benchmark probe is disposed');
    if(active?.finish)active.finish({superseded:true});
    const navigation=options.navigation===true,initial=scene();
    // Baseline scanning is setup work before the movement timer starts.
    const baseline=new Set(navigation?[]:buildings(initial).map(b=>b.globalId));
    const beforeCounters=navigation?{requests:0,responseBytes:0}:counters();
    const timingCursor=navigation?0:(target.__nationalBenchTimings??[]).length;
    active={label,startedAt:navigation?0:clock(),baseline,counters:beforeCounters,timingCursor,
      moveendMs:null,firstNewMs:null,firstDestinationMs:null,firstNewCount:0,firstDestinationCount:0,
      eligibleSince:null,stableStream:null,stableRevision:null,stableCameraRevision:null,sceneReadyMs:null,settledMs:null,
      lastNewStream:null,lastNewRevision:null,
      probeCpu:{frame:[],poll:[],snapshot:[]},
      movingIntervals:[],previousFrameAt:null,previousFrameMoving:false,renderFrames:0,finish:null,promise:null};
    return {label,actionMs:active.startedAt,baselineCount:active.baseline.size};
  }
  function resetStability(sample) {
    sample.eligibleSince=null;sample.stableStream=null;sample.stableRevision=null;sample.stableCameraRevision=null;
  }
  function recordFrame() {
    if(disposed||!active||active.settledMs!==null)return;
    const sample=active,now=clock(),current=scene();
    sample.renderFrames++;
    if(sample.previousFrameAt!==null&&(current.moving||sample.previousFrameMoving))
      sample.movingIntervals.push(now-sample.previousFrameAt);
    sample.previousFrameAt=now;sample.previousFrameMoving=current.moving;
    if(sample.firstNewMs===null&&(sample.lastNewStream!==current.stream||sample.lastNewRevision!==current.state.revision)) {
      sample.lastNewStream=current.stream;sample.lastNewRevision=current.state.revision;
      const added=buildings(current).filter(b=>!sample.baseline.has(b.globalId));
      if(added.length){sample.firstNewMs=now-sample.startedAt;sample.firstNewCount=added.length;}
    }
    const destination=Boolean(current.current&&!getCamera().needsPlan&&!current.moving);
    if(destination&&sample.firstDestinationMs===null) {
      const shown=buildings(current);
      if(shown.length){sample.firstDestinationMs=now-sample.startedAt;sample.firstDestinationCount=shown.length;}
    }
    if(!current.eligible){resetStability(sample);return;}
    if(sample.stableStream!==current.stream||sample.stableRevision!==current.state.revision||sample.stableCameraRevision!==current.current.cameraRevision) {
      sample.stableStream=current.stream;sample.stableRevision=current.state.revision;
      sample.stableCameraRevision=current.current.cameraRevision;sample.eligibleSince=now;
    }
    // A successful render AFTER the quiet window confirms the final scene.
    if(now-sample.eligibleSince>=stableWindowMs) {
      sample.sceneReadyMs=sample.eligibleSince-sample.startedAt;
      sample.settledMs=now-sample.startedAt;
    }
  }
  function frame() {
    const sample=active;
    measured(sample,'frame',recordFrame);
    if(sample?.settledMs!==null)sample?.finish?.();
  }
  const onMoveStart=()=>{if(active&&active.settledMs===null)resetStability(active);};
  const onMoveEnd=()=>{if(active&&active.settledMs===null){active.moveendMs=clock()-active.startedAt;resetStability(active);}};
  map.on('movestart',onMoveStart);map.on('moveend',onMoveEnd);
  function wait({timeoutMs=30000}={}) {
    if(disposed)return Promise.reject(new Error('National benchmark probe is disposed'));
    const sample=active;
    if(sample.settledMs!==null)return Promise.resolve(result(sample));
    if(sample.promise)return sample.promise;
    sample.promise=new Promise(resolve=>{
      let timer,finished=false;
      const deadline=clock()+timeoutMs;
      sample.finish=(extra={})=>{
        if(finished)return;finished=true;clearTimer(timer);sample.finish=null;resolve(result(sample,extra));
      };
      const poll=()=>measured(sample,'poll',()=>{
        if(finished)return;
        if(clock()>=deadline){sample.finish({timedOut:true});return;}
        const current=scene();
        if(!current.eligible||current.stream!==sample.stableStream||current.state.revision!==sample.stableRevision||
          current.current?.cameraRevision!==sample.stableCameraRevision)resetStability(sample);
        // Normal stream callbacks request their own frames. Only request an
        // additional confirmation frame once the settled scene is quiet.
        if(sample.eligibleSince!==null&&clock()-sample.eligibleSince>=stableWindowMs)map.triggerRepaint();
        timer=setTimer(poll,25);
      });
      map.triggerRepaint();timer=setTimer(poll,25);
    });
    return sample.promise;
  }
  const api={begin,frame,wait,snapshot:()=>result(active),
    dispose(){if(disposed)return;active?.finish?.({disposed:true});disposed=true;map.off('movestart',onMoveStart);map.off('moveend',onMoveEnd);}};
  target.__nationalBench=api;
  begin('navigation',{navigation:true});
  return api;
}

function summarizeFrames(values) {
  if(!values.length)return {count:0,median:0,p95:0};
  const sorted=[...values].sort((a,b)=>a-b);
  return {count:values.length,median:sorted[Math.floor((sorted.length-1)*.5)],p95:sorted[Math.ceil(sorted.length*.95)-1]};
}
export function createNationalMetrics({clock=()=>performance.now(),capacity=240}={}) {
  const opened=clock(),submits=[],intervals=[],streamUpdates=[];let firstGeometry=null,lastMoving=null,requests=0,responseBytes=0;
  return {
    frame(milliseconds,hasGeometry,moving) {
      const now=clock();
      if(hasGeometry&&firstGeometry===null)firstGeometry=now-opened;
      if(Number.isFinite(milliseconds)&&milliseconds>=0){submits.push(milliseconds);if(submits.length>capacity)submits.shift();}
      if(moving&&lastMoving!==null){intervals.push(now-lastMoving);if(intervals.length>capacity)intervals.shift();}
      lastMoving=moving?now:null;
    },
    transfer(bytes){requests++;responseBytes+=bytes;},
    stream(milliseconds){if(Number.isFinite(milliseconds)&&milliseconds>=0){streamUpdates.push(milliseconds);if(streamUpdates.length>capacity)streamUpdates.shift();}},
    resetMovement(){lastMoving=null;},
    get stats(){return {firstGeometry,submitCpu:summarizeFrames(submits),streamCpu:summarizeFrames(streamUpdates),movingFrameInterval:summarizeFrames(intervals),requests,responseBytes};},
    describe({gpu,usage,wasm}) {
      const stats=this.stats,mib=b=>(b/1048576).toFixed(1);
      const heap=globalThis.performance?.memory?.usedJSHeapSize;
      return `최초 3D ${firstGeometry===null?'준비 중':(firstGeometry/1000).toFixed(2)+'초'}\n렌더 제출 CPU p95 ${stats.submitCpu.p95.toFixed(2)}ms (${stats.submitCpu.count}프레임)\nLOD·표시 갱신 CPU p95 ${stats.streamCpu.p95.toFixed(2)}ms (${stats.streamCpu.count}회)\n이동 프레임 간격 p95 ${stats.movingFrameInterval.p95.toFixed(2)}ms (${stats.movingFrameInterval.count}간격)\n자료 응답 ${requests}개 · ${mib(responseBytes)}MiB\n추적 CPU 자원 ${mib(usage?.cpuBytes??0)} / 128MiB\nGPU 형상·인덱스 ${mib(gpu?.[0]??0)} / 96MiB\n진행 요청·디코딩 예약 ${mib(usage?.transientBytes??0)} / 32MiB\n깊이·MSAA 화면 ${mib(gpu?.[9]??0)}MiB 추정\nWASM 예약 heap ${mib(wasm??0)}MiB${Number.isFinite(heap)?'\nJS heap '+mib(heap)+'MiB':''}\nCPU 제출과 GPU 실행 시간은 다릅니다.\nSDK·브라우저 전체 메모리는 별도입니다.`;
    }
  };
}

// A planning view must describe the same camera that produced its projection.
// MapLibre can emit moveend before the custom layer receives that projection.
// Events invalidate the view; only a render frame may make it available again.
export function createFrameCamera() {
  let revision=0,plannedRevision=-1,frame=null;
  const current=()=>frame?.cameraRevision===revision?frame:null;
  const finite=(values,length)=>{
    if(values?.length!==length)return false;
    for(let index=0;index<length;index++)if(!Number.isFinite(values[index]))return false;
    return true;
  };
  const equal=(a,b)=>{
    if(a?.length!==b?.length)return false;
    for(let index=0;index<a.length;index++)if(a[index]!==b[index])return false;
    return true;
  };
  return {
    invalidate(){return ++revision;},
    needsCapture(matrix,width,height){
      return !current()||frame.width!==width||frame.height!==height||!equal(frame.matrix,matrix);
    },
    capture({bounds,zoom,matrix,width,height}) {
      if(!finite(bounds,4)||!finite(matrix,16)||
        !Number.isFinite(zoom)||!Number.isFinite(width)||!Number.isFinite(height)||width<=0||height<=0) {
        if(frame)++revision;frame=null;return null;
      }
      const same=frame&&frame.zoom===zoom&&frame.width===width&&frame.height===height&&
        equal(frame.bounds,bounds)&&equal(frame.matrix,matrix);
      if(same){
        // A moveend can invalidate an otherwise identical final projection.
        if(!current())frame=Object.freeze({...frame,cameraRevision:revision});
        return frame;
      }
      // Also notice projection changes that arrive without a move event.
      if(current())++revision;
      frame=Object.freeze({bounds:Object.freeze(Array.from(bounds)),zoom,
        matrix:Object.freeze(Array.from(matrix)),width,height,cameraRevision:revision});
      return frame;
    },
    current,
    markPlanned(cameraRevision) {
      if(!current()||cameraRevision!==revision)return false;
      plannedRevision=revision;return true;
    },
    get needsPlan(){return Boolean(current()&&plannedRevision!==revision);}
  };
}

// While the camera moves, plans are spaced MOTION_PLAN_MS apart so one plan
// covers many movement frames. A new camera at rest has no motion left to
// batch: it is planned at once, which replaces a pending movement timer. A plan
// acknowledges its camera revision, so this happens at most once per revision.
export const MOTION_PLAN_MS=100;
export function createPlanScheduler({camera,isMoving,plan,repaint,timers=globalThis}) {
  let timer=null,immediate=false;
  const run=()=>{timer=null;plan();};
  return {
    schedule() {
      const settled=!isMoving()&&camera.needsPlan;
      if(timer!==null&&(immediate||!settled))return;
      if(!camera.current()){repaint();return;}
      if(timer!==null)timers.clearTimeout(timer);
      immediate=settled;timer=timers.setTimeout(run,settled?0:MOTION_PLAN_MS);
    },
    cancel(){if(timer!==null)timers.clearTimeout(timer);timer=null;},
    get pending(){return timer!==null;}
  };
}

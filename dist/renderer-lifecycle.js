// One controller owns one renderer. Hooks keep canvas installation and UI out
// of this module; create(context) and install(renderer, context) may be async.
export function createRendererLifecycle({create,install=()=>{},dispose=()=>{},onState=()=>{},
  automaticRetries=2,retryDelay=250,delay=ms=>new Promise(resolve=>setTimeout(resolve,ms))}={}) {
  if(typeof create!=='function')throw new TypeError('A renderer create hook is required');
  if(!Number.isInteger(automaticRetries)||automaticRetries<0||automaticRetries>2)
    throw new RangeError('Automatic renderer retries must be between zero and two');
  if(!Number.isFinite(retryDelay)||retryDelay<0)throw new RangeError('Retry delay must be nonnegative');
  let renderer=null,state='idle',lastError=null,inFlight=null;
  const maximumAttempts=automaticRetries+1;
  let remainingAttempts=maximumAttempts,automaticFailed=false;
  function update(next,error=null) {
    state=next;lastError=error;
    // An observer cannot prevent cleanup or leave the controller in progress.
    try {onState(next,error);}catch {}
  }
  async function release(resource) {
    if(resource==null)return;
    // Cleanup is best effort; preserve the creation/installation error if both
    // installation and freeing an already invalid device fail.
    try {await dispose(resource);}catch {}
  }
  function run(automatic,reason) {
    if(inFlight)return inFlight;
    if(!automatic){remainingAttempts=maximumAttempts;automaticFailed=false;}
    // Defer hooks until inFlight is assigned, including reentrant observers.
    inFlight=Promise.resolve().then(async()=>{
      const previous=renderer;renderer=null;update('recovering');
      await release(previous);
      try {
        for(let attempt=1;;attempt++) {
          // A successful allocation is not proof that its first frame can be
          // rendered. Consecutive recover calls share this budget until a
          // real frame succeeds, including calls after successful installation.
          if(automatic) {
            if(remainingAttempts===0)throw new Error('Automatic renderer recovery budget exhausted');
            remainingAttempts--;
          }
          const context={reason,attempt,automatic};let next=null;
          try {
            next=await create(context);
            if(next==null)throw new Error('Renderer creation returned no resource');
            await install(next,context);
            renderer=next;update('ready');return next;
          }catch(error) {
            await release(next);
            if(!automatic||remainingAttempts===0)throw error;
            await delay(retryDelay,context);
          }
        }
      }catch(error) {
        automaticFailed=automatic;update('failed',error);throw error;
      }
    }).finally(()=>{inFlight=null;});
    return inFlight;
  }
  return {
    get renderer(){return renderer;},
    get state(){return state;},
    get error(){return lastError;},
    start() {
      if(inFlight)return inFlight;
      if(state==='ready')return Promise.resolve(renderer);
      if(state==='failed')return Promise.reject(lastError);
      return run(false,'initial');
    },
    restart(reason='manual') {return run(false,reason);},
    confirmFrame() {
      if(state!=='ready'||renderer==null)return;
      remainingAttempts=maximumAttempts;automaticFailed=false;
    },
    recover(reason='device-loss') {
      if(inFlight)return inFlight;
      if(automaticFailed)return Promise.reject(lastError);
      return run(true,reason);
    }
  };
}

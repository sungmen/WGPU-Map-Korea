// A style can accept a custom layer before its external raster tiles finish.
// Keep one renderer/data startup, but reinstall the overlay after a style swap.
export function connectNationalStartup({map,install,start,complete=()=>{},isClosed=()=>false,onError=()=>{}}) {
  let disposed=false,operation=null;
  const active=()=>!disposed&&!isClosed();
  function onStyleLoad() {
    if(!active())return;
    try {
      install();
      operation??=Promise.resolve().then(()=>active()?start():undefined)
        .then(()=>{if(active())complete();})
        .catch(error=>{if(active())onError(error);});
    }catch(error){onError(error);}
  }
  map.on('style.load',onStyleLoad);
  return {dispose(){if(disposed)return;disposed=true;map.off('style.load',onStyleLoad);}};
}

// The JS module namespace exists before its asynchronous WASM initialization.
// A ready renderer is the barrier: its creation has already awaited WASM.
export function createReadyFrameHandler({isClosed,isReady,capture,draw,onError}) {
  return (...args)=>{
    if(isClosed())return;
    try {
      if(!isReady())return;
      capture(...args);
      draw();
    }catch(error){onError(error);}
  };
}

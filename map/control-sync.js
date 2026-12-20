// History can restore form values after a new document initializes its map.
// A fresh document applies those values; BFCache keeps the existing app state.
export const mapLayerIds=Object.freeze(['ground','buildings','subway']);
const qualities=new Set(['economy','balanced','sharp']);
export function syncTerrainLegends(query,ground,slope) {
  query('#elevation-legend').hidden=!ground||slope;
  query('#slope-legend').hidden=!ground||!slope;
}
export function createMapControlSync({query,getState,apply,scope,
  initialOverrides={},schedule=callback=>setTimeout(callback,0),cancel=clearTimeout}) {
  let pending=null,disposed=false;
  const active=()=>!disposed&&!scope.disposed;
  const transparency=opacity=>Math.round((1-opacity)*100);
  function sync() {
    if(!active())return false;
    const state=getState();
    for(const id of mapLayerIds) {
      query('#'+id).checked=state.layers[id];
      const value=transparency(state.opacity[id]);
      query('#'+id+'-opacity').value=String(value);
      query('#'+id+'-opacity-value').textContent=value+'%';
    }
    query('#slope').checked=state.slope;syncTerrainLegends(query,state.layers.ground,state.slope);
    query('#quality').value=state.quality;
    query('#pitch').value=String(Math.round(state.pitch));query('#pitch-value').value=Math.round(state.pitch)+'°';
    for(const [id,pressed] of [['flat',state.pitch<1],['tilt',state.pitch>=1],
      ['normal',state.background==='normal'],['satellite',state.background==='satellite']]) {
      query('#'+id).classList.toggle('active',pressed);query('#'+id).setAttribute('aria-pressed',String(pressed));
    }
    return true;
  }
  function range(id,maximum,fallback) {
    const raw=query('#'+id).value,value=Number(raw);
    return typeof raw==='string'&&raw.trim()!==''&&Number.isFinite(value)&&value>=0&&value<=maximum?value:fallback;
  }
  return {
    sync,
    pageshow({persisted=false}={}) {
      if(!active())return false;
      if(pending!==null)cancel(pending);
      // Browsers may apply persisted form values after the pageshow dispatch.
      pending=schedule(()=>{
        pending=null;if(!active())return;
        if(!persisted) {
          const state=getState(),quality=query('#quality').value;
          apply({
            layers:Object.fromEntries(mapLayerIds.map(id=>[id,initialOverrides.layers?.[id]??query('#'+id).checked])),
            transparency:Object.fromEntries(mapLayerIds.map(id=>[id,range(id+'-opacity',100,transparency(state.opacity[id]))])),
            slope:initialOverrides.slope??query('#slope').checked,
            quality:qualities.has(quality)?quality:state.quality,pitch:initialOverrides.pitch??range('pitch',80,state.pitch)
          });
        }
        sync();
      });
      return true;
    },
    dispose(){if(disposed)return;disposed=true;if(pending!==null)cancel(pending);pending=null;}
  };
}

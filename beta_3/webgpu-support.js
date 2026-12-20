// Decides before the WASM renderer starts whether this browser can draw the 3D
// layer at all. An unsupported browser keeps the MapLibre basemap and its
// tools; retrying the renderer there cannot help, so the page explains it once
// instead of asking the user to reinitialize.
export const WEBGPU_UNSUPPORTED='webgpu-unsupported';

export class WebGpuUnsupportedError extends Error {
  constructor(reason){super('이 브라우저에서 WebGPU를 사용할 수 없습니다.');this.name='WebGpuUnsupportedError';this.code=WEBGPU_UNSUPPORTED;this.reason=reason;}
}

export const isWebGpuUnsupported=error=>error?.code===WEBGPU_UNSUPPORTED;

// `?webgpu=off` previews the fallback page in a browser that does support WebGPU.
export async function detectWebGpu({gpu=globalThis.navigator?.gpu,search=globalThis.location?.search??''}={}) {
  if(new URLSearchParams(search).get('webgpu')==='off')return {supported:false,reason:'forced'};
  if(!gpu||typeof gpu.requestAdapter!=='function')return {supported:false,reason:'no-api'};
  try {
    const adapter=await gpu.requestAdapter();
    return adapter?{supported:true,reason:null}:{supported:false,reason:'no-adapter'};
  }catch{
    return {supported:false,reason:'no-adapter'};
  }
}

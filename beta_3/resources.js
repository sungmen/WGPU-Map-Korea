// Browser transport only. Geometry, projection and ownership are Rust/WASM.
export const MIB=1048576;
// A failed transfer. `transient` marks failures a later request can fix: the
// network, the transfer deadline, and HTTP 408/429/5xx. A missing or
// forbidden file, and bytes that do not match their descriptor, are not.
export class DatasetRequestError extends Error {
  constructor(message,{cause,status,transient=false}={}){
    super(message,cause===undefined?undefined:{cause});
    this.name='DatasetRequestError';this.status=status;this.transient=transient;
  }
}
export const isTransientStatus=status=>status===408||status===429||(status>=500&&status<=599);
export function isTransientError(error) {
  return error instanceof DatasetRequestError?error.transient:error?.transient===true||error?.name==='TimeoutError';
}
export function datasetUrl(base,path) {
  if(typeof path!=='string'||!path||/[^A-Za-z0-9_./-]/.test(path)||
    path.split('/').some(part=>!part||part==='.'||part==='..'))throw new Error('자료 경로가 유효하지 않습니다.');
  const root=new URL(base,globalThis.location?.href??'http://localhost/');
  const url=new URL(path,root);
  if(url.origin!==root.origin||!url.pathname.startsWith(root.pathname))throw new Error('자료 범위를 벗어난 요청입니다.');
  return url.href;
}
export function validateDescriptor(d,maxBytes=4*MIB) {
  if(!d||typeof d.url!=='string'||!Number.isSafeInteger(d.byteLength)||d.byteLength<1||d.byteLength>maxBytes||
    !Number.isSafeInteger(d.compressedByteLength)||d.compressedByteLength<1||d.compressedByteLength>maxBytes+65536||
    !/^[0-9a-f]{64}$/.test(d.sha256??'')||!/^[0-9a-f]{64}$/.test(d.uncompressedSha256??''))throw new Error('자료 용량 또는 해시 명세가 유효하지 않습니다.');
  return d;
}
async function boundedBody(body,{limit,expected},signal) {
  if(!body)throw new Error('응답 내용이 없습니다.');
  const reader=body.getReader(),parts=[];let length=0;
  const destination=expected==null?null:new Uint8Array(expected);
  const cancel=()=>{void reader.cancel().catch(()=>{});};
  signal?.addEventListener('abort',cancel,{once:true});
  try {
    for(;;) {
      signal?.throwIfAborted();
      const {value,done}=await reader.read();
      signal?.throwIfAborted();
      if(done)break;
      if(length+value.byteLength>(expected??limit))throw new Error('자료가 허용 용량을 초과했습니다.');
      if(destination)destination.set(value,length);else parts.push(value);length+=value.byteLength;
    }
    if(expected!=null&&length!==expected)throw new Error('자료 용량이 명세와 다릅니다.');
    if(destination)return destination;
    const result=new Uint8Array(length);let offset=0;for(const part of parts){result.set(part,offset);offset+=part.byteLength;}return result;
  }catch(error){
    cancel();
    signal?.throwIfAborted();
    throw error;
  }finally{
    signal?.removeEventListener('abort',cancel);
    reader.releaseLock();
  }
}
export async function sha256(bytes) {
  const digest=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes));
  return Array.from(digest,b=>b.toString(16).padStart(2,'0')).join('');
}
// Each HTTP transfer has its own deadline, including consumption of the body.
export const TRANSFER_TIMEOUT_MS=30_000;
async function fetchBytes(base,path,signal,length,kind) {
  const deadline=AbortSignal.timeout(TRANSFER_TIMEOUT_MS);
  const requestSignal=signal?AbortSignal.any([signal,deadline]):deadline;
  // The caller's own abort stays an AbortError; the deadline is a transient failure.
  const interrupted=error=>{
    signal?.throwIfAborted();
    if(deadline.aborted)throw new DatasetRequestError(`${kind} 요청 시간 초과`,{cause:deadline.reason,transient:true});
    return error;
  };
  const url=datasetUrl(base,path);
  const response=await fetch(url,{signal:requestSignal,cache:'no-cache',redirect:'error'}).catch(error=>{
    interrupted(error);
    throw new DatasetRequestError(`${kind} 요청 실패`,{cause:error,transient:true});
  });
  if(!response.ok){
    void response.body?.cancel().catch(()=>{});
    const status=response.status;
    throw new DatasetRequestError(`${kind} 요청 실패 (${status})`,{status,transient:isTransientStatus(status)});
  }
  return boundedBody(response.body,length,requestSignal).catch(error=>{
    interrupted(error);
    if(error instanceof TypeError)throw new DatasetRequestError(`${kind} 응답 읽기 실패`,{cause:error,transient:true});
    throw error;
  });
}
export async function fetchCompressed(base,d,signal) {
  validateDescriptor(d);
  const bytes=await fetchBytes(base,d.url,signal,{expected:d.compressedByteLength},'자료');
  const digest=await sha256(bytes);
  signal?.throwIfAborted();
  if(digest!==d.sha256)throw new Error('압축 자료 해시가 명세와 다릅니다.');
  return bytes;
}
export async function decodePayload(compressed,d,signal) {
  signal?.throwIfAborted();validateDescriptor(d);
  const body=new Blob([compressed]).stream().pipeThrough(new DecompressionStream('gzip'));
  const bytes=await boundedBody(body,{expected:d.byteLength},signal);
  const digest=await sha256(bytes);
  signal?.throwIfAborted();
  if(digest!==d.uncompressedSha256)throw new Error('자료 해시가 명세와 다릅니다.');
  return bytes;
}
export async function fetchPageBytes(base,path,signal,maxBytes=4*MIB) {
  return fetchBytes(base,path,signal,{limit:maxBytes},'목록');
}
export async function verifyPageBytes(bytes,byteLength,digest,signal) {
  if(bytes.byteLength!==byteLength)throw new Error('목록 용량이 명세와 다릅니다.');
  if(digest&&await sha256(bytes)!==digest)throw new Error('목록 해시가 명세와 다릅니다.');
  signal?.throwIfAborted();
}
export async function fetchPage(base,path,signal,maxBytes=4*MIB) {
  const bytes=await fetchPageBytes(base,path,signal,maxBytes);
  return {value:JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(bytes)),byteLength:bytes.byteLength};
}
export async function loadApartmentIds(base,descriptor,signal) {
  if(!descriptor)return ()=>false;
  // A slow optional classification file must not hold up the map for a full tile timeout.
  const deadline=AbortSignal.timeout(5_000),classificationSignal=signal?AbortSignal.any([signal,deadline]):deadline;
  const compressed=await fetchCompressed(base,descriptor,classificationSignal);
  const raw=await decodePayload(compressed,descriptor,classificationSignal);
  const data=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(raw));
  const {way,relation}=data??{};
  for(const ids of [way,relation]) {
    if(!Array.isArray(ids)||ids.some((id,i)=>!Number.isSafeInteger(id)||id<=0||(i>0&&id<=ids[i-1])))
      throw new Error('아파트 식별자 목록이 유효하지 않습니다.');
  }
  const ways=Float64Array.from(way),relations=Float64Array.from(relation);
  return globalId=>{
    const [type,key]=globalId.split('/',2),id=Number(key);
    const ids=type==='way'?ways:type==='relation'?relations:null;
    if(!ids||!Number.isSafeInteger(id))return false;
    let start=0,end=ids.length;
    while(start<end) {
      const mid=(start+end)>>>1;
      if(ids[mid]<id)start=mid+1;else end=mid;
    }
    return ids[start]===id;
  };
}
export function createSerialDecoder() {
  let previous=Promise.resolve(),closed=false;
  return {
    run(action){const next=previous.then(()=>{if(closed)throw new DOMException('페이지 닫힘','AbortError');return action();});previous=next.catch(()=>{});return next;},
    close(){closed=true;}
  };
}
export function importMesh(module,vertices,indices,metadata,descriptor) {
  const ids=(metadata?.buildings??[]).map(b=>b.id);
  if(indices&&indices.byteLength%4)throw new Error('지형 인덱스 용량이 유효하지 않습니다.');
  const indexValues=indices?new Uint32Array(indices.buffer,indices.byteOffset,indices.byteLength/4):new Uint32Array();
  const maxBytes=4*MIB;
  return indices?module.CpuMesh.from_indexed_packed(vertices,descriptor.byteLength,descriptor.vertexCount,maxBytes,new Uint32Array(ids),indexValues):module.CpuMesh.from_packed(vertices,descriptor.byteLength,descriptor.vertexCount,maxBytes,new Uint32Array(ids));
}

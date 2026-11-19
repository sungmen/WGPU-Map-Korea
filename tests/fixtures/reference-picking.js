const MIN_W=1e-8;
const EDGE_EPSILON=1e-7;
const CLIP_PLANES=[
  p=>p[3]-MIN_W,
  p=>p[0]+p[3],p=>p[3]-p[0],
  p=>p[1]+p[3],p=>p[3]-p[1],
  p=>p[2],p=>p[3]-p[2]
];

function validViewport(viewport) {
  return viewport&&Number.isFinite(viewport.width)&&viewport.width>0
    &&Number.isFinite(viewport.height)&&viewport.height>0;
}
function validMatrix(matrix) {
  return matrix instanceof Float32Array&&matrix.length===16&&matrix.every(Number.isFinite);
}
function transform(x,y,z,matrix) {
  if(![x,y,z].every(Number.isFinite))return null;
  const result=[
    matrix[0]*x+matrix[4]*y+matrix[8]*z+matrix[12],
    matrix[1]*x+matrix[5]*y+matrix[9]*z+matrix[13],
    matrix[2]*x+matrix[6]*y+matrix[10]*z+matrix[14],
    matrix[3]*x+matrix[7]*y+matrix[11]*z+matrix[15]
  ];
  return result.every(Number.isFinite)?result:null;
}
function screenPoint(clip,viewport) {
  if(clip[3]<MIN_W)return null;
  const point={
    x:(clip[0]/clip[3]+1)*viewport.width/2,
    y:(1-clip[1]/clip[3])*viewport.height/2,
    depth:clip[2]/clip[3]
  };
  return Object.values(point).every(Number.isFinite)?point:null;
}

// Column-major WebGPU clip matrix; output uses CSS pixels, with Y down.
export function projectPoint(position,matrix,viewport) {
  if(!position||position.length<3||!validMatrix(matrix)||!validViewport(viewport))return null;
  const clip=transform(position[0],position[1],position[2],matrix);
  if(!clip||clip[3]<MIN_W||clip[2]<0||clip[2]>clip[3])return null;
  return screenPoint(clip,viewport);
}

// Clip before dividing by W so partially visible roofs/walls remain pickable.
function clipTriangle(vertices) {
  let polygon=vertices;
  for(const plane of CLIP_PLANES) {
    const distances=polygon.map(plane);
    if(!distances.every(Number.isFinite)||distances.every(distance=>distance<0))return [];
    if(distances.every(distance=>distance>=0))continue;
    const clipped=[];
    for(let i=0;i<polygon.length;i++) {
      const previous=(i+polygon.length-1)%polygon.length;
      const a=polygon[previous],b=polygon[i],da=distances[previous],db=distances[i];
      if((da>=0)!==(db>=0)) {
        const t=da/(da-db);
        clipped.push(a.map((value,axis)=>value+(b[axis]-value)*t));
      }
      if(db>=0)clipped.push(b);
    }
    polygon=clipped;
    if(polygon.length<3)return [];
  }
  return polygon;
}
function triangleDepth(a,b,c,point) {
  const area=(b.y-c.y)*(a.x-c.x)+(c.x-b.x)*(a.y-c.y);
  if(!Number.isFinite(area)||Math.abs(area)<1e-9)return null;
  const u=((b.y-c.y)*(point.x-c.x)+(c.x-b.x)*(point.y-c.y))/area;
  const v=((c.y-a.y)*(point.x-c.x)+(a.x-c.x)*(point.y-c.y))/area;
  const w=1-u-v;
  if(![u,v,w].every(Number.isFinite)||Math.min(u,v,w)<-EDGE_EPSILON)return null;
  // NDC depth is linear in screen-space barycentric coordinates.
  const depth=u*a.depth+v*b.depth+w*c.depth;
  return Number.isFinite(depth)&&depth>=-EDGE_EPSILON&&depth<=1+EDGE_EPSILON
    ?Math.max(0,Math.min(1,depth)):null;
}

// Mesh format: XYZ, normal XYZ, RGB, feature ID; three vertices per triangle.
export function pickBuildings(mesh,matrix,point,viewport) {
  if(!(mesh instanceof Float32Array)||mesh.length%30!==0||!validMatrix(matrix)||!validViewport(viewport)
    ||!point||!Number.isFinite(point.x)||!Number.isFinite(point.y)
    ||point.x<0||point.y<0||point.x>viewport.width||point.y>viewport.height)return [];
  const hits=new Map();
  for(let offset=0;offset<mesh.length;offset+=30) {
    const id=mesh[offset+9];
    if(!Number.isInteger(id)||mesh[offset+19]!==id||mesh[offset+29]!==id)continue;
    const vertices=[0,10,20].map(step=>transform(mesh[offset+step],mesh[offset+step+1],mesh[offset+step+2],matrix));
    if(vertices.some(vertex=>vertex===null))continue;
    const polygon=clipTriangle(vertices).map(vertex=>screenPoint(vertex,viewport));
    if(polygon.some(vertex=>vertex===null))continue;
    for(let i=1;i<polygon.length-1;i++) {
      const depth=triangleDepth(polygon[0],polygon[i],polygon[i+1],point);
      if(depth!==null&&(!hits.has(id)||depth<hits.get(id)))hits.set(id,depth);
    }
  }
  return [...hits].map(([id,depth])=>({id,depth})).sort((a,b)=>a.depth-b.depth||a.id-b.id);
}

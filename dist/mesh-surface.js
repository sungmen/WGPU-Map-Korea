import {mercator,metersToMercator} from './projection.js';

const CONTOUR_ID=-3;
const MAX_TRIANGLE_CELLS=16;
const BARYCENTRIC_EPSILON=1e-8;
const MERCATOR_LATITUDE_LIMIT=85.0511287798066;

function bounds(triangles) {
  let minX=Infinity,maxX=-Infinity,minZ=Infinity,maxZ=-Infinity;
  for(const triangle of triangles) {
    minX=Math.min(minX,triangle.minX);maxX=Math.max(maxX,triangle.maxX);
    minZ=Math.min(minZ,triangle.minZ);maxZ=Math.max(maxZ,triangle.maxZ);
  }
  return {minX,maxX,minZ,maxZ};
}

// Rare triangles spanning many cells use a bounding-volume tree rather than
// filling an enormous cell rectangle or scanning the whole mesh per query.
function tree(triangles) {
  if(!triangles.length)return null;
  const node=bounds(triangles);
  if(triangles.length<=8)return {...node,triangles};
  const axis=node.maxX-node.minX>=node.maxZ-node.minZ?'X':'Z';
  triangles.sort((a,b)=>(a['min'+axis]+a['max'+axis])-(b['min'+axis]+b['max'+axis]));
  const middle=Math.floor(triangles.length/2);
  return {...node,left:tree(triangles.slice(0,middle)),right:tree(triangles.slice(middle))};
}

export function createMeshSurfaceSampler(layer) {
  const mesh=layer?.uploadedMesh??layer?.mesh,metadata=layer?.metadata;
  if(!(mesh instanceof Float32Array)||mesh.length%30!==0) {
    throw new TypeError('Surface mesh must contain complete 10-float triangle vertices');
  }
  const extent=metadata?.extent_m,step=metadata?.mesh_step_m??metadata?.grid_step_m;
  const origin=metadata?.origin;
  if(!Number.isFinite(extent)||extent<=0||!Number.isFinite(step)||step<=0) {
    throw new RangeError('Surface extent and mesh step must be finite and positive');
  }
  if(!Number.isFinite(origin?.lon)||Math.abs(origin.lon)>180||
    !Number.isFinite(origin?.lat)||Math.abs(origin.lat)>MERCATOR_LATITUDE_LIMIT) {
    throw new RangeError('Surface origin must be a supported longitude/latitude');
  }
  const count=mesh.length/10;
  for(const key of ['vertex_count','surface_vertex_count']) {
    const declared=metadata[key];
    if(declared!==undefined&&(!Number.isSafeInteger(declared)||declared<0||declared%3!==0||declared>count)) {
      throw new RangeError(`Invalid surface ${key}`);
    }
  }
  if(metadata.vertex_count!==undefined&&metadata.vertex_count!==count) {
    throw new RangeError('Surface vertex count does not match the displayed mesh');
  }
  for(const value of mesh)if(!Number.isFinite(value))throw new TypeError('Surface mesh contains a non-finite value');
  const cells=Math.ceil(2*extent/step);
  if(!Number.isSafeInteger(cells)||cells<1||!Number.isSafeInteger(cells*cells)) {
    throw new RangeError('Surface grid is too large to index safely');
  }
  const cell=value=>Math.max(0,Math.min(cells-1,Math.floor((value+extent)/step)));
  const index=new Map(),broad=[],worldOrigin=mercator(origin.lon,origin.lat),scale=metersToMercator(origin.lat);
  let surfaceVertices=0;
  for(let offset=0;offset<mesh.length;offset+=30) {
    // Identify contours by their feature IDs, including when triangle order was
    // rearranged. surface_vertex_count is checked, not treated as an array prefix.
    if([mesh[offset+9],mesh[offset+19],mesh[offset+29]].includes(CONTOUR_ID))continue;
    surfaceVertices+=3;
    const ax=mesh[offset],az=mesh[offset+2],bx=mesh[offset+10],bz=mesh[offset+12],cx=mesh[offset+20],cz=mesh[offset+22];
    const denominator=(bz-cz)*(ax-cx)+(cx-bx)*(az-cz);
    if(denominator===0)continue;
    const triangle={offset,denominator,minX:Math.min(ax,bx,cx),maxX:Math.max(ax,bx,cx),
      minZ:Math.min(az,bz,cz),maxZ:Math.max(az,bz,cz)};
    if(triangle.maxX<-extent||triangle.minX>extent||triangle.maxZ<-extent||triangle.minZ>extent)continue;
    const x0=cell(triangle.minX),x1=cell(triangle.maxX),z0=cell(triangle.minZ),z1=cell(triangle.maxZ);
    if((x1-x0+1)*(z1-z0+1)>MAX_TRIANGLE_CELLS) {broad.push(triangle);continue;}
    for(let row=z0;row<=z1;row++)for(let col=x0;col<=x1;col++) {
      const key=row*cells+col;
      if(!index.has(key))index.set(key,[]);
      index.get(key).push(triangle);
    }
  }
  if(metadata.surface_vertex_count!==undefined&&metadata.surface_vertex_count!==surfaceVertices) {
    throw new RangeError('Surface vertex count does not match the non-contour triangles');
  }
  const broadTree=tree(broad);

  function triangleHeight(triangle,x,z) {
    if(x<triangle.minX||x>triangle.maxX||z<triangle.minZ||z>triangle.maxZ)return null;
    const offset=triangle.offset;
    const ax=mesh[offset],az=mesh[offset+2],bx=mesh[offset+10],bz=mesh[offset+12],cx=mesh[offset+20],cz=mesh[offset+22];
    const a=((bz-cz)*(x-cx)+(cx-bx)*(z-cz))/triangle.denominator;
    const b=((cz-az)*(x-cx)+(ax-cx)*(z-cz))/triangle.denominator,c=1-a-b;
    if(a<-BARYCENTRIC_EPSILON||b<-BARYCENTRIC_EPSILON||c<-BARYCENTRIC_EPSILON||
      a>1+BARYCENTRIC_EPSILON||b>1+BARYCENTRIC_EPSILON||c>1+BARYCENTRIC_EPSILON)return null;
    return a*mesh[offset+1]+b*mesh[offset+11]+c*mesh[offset+21];
  }
  function treeHeight(node,x,z) {
    if(!node||x<node.minX||x>node.maxX||z<node.minZ||z>node.maxZ)return null;
    if(node.triangles) {
      for(const triangle of node.triangles) {
        const height=triangleHeight(triangle,x,z);if(height!==null)return height;
      }
      return null;
    }
    return treeHeight(node.left,x,z)??treeHeight(node.right,x,z);
  }
  function local(x,z) {
    if(!Number.isFinite(x)||!Number.isFinite(z)||Math.abs(x)>extent||Math.abs(z)>extent)return null;
    for(const triangle of index.get(cell(z)*cells+cell(x))??[]) {
      const height=triangleHeight(triangle,x,z);if(height!==null)return height;
    }
    return treeHeight(broadTree,x,z);
  }
  function geographic(lon,lat) {
    if(!Number.isFinite(lon)||Math.abs(lon)>180||!Number.isFinite(lat)||Math.abs(lat)>MERCATOR_LATITUDE_LIMIT)return null;
    const point=mercator(lon,lat),worldX=point.x-worldOrigin.x;
    let x=(worldX-Math.round(worldX))/scale,z=(point.y-worldOrigin.y)/scale;
    // A projected boundary may differ by nanometers after a longitude/latitude
    // roundtrip. Local queries retain strict outside-coverage rejection.
    const epsilon=Math.max(1e-7,extent*Number.EPSILON*32);
    if(Math.abs(Math.abs(x)-extent)<epsilon)x=Math.sign(x)*extent;
    if(Math.abs(Math.abs(z)-extent)<epsilon)z=Math.sign(z)*extent;
    return local(x,z);
  }
  return {local,geographic};
}

import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync,statSync} from 'node:fs';
import {gunzipSync,inflateSync} from 'node:zlib';
import {createHash} from 'node:crypto';
import {groundSampler,lngLatToLocal,validateMesh} from '../dist/beta_2/data-loader.js';
import {localToLngLat} from '../dist/projection.js';
import {pathToFileURL} from 'node:url';
import {join} from 'node:path';

const root=new URL('../dist/beta_2/',import.meta.url);
const dataFile=path=>process.env.WGPU_SEOUL_DATA?pathToFileURL(join(process.env.WGPU_SEOUL_DATA,path.replace(/^data\//,''))):new URL(path,root);
function readJson(path) {
  const bytes=readFileSync(dataFile(path));
  return JSON.parse((path.endsWith('.gz')?gunzipSync(bytes):bytes).toString('utf8'));
}
const terrain=readJson('data/terrain-catalog.json');
const buildings=readJson('data/buildings-catalog.json');
const boundary=readJson('data/boundary.geojson');
const subway=readJson('data/subway.json');
const ground=readJson('data/ground-grid.json');
const gridBytes=readFileSync(dataFile('data/ground-grid.bin'));
const grid=new Float32Array(gridBytes.buffer,gridBytes.byteOffset,gridBytes.byteLength/4);
const sample=groundSampler(ground,grid);
const sha256=bytes=>createHash('sha256').update(bytes).digest('hex');
const meshCache=new Map();
const near=(a,b,tolerance=1e-5)=>assert.ok(Math.abs(a-b)<=tolerance,`${a} differs from ${b}`);

function readMesh(descriptor) {
  if(meshCache.has(descriptor.url))return meshCache.get(descriptor.url);
  assert.match(descriptor.url,/^data\/[a-zA-Z0-9_./-]+\.bin\.gz$/);
  assert.ok(!descriptor.url.includes('..'));
  const bytes=readFileSync(dataFile(descriptor.url));
  assert.equal(bytes[0],0x1f);assert.equal(bytes[1],0x8b);
  if(descriptor.compressedByteLength!==undefined)assert.equal(bytes.length,descriptor.compressedByteLength);
  const inflated=gunzipSync(bytes);
  const buffer=inflated.buffer.slice(inflated.byteOffset,inflated.byteOffset+inflated.byteLength);
  const mesh=validateMesh(buffer,descriptor);
  if(descriptor.sha256)assert.equal(sha256(bytes),descriptor.sha256);
  if(descriptor.uncompressedSha256)assert.equal(sha256(inflated),descriptor.uncompressedSha256);
  meshCache.set(descriptor.url,mesh);
  return mesh;
}

function groundCell(x,z) {
  const step=ground.grid.step_m,size=ground.grid.columns,extent=ground.extent_m;
  const col=(x+extent)/step,row=(z+extent)/step;
  const a=Math.min(Math.floor(col),size-2),b=Math.min(Math.floor(row),size-2);
  return {fx:col-a,fz:row-b,a:grid[b*size+a],b:grid[b*size+a+1],
    c:grid[(b+1)*size+a],d:grid[(b+1)*size+a+1]};
}

function triangleGround(x,z) {
  const {a,b,c,d,fx,fz}=groundCell(x,z);
  return fx+fz<=1?a+(b-a)*fx+(c-a)*fz:d+(c-d)*(1-fx)+(b-d)*(1-fz);
}

function closestBuildingTile(lon,lat) {
  const [x,z]=lngLatToLocal(lon,lat,ground.origin);
  return [...buildings.tiles].sort((a,b)=>{
    const distance=tile=>Math.hypot((tile.bounds[0]+tile.bounds[2])/2-x,(tile.bounds[1]+tile.bounds[3])/2-z);
    return distance(a)-distance(b);
  })[0];
}

test('Seoul catalogs share one coordinate frame and completely cover the administrative boundary',()=>{
  for(const metadata of [terrain,buildings,subway])assert.deepEqual(metadata.origin,ground.origin);
  assert.deepEqual(ground.origin,{lon:126.978,lat:37.5665});
  assert.equal(ground.extent_m,23040);
  assert.deepEqual(ground.grid,{columns:1537,rows:1537,step_m:30});
  assert.equal(gridBytes.length,ground.byteLength);
  assert.equal(grid.length,ground.grid.columns*ground.grid.rows);
  assert.deepEqual(terrain.bounds,ground.bounds);
  const [west,south,east,north]=terrain.bounds;
  assert.ok(west<buildings.bounds[0]&&south<buildings.bounds[1]&&east>buildings.bounds[2]&&north>buildings.bounds[3]);
  assert.equal(boundary.type,'Feature');assert.equal(boundary.geometry.type,'Polygon');
  assert.equal(boundary.properties.osmRelationId,buildings.osmBoundaryRelationId);
  assert.equal(boundary.properties.osmRelationId,2297418);
  const all=boundary.geometry.coordinates.flat();
  for(const ring of boundary.geometry.coordinates)assert.deepEqual(ring[0],ring.at(-1));
  assert.deepEqual([
    Math.min(...all.map(p=>p[0])),Math.min(...all.map(p=>p[1])),
    Math.max(...all.map(p=>p[0])),Math.max(...all.map(p=>p[1])),
  ],buildings.bounds);
  for(const [lon,lat] of all)assert.ok(lon>=west&&lon<=east&&lat>=south&&lat<=north);
  const [actualWest,actualNorth]=localToLngLat(-23040,-23040,ground.origin);
  const [actualEast,actualSouth]=localToLngLat(23040,23040,ground.origin);
  [actualWest,actualSouth,actualEast,actualNorth].forEach((v,i)=>near(v,terrain.bounds[i],1e-10));
});

test('all Seoul tile IDs, bounds and catalog totals remain valid without loading every mesh',()=>{
  const ids=new Set(),terrainKeys=new Set(),buildingKeys=new Set();
  for(const [catalog,keys] of [[terrain,terrainKeys],[buildings,buildingKeys]])for(const tile of catalog.tiles) {
    assert.ok(Number.isInteger(tile.gpuId)&&tile.gpuId>0&&!ids.has(tile.gpuId));ids.add(tile.gpuId);
    assert.ok(!keys.has(tile.key));keys.add(tile.key);
    const [x0,z0,x1,z1]=tile.bounds;
    assert.ok(tile.bounds.every(Number.isFinite)&&x0<x1&&z0<z1);
    assert.ok(x0>=-23040&&z0>=-23040&&x1<=23040&&z1<=23040);
    const descriptors=tile.lods?Object.values(tile.lods):[tile];
    for(const descriptor of descriptors) {
      assert.ok(Number.isInteger(descriptor.vertexCount)&&descriptor.vertexCount>0&&descriptor.vertexCount%3===0);
      assert.equal(descriptor.byteLength,descriptor.vertexCount*40);
      assert.equal(statSync(dataFile(descriptor.url)).size,descriptor.compressedByteLength);
    }
    if(tile.lods) {
      assert.equal(x1-x0,3840);assert.equal(z1-z0,3840);
      for(const [name,step] of [['coarse',120],['medium',60],['fine',30]]) {
        assert.equal(tile.lods[name].step,step);
        assert.equal(tile.lods[name].vertexCount,(3840/step)**2*6);
      }
    } else {
      assert.ok(tile.buildingCount>0&&tile.buildingCount<=buildings.maxTileBuildings);
      assert.ok(tile.byteLength<=buildings.maxTileBytes);
    }
  }
  assert.equal(terrainKeys.size,144);
  for(let row=0;row<12;row++)for(let col=0;col<12;col++)assert.ok(terrainKeys.has(`${col}-${row}`));
  for(const [field,total] of [['buildingCount','totalBuildings'],['vertexCount','totalVertexCount'],['byteLength','totalByteLength'],['compressedByteLength','totalCompressedByteLength']])
    assert.equal(buildings.tiles.reduce((sum,tile)=>sum+tile[field],0),buildings[total]);
  assert.equal(['registered','estimated','unknown'].reduce((sum,name)=>sum+buildings.counts[name],0),buildings.totalBuildings);
  assert.equal(sha256(gridBytes),buildings.groundGridSha256);
  assert.match(buildings.heightPolicy,/unknown-height display marker/);
  assert.match(buildings.heightPolicy,/not official surveyed heights/);
});

test('retained Seoul ground keeps actual city and mountain variation at height scale one',()=>{
  assert.equal(ground.exaggeration,1);assert.equal(terrain.exaggeration,1);
  assert.equal(ground.vertical_datum,'EGM2008');
  assert.match(ground.height_type,/DSM/);assert.match(ground.height_type,/Not a surveyed/);
  const town=sample(126.978,37.5665),namsan=sample(126.9887,37.5512),bukhansan=sample(126.9776,37.6587);
  assert.ok(town>10&&town<80);assert.ok(namsan>200&&namsan<300);assert.ok(bukhansan>600&&bukhansan<800);
  near(town,grid[(1537**2-1)/2],1e-5);
  assert.equal(sample(126.4,37.56),null);
});

test('all compressed Seoul building metadata remains lossless with matching byte counts and hashes',()=>{
  for(const tile of buildings.tiles) {
    assert.match(tile.metadataUrl,/\.json\.gz$/);
    const bytes=readFileSync(dataFile(tile.metadataUrl));
    assert.equal(bytes[0],0x1f);assert.equal(bytes[1],0x8b);
    assert.equal(bytes.length,tile.metadataCompressedByteLength);
    assert.equal(sha256(bytes),tile.metadataCompressedSha256);
    const inflated=gunzipSync(bytes);
    assert.equal(inflated.length,tile.metadataByteLength);
    assert.equal(sha256(inflated),tile.metadataSha256);
    const metadata=JSON.parse(inflated.toString('utf8'));
    assert.deepEqual(metadata.origin,buildings.origin);
    assert.equal(metadata.vertexCount,tile.vertexCount);
    assert.equal(metadata.buildings.length,tile.buildingCount);
    assert.equal(new Set(metadata.buildings.map(building=>building.id)).size,tile.buildingCount);
  }
});

test('Seoul DEM coverage has local files and its fallback encodes zero elevation',()=>{
  const metadata=readJson('data/terrain/dem-keys.json');
  assert.deepEqual(metadata.bounds,terrain.bounds);
  assert.equal(metadata.exaggeration,1);assert.equal(metadata.encoding,'mapbox');
  assert.equal(metadata.tileSize,256);assert.equal(metadata.minzoom,10);assert.equal(metadata.maxzoom,13);
  assert.equal(new Set(metadata.keys).size,metadata.keys.length);
  for(const key of metadata.keys) {
    assert.match(key,/^1[0-3]\/[0-9]+\/[0-9]+$/);
    assert.ok(statSync(dataFile(`data/terrain/dem/${key}.png`)).size>0);
  }
  const bytes=readFileSync(dataFile(metadata.fallback_url));
  assert.deepEqual(bytes.subarray(0,8),Buffer.from([137,80,78,71,13,10,26,10]));
  const chunks=[];
  for(let offset=8;offset<bytes.length;) {
    const size=bytes.readUInt32BE(offset),kind=bytes.toString('ascii',offset+4,offset+8);
    if(kind==='IDAT')chunks.push(bytes.subarray(offset+8,offset+8+size));
    offset+=size+12;
  }
  const scan=inflateSync(Buffer.concat(chunks));
  assert.equal(scan.length,256*769);
  for(let row=0;row<256;row++) {
    assert.equal(scan[row*769],0);
    for(let col=0;col<256;col++) {
      const offset=row*769+1+col*3;
      assert.equal(scan[offset]*65536+scan[offset+1]*256+scan[offset+2],100000);
    }
  }
});

test('representative gzip terrain LODs use identical common-grid heights and normals',()=>{
  for(const key of ['0-0','5-5','5-3']) {
    const tile=terrain.tiles.find(item=>item.key===key);
    const fine=readMesh(tile.lods.fine),points=new Map();
    for(let offset=0;offset<fine.length;offset+=10) {
      const x=fine[offset],z=fine[offset+2];
      const col=(x+23040)/30,row=(z+23040)/30;
      assert.equal(fine[offset+1],grid[row*1537+col]);
      assert.equal(fine[offset+9],-1);
      points.set(`${x},${z}`,Array.from(fine.subarray(offset+1,offset+6)));
    }
    for(const level of ['coarse','medium']) {
      const mesh=readMesh(tile.lods[level]);
      for(let offset=0;offset<mesh.length;offset+=10) {
        const common=points.get(`${mesh[offset]},${mesh[offset+2]}`);
        assert.ok(common);assert.deepEqual(Array.from(mesh.subarray(offset+1,offset+6)),common);
        near(Math.hypot(...mesh.subarray(offset+3,offset+6)),1,1e-5);
      }
    }
  }
});

test('representative building bottoms match the displayed fine 30m terrain triangles',t=>{
  assert.match(buildings.groundPolicy,/fine 30m triangle interpolation/);
  assert.match(buildings.groundPolicy,/same diagonal as displayed fine terrain/);
  let contacts=0,maxDifference=0;
  for(const tile of [closestBuildingTile(126.978,37.5665),closestBuildingTile(126.9887,37.5512)]) {
    const metadata=readJson(tile.metadataUrl);
    assert.deepEqual(metadata.origin,ground.origin);assert.equal(metadata.vertexCount,tile.vertexCount);
    const records=new Map(metadata.buildings.map(building=>[building.id,building]));
    assert.equal(records.size,tile.buildingCount);
    const mesh=readMesh(tile);
    for(let offset=0;offset<mesh.length;offset+=10) {
      const record=records.get(mesh[offset+9]);assert.ok(record);
      const x=mesh[offset],z=mesh[offset+2],height=mesh[offset+1];
      const baseline=triangleGround(x,z);
      const relative=height-baseline;
      // Original footprint coordinates are float64 during generation and
      // float32 in the GPU buffer. Bound that conversion error to 5 mm.
      assert.ok(Math.abs(relative-record.minHeight)<.005||Math.abs(relative-record.renderHeight)<.005);
      if(Math.abs(relative-record.minHeight)<.005) {
        contacts++;
        const difference=Math.abs(height-record.minHeight-baseline);
        assert.ok(difference<.005);
        maxDifference=Math.max(maxDifference,difference);
      }
    }
  }
  assert.ok(contacts>100);
  t.diagnostic(`Sampled ${contacts} footing vertices; max footing/fine terrain difference ${(maxDifference*1000).toFixed(3)} mm.`);
});

test('all eight Seoul subway line and station records retain finite depth-approximation metadata',()=>{
  assert.match(subway.height_method,/official station depth/);
  assert.match(subway.height_method,/Display approximation/);
  assert.match(subway.height_method,/no surveyed tunnel elevations/);
  assert.deepEqual(subway.lines.map(line=>line.line).sort((a,b)=>a-b),[1,2,3,4,5,6,7,8]);
  for(const line of subway.lines) {
    assert.ok(Number.isFinite(line.length_m)&&line.length_m>0);
    assert.equal(line.color.length,3);assert.ok(line.color.every(value=>Number.isFinite(value)&&value>=0&&value<=1));
  }
  assert.ok(subway.stations.length>200&&subway.paths>0);
  for(const station of subway.stations) {
    assert.ok([station.lon,station.lat,station.x,station.z,station.depth_m,station.rail_elevation_m].every(Number.isFinite));
    // Signed depth also represents elevated tracks; preserve official values.
    assert.ok(station.line>=1&&station.line<=8);
    assert.ok(Math.abs(station.x)<=23040&&Math.abs(station.z)<=23040);
    near(sample(station.lon,station.lat)-station.depth_m,station.rail_elevation_m,.02);
  }
  const mesh=readMesh({url:'data/subway.bin.gz',byteLength:subway.byteLength,vertexCount:subway.vertexCount});
  assert.ok(mesh.length>0);
  for(let offset=0;offset<mesh.length;offset+=10*137) {
    assert.ok(Math.abs(mesh[offset])<=23040&&Math.abs(mesh[offset+2])<=23040);
    near(Math.hypot(...mesh.subarray(offset+3,offset+6)),1,1e-5);
  }
});

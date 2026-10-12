import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {gunzipSync} from 'node:zlib';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';
import {join} from 'node:path';

const root=new URL('../dist/beta_2/',import.meta.url);
const dataFile=path=>process.env.WGPU_SEOUL_DATA?
  pathToFileURL(join(process.env.WGPU_SEOUL_DATA,path.replace(/^data\//,''))):new URL(path,root);
const read=path=>readFileSync(dataFile(path));
const json=path=>JSON.parse(read(path));
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
const catalogBytes=read('data/overview-catalog.json');
const catalog=JSON.parse(catalogBytes);
const sourceBytes=read('data/buildings-catalog.json');
const source=JSON.parse(sourceBytes);
const terrain=json('data/terrain-catalog.json');
const groundMetaBytes=read('data/ground-grid.json');
const ground=JSON.parse(groundMetaBytes);
const gridBytes=read('data/ground-grid.bin');
const lods=[['coarse',120],['medium',60],['fine',30]];
const stride=48;

function loadInstances(tile,lod) {
  return gunzipSync(read(tile.lods[lod].url));
}

function signature(bytes,offset) {
  // Exclude only ground corners, which deliberately differ between terrain LODs.
  const key=Buffer.allocUnsafe(32);
  bytes.copy(key,0,offset,offset+16);
  bytes.copy(key,16,offset+32,offset+48);
  return key.toString('hex');
}

function expectedInstances() {
  const expected=new Map(),uniqueIds=new Set();
  const counts={'OSM height':0,'building:levels':0,unknown:0};
  for(let index=0;index<source.tiles.length;index++) {
    const tile=source.tiles[index];
    const metadata=JSON.parse(gunzipSync(read(tile.metadataUrl)));
    assert.equal(metadata.key,tile.key);
    assert.deepEqual(metadata.origin,source.origin);
    assert.equal(metadata.buildings.length,tile.buildingCount);
    for(const record of metadata.buildings) {
      assert.equal(typeof record.globalId,'string');
      assert.ok(!uniqueIds.has(record.globalId),`Duplicate source ${record.globalId}`);
      uniqueIds.add(record.globalId);
      assert.ok(Object.hasOwn(counts,record.source));
      counts[record.source]++;
      assert.equal(record.bounds.length,4);
      const minimum=record.baseHeight-record.groundElevation;
      assert.ok([...record.bounds,minimum,record.renderHeight].every(Number.isFinite));
      assert.ok(minimum>=0&&record.renderHeight>minimum);
      if(record.source==='unknown')assert.equal(record.renderHeight,1.5);
      const bytes=Buffer.alloc(stride);
      record.bounds.forEach((value,i)=>bytes.writeFloatLE(value,i*4));
      bytes.writeFloatLE(minimum,32);bytes.writeFloatLE(record.renderHeight,36);
      bytes.set(record.source==='unknown'?[184,196,201,255]:[224,230,232,255],40);
      bytes.writeUInt32LE(index+1,44);
      const key=signature(bytes,0);
      expected.set(key,(expected.get(key)??0)+1);
    }
  }
  assert.equal(uniqueIds.size,166110);
  assert.equal(counts['OSM height'],source.counts.registered);
  assert.equal(counts['building:levels'],source.counts.estimated);
  assert.equal(counts.unknown,source.counts.unknown);
  assert.deepEqual(counts,catalog.counts);
  return expected;
}

function triangleGround(x,z,step) {
  const size=ground.grid_size;
  const nodeStride=step/ground.grid_step_m;
  const cells=(size-1)/nodeStride;
  const col=(x+ground.extent_m)/step,row=(z+ground.extent_m)/step;
  const a=Math.min(Math.floor(col),cells-1),b=Math.min(Math.floor(row),cells-1);
  const fx=col-a,fz=row-b;
  const at=(r,c)=>gridBytes.readFloatLE((r*nodeStride*size+c*nodeStride)*4);
  const nw=at(b,a),sw=at(b+1,a),ne=at(b,a+1),se=at(b+1,a+1);
  return fx+fz<=1?nw+(ne-nw)*fx+(sw-nw)*fz:
    se+(sw-se)*(1-fx)+(ne-se)*(1-fz);
}

test('Seoul overview preserves its exact source mapping, coordinate frame and bounded per-LOD budget',()=>{
  assert.equal(catalog.formatVersion,1);assert.equal(catalog.instanceStride,stride);
  assert.equal(catalog.totalBuildings,166110);assert.equal(catalog.instanceCount,166110);
  assert.equal(catalog.tiles.length,57);assert.equal(catalog.sourceTiles.length,777);
  assert.equal(catalog.sourceTiles.length,source.tiles.length);
  assert.equal(catalog.sourceCatalogSha256,hash(sourceBytes));
  assert.equal(catalog.groundGridSha256,hash(gridBytes));
  assert.equal(catalog.groundGridMetadataSha256,hash(groundMetaBytes));
  for(const item of [source,terrain,ground])assert.deepEqual(catalog.origin,item.origin);
  assert.equal(catalog.source,source.source);assert.equal(catalog.license,source.license);
  assert.equal(catalog.heightPolicy,source.heightPolicy);
  assert.match(catalog.approximationPolicy,/axis-aligned/);
  assert.match(catalog.approximationPolicy,/unknown heights remain 1.5 m/);
  assert.match(catalog.groundPolicy,/coarse 120 m, medium 60 m, fine 30 m/);
  const occupied=new Set([...source.tiles,...terrain.tiles].map(tile=>tile.gpuId));
  const keys=new Set();
  for(let index=0;index<source.tiles.length;index++) {
    assert.deepEqual(catalog.sourceTiles[index],{
      id:index+1,key:source.tiles[index].key,bounds:source.tiles[index].bounds,
    });
  }
  for(let index=0;index<catalog.tiles.length;index++) {
    const tile=catalog.tiles[index];
    assert.equal(tile.gpuId,20000+index);
    assert.ok(!occupied.has(tile.gpuId));occupied.add(tile.gpuId);
    assert.ok(!keys.has(tile.key));keys.add(tile.key);
    assert.ok(Number.isInteger(tile.instanceCount)&&tile.instanceCount>0);
    assert.equal(tile.bounds.length,4);
    const [west,north,east,south]=tile.bounds;
    assert.ok(tile.bounds.every(Number.isFinite)&&west<east&&north<south);
    assert.ok(west>=-ground.extent_m&&north>=-ground.extent_m&&east<=ground.extent_m&&south<=ground.extent_m);
  }
  assert.equal(catalog.tiles.reduce((n,t)=>n+t.instanceCount,0),166110);
  assert.equal(catalog.maxVariantByteLength,8*1048576);
  for(const [lod,step] of lods) {
    const total=catalog.lods[lod];
    assert.equal(total.step,step);assert.equal(total.instanceCount,166110);
    assert.equal(total.byteLength,166110*stride);
    assert.ok(total.byteLength<=8*1048576);
    assert.equal(total.byteLength,catalog.tiles.reduce((n,t)=>n+t.lods[lod].byteLength,0));
    assert.equal(total.compressedByteLength,catalog.tiles.reduce((n,t)=>n+t.lods[lod].compressedByteLength,0));
  }
});

test('all 171 overview binaries retain hashes, 48-byte finite instances and exact chunk bounds',()=>{
  let files=0;
  const urls=new Set();
  for(const tile of catalog.tiles)for(const [lod,step] of lods) {
    const descriptor=tile.lods[lod];
    assert.match(descriptor.url,/^data\/overview\/x-?\d+-z-?\d+-(coarse|medium|fine)\.bin\.gz$/);
    assert.ok(descriptor.url.endsWith(`-${lod}.bin.gz`));
    assert.ok(!urls.has(descriptor.url));urls.add(descriptor.url);
    const compressed=read(descriptor.url),bytes=gunzipSync(compressed);
    assert.equal(compressed.length,descriptor.compressedByteLength);
    assert.equal(hash(compressed),descriptor.sha256);
    assert.equal(hash(bytes),descriptor.uncompressedSha256);
    assert.equal(descriptor.step,step);
    assert.equal(descriptor.instanceCount,tile.instanceCount);
    assert.equal(bytes.length,descriptor.byteLength);
    assert.equal(bytes.length,stride*descriptor.instanceCount);
    const union=[Infinity,Infinity,-Infinity,-Infinity];
    for(let offset=0;offset<bytes.length;offset+=stride) {
      for(let field=0;field<10;field++)assert.ok(Number.isFinite(bytes.readFloatLE(offset+field*4)));
      const west=bytes.readFloatLE(offset),north=bytes.readFloatLE(offset+4);
      const east=bytes.readFloatLE(offset+8),south=bytes.readFloatLE(offset+12);
      assert.ok(west<east&&north<south);
      union[0]=Math.min(union[0],west);union[1]=Math.min(union[1],north);
      union[2]=Math.max(union[2],east);union[3]=Math.max(union[3],south);
      const minimum=bytes.readFloatLE(offset+32),roof=bytes.readFloatLE(offset+36);
      assert.ok(minimum>=0&&roof>minimum);
      assert.ok([0xffc9c4b8,0xffe8e6e0].includes(bytes.readUInt32LE(offset+40)));
      const id=bytes.readUInt32LE(offset+44);assert.ok(id>=1&&id<=777);
    }
    assert.deepEqual(union,tile.bounds);
    files++;
  }
  assert.equal(files,171);
});

test('all three overview LODs preserve the complete original building bounds and height multiset',()=>{
  const expected=expectedInstances();
  for(const [lod] of lods) {
    const remaining=new Map(expected);
    let matched=0;
    for(const tile of catalog.tiles) {
      const bytes=loadInstances(tile,lod);
      for(let offset=0;offset<bytes.length;offset+=stride) {
        const key=signature(bytes,offset),count=remaining.get(key);
        assert.ok(count>0,`Unmatched or duplicate ${lod} instance in ${tile.key}`);
        if(count===1)remaining.delete(key);else remaining.set(key,count-1);
        if(bytes.readUInt32LE(offset+40)===0xffc9c4b8) {
          assert.equal(bytes.readFloatLE(offset+32),0);
          assert.equal(bytes.readFloatLE(offset+36),1.5);
        }
        matched++;
      }
    }
    assert.equal(matched,166110);assert.equal(remaining.size,0,`${lod} lost source buildings`);
  }
});

test('every overview corner matches its coarse, medium or fine terrain triangle within five millimeters',t=>{
  assert.equal(gridBytes.length,ground.grid_size**2*4);
  let corners=0,maxDifference=0;
  for(const [lod,step] of lods)for(const tile of catalog.tiles) {
    const bytes=loadInstances(tile,lod);
    for(let offset=0;offset<bytes.length;offset+=stride) {
      const west=bytes.readFloatLE(offset),north=bytes.readFloatLE(offset+4);
      const east=bytes.readFloatLE(offset+8),south=bytes.readFloatLE(offset+12);
      const coordinates=[[west,north],[west,south],[east,north],[east,south]];
      for(let corner=0;corner<4;corner++) {
        const [x,z]=coordinates[corner];
        const actual=bytes.readFloatLE(offset+16+corner*4),expected=triangleGround(x,z,step);
        const difference=Math.abs(actual-expected);
        assert.ok(difference<.005,`${lod} ${tile.key} corner ${corner}: ${actual} differs from ${expected}`);
        maxDifference=Math.max(maxDifference,difference);corners++;
      }
    }
  }
  assert.equal(corners,166110*3*4);
  t.diagnostic(`Checked ${corners} terrain contacts; max difference ${(maxDifference*1000).toFixed(3)} mm.`);
});

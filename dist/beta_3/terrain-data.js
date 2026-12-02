import {MIB,fetchPageBytes,verifyPageBytes} from './resources.js?v=stream-validation';

export const GRID_SIZE = 129;
const GRID = GRID_SIZE ** 2;
const DIGEST = /^[0-9a-f]{64}$/;
const utf8 = new TextDecoder('utf-8', {fatal: true});

export function tileCoordinates(key) {
  const [level, x, y] = key.split('/').map(Number);
  const side = 2 ** -level;
  const west = x * side;
  const north = y * side;
  return {level, side, bounds: [west, north, west + side, north + side], origin: [west, 0, north]};
}

function sameCoordinates(input, expected) {
  return Array.isArray(input) && input.length === expected.length && input.every((n, i) => n === expected[i]);
}

export async function readNode(base, dataset, stub, signal) {
  const {key, url, pageBytes, pageSha256} = stub;
  const {bounds, origin} = tileCoordinates(key);
  if (url !== `nodes/${key}.json` || !Number.isSafeInteger(pageBytes) || pageBytes < 1 || pageBytes > 4 * MIB ||
      !DIGEST.test(pageSha256 ?? '') || !sameCoordinates(stub.origin, origin) || !sameCoordinates(stub.bounds, bounds)) {
    throw new Error('지형 목록 명세가 유효하지 않습니다.');
  }
  const bytes = await fetchPageBytes(base, url, signal, pageBytes);
  await verifyPageBytes(bytes, pageBytes, pageSha256, signal);
  const node = JSON.parse(utf8.decode(bytes));
  if (node?.datasetId !== dataset || node.key !== key || !sameCoordinates(node.origin, origin) ||
      !sameCoordinates(node.bounds, bounds) || !Array.isArray(node.children) || node.children.length > 4) {
    throw new Error('지형 목록이 명세와 다릅니다.');
  }
  const terrain = node.terrain ?? null;
  if (terrain && (terrain.key !== `terrain:${key}` || terrain.gridSize !== GRID_SIZE ||
      !sameCoordinates(terrain.origin, origin) || !sameCoordinates(terrain.bounds, bounds) ||
      terrain.ground?.byteLength !== GRID * 4 || terrain.validity?.byteLength !== GRID)) {
    throw new Error('지형 격자가 명세와 다릅니다.');
  }
  return {children: node.children, terrain};
}

export async function readGround(terrain, read) {
  const packed = await read(terrain.ground);
  const validity = await read(terrain.validity);
  const bytes = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  const heights = new Float32Array(GRID);
  for (let i = 0; i < GRID; i++) {
    const height = bytes.getFloat32(4 * i, true);
    if (validity[i] > 1 || validity[i] === 1 && !Number.isFinite(height)) {
      throw new Error('유효하지 않은 지형 표본입니다.');
    }
    heights[i] = validity[i] === 1 ? height : 0;
  }
  return {heights, validity};
}

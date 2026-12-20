export const DEFAULT_APARTMENT_HEIGHT = 50;
export const DEFAULT_BUILDING_HEIGHT = 12;

const villaName = /(?:빌라|연립(?:주택)?|다세대(?:주택)?)\s*(?:[\p{L}\p{N}]{1,5}동|[0-9]+차)?$/u;
const apartmentName = /아파트\s*(?:[\p{L}\p{N}]{1,5}동|[0-9]+차)?$/u;

const VERTEX_BYTES = 28;
const INSTANCE_BYTES = 56;
const EARTH_CIRCUMFERENCE = 2 * Math.PI * 6371008.8;

function adjustHeight(view, offset, floor, ratio) {
  const height = view.getFloat32(offset, true);
  const adjusted = Math.fround(floor + (height - floor) * ratio);
  if (!Number.isFinite(adjusted)) throw new Error('추정 건물 높이 자료가 유효하지 않습니다.');
  view.setFloat32(offset, adjusted, true);
}

function estimatedHeight(building, isApartment) {
  const name = typeof building.name === 'string' ? building.name.trim() : '';
  // Low-rise multifamily buildings can also carry the broad OSM apartments tag.
  if (villaName.test(name)) return DEFAULT_BUILDING_HEIGHT;
  return building.building === 'apartments' || apartmentName.test(name) || isApartment(building.globalId)
    ? DEFAULT_APARTMENT_HEIGHT : DEFAULT_BUILDING_HEIGHT;
}

// Change only the Y coordinate of the verified footprint and its admission bounds.
// The source height remains unknown and the original picking identity stays intact.
export function applyEstimatedBuildingHeights(metadata, vertices, instances, isApartment = () => false) {
  const buildings = metadata?.buildings;
  if (!Array.isArray(buildings) || !buildings.some(building => building.source === 'unknown')) return false;

  const vertexCount = vertices.byteLength / VERTEX_BYTES;
  if (!Number.isInteger(vertexCount) || instances.byteLength !== buildings.length * INSTANCE_BYTES) {
    throw new Error('추정 건물 형상 범위가 유효하지 않습니다.');
  }
  const mesh = new DataView(vertices.buffer, vertices.byteOffset, vertices.byteLength);
  const bounds = new DataView(instances.buffer, instances.byteOffset, instances.byteLength);
  let changed = false;

  for (const [index, building] of buildings.entries()) {
    if (building.source !== 'unknown') continue;

    const [first, count] = building.vertexRange ?? [];
    const floorHeight = building.minHeight ?? 0;
    const thickness = building.renderHeight - floorHeight;
    const estimate = estimatedHeight(building, isApartment);
    const ratio = estimate / thickness;
    const roofHeight = floorHeight + estimate;
    const originY = metadata.origin?.[2];
    if (!Number.isSafeInteger(first) || first < 0 || !Number.isSafeInteger(count) ||
        count < 3 || count > vertexCount - first || !Number.isFinite(floorHeight) ||
        floorHeight < 0 || !Number.isFinite(ratio) || ratio <= 0 || !Number.isFinite(roofHeight) ||
        (floorHeight > 0 && !Number.isFinite(originY))) {
      throw new Error('추정 건물 외곽선 또는 기준 높이가 유효하지 않습니다.');
    }
    if (ratio === 1) continue;

    for (let i = first * VERTEX_BYTES, end = i + count * VERTEX_BYTES; i < end; i += VERTEX_BYTES) {
      const floor = floorHeight === 0 ? 0 : Math.fround(
        floorHeight * Math.cosh(Math.PI * (1 - 2 * (originY + mesh.getFloat32(i + 8, true)))) / EARTH_CIRCUMFERENCE
      );
      adjustHeight(mesh, i + 4, floor, ratio);
    }
    const instance = index * INSTANCE_BYTES;
    for (let corner = 0; corner < 16; corner += 4) {
      adjustHeight(bounds, instance + 32 + corner, bounds.getFloat32(instance + 16 + corner, true), ratio);
    }
    building.renderHeight = roofHeight;
    building.heightMeters = roofHeight;
    building.geometricErrorMeters = estimate;
    changed = true;
  }
  return changed;
}

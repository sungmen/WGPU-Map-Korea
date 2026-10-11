const FLOATS_PER_VERTEX = 10;
const GRID_LAYERS = new Set(['terrain', 'city']);
const MERCATOR_LATITUDE_LIMIT = 85.0511287798066;

function finitePositive(value) {
  return Number.isFinite(value) && value > 0;
}

function validBuildingId(id) {
  return Number.isInteger(id) && id > 0 && id < 1024;
}

export function validateMetadata(metadata, layerId) {
  if (!metadata || typeof metadata !== 'object' || Array.isArray(metadata)) {
    throw new Error('Layer metadata must be an object.');
  }
  if (!finitePositive(metadata.extent_m)) {
    throw new Error('Layer metadata extent_m must be positive and finite.');
  }
  if (metadata.vertex_count !== undefined &&
      (!Number.isSafeInteger(metadata.vertex_count) || metadata.vertex_count < 0)) {
    throw new Error('Layer metadata vertex_count must be a non-negative integer.');
  }
  if (layerId === 'buildings') {
    if (!Array.isArray(metadata.buildings)) {
      throw new Error('Building metadata must contain a buildings array.');
    }
    const ids = new Set();
    for (const building of metadata.buildings) {
      const id = building?.id;
      if (!validBuildingId(id)) {
        throw new Error('Building metadata IDs must be integers from 1 through 1023.');
      }
      if (ids.has(id)) {
        throw new Error(`Building metadata contains duplicate ID ${id}.`);
      }
      const bounds = building.bounds;
      if (!Array.isArray(bounds) || bounds.length !== 4 || !bounds.every(Number.isFinite) ||
          bounds[0] >= bounds[2] || bounds[1] >= bounds[3]) {
        throw new Error(`Building ${id} bounds must contain ordered finite minX, minZ, maxX, maxZ.`);
      }
      ids.add(id);
    }
  }
  if (GRID_LAYERS.has(layerId)) {
    const {grid_size: size, grid_step_m: step, origin} = metadata;
    if (!Number.isSafeInteger(size) || size < 2 || !Number.isSafeInteger(size * size)) {
      throw new Error('Terrain metadata grid_size must be an integer of at least 2.');
    }
    if (!finitePositive(step)) {
      throw new Error('Terrain metadata grid_step_m must be positive and finite.');
    }
    if (!origin || !Number.isFinite(origin.lon) || Math.abs(origin.lon) > 180 ||
        !Number.isFinite(origin.lat) || Math.abs(origin.lat) > MERCATOR_LATITUDE_LIMIT) {
      throw new Error('Terrain metadata origin must contain supported Web Mercator lon and lat.');
    }
    if (metadata.mesh_step_m !== undefined && !finitePositive(metadata.mesh_step_m)) {
      throw new Error('Terrain metadata mesh_step_m must be positive and finite.');
    }
    const surfaceCount = metadata.surface_vertex_count;
    if (surfaceCount !== undefined && (!Number.isSafeInteger(surfaceCount) || surfaceCount < 0 ||
        surfaceCount % 3 !== 0 || (metadata.vertex_count !== undefined && surfaceCount > metadata.vertex_count))) {
      throw new Error('Terrain metadata surface_vertex_count must contain complete triangles within the mesh.');
    }
    if (layerId === 'city' && (!finitePositive(metadata.edge_blend_m) || metadata.edge_blend_m > metadata.extent_m)) {
      throw new Error('City metadata edge_blend_m must be positive, finite, and within extent_m.');
    }
    const expectedExtent = (size - 1) * step / 2;
    if (Math.abs(expectedExtent - metadata.extent_m) > Math.max(1e-6, metadata.extent_m * 1e-6)) {
      throw new Error('Terrain grid_size and grid_step_m do not match extent_m.');
    }
  }
  return metadata;
}

function finiteFloatArray(bytes, label) {
  if (!(bytes instanceof ArrayBuffer) || bytes.byteLength % Float32Array.BYTES_PER_ELEMENT !== 0) {
    throw new Error(`${label} byte length must contain complete Float32 values.`);
  }
  const values = new Float32Array(bytes);
  for (let index = 0; index < values.length; index++) {
    if (!Number.isFinite(values[index])) {
      throw new Error(`${label} contains a non-finite value at index ${index}.`);
    }
  }
  return values;
}

export function validateMesh(bytes, metadata = {}, layerId) {
  const mesh = finiteFloatArray(bytes, 'Mesh');
  if (!mesh.length || mesh.length % FLOATS_PER_VERTEX !== 0) {
    throw new Error(`Mesh must contain ${FLOATS_PER_VERTEX} Float32 values per vertex.`);
  }
  const vertexCount = mesh.length / FLOATS_PER_VERTEX;
  if (vertexCount % 3 !== 0) {
    throw new Error('Mesh must contain three vertices per triangle.');
  }
  if (metadata.vertex_count !== undefined && metadata.vertex_count !== vertexCount) {
    throw new Error(`Mesh vertex count ${vertexCount} does not match metadata ${metadata.vertex_count}.`);
  }
  if (metadata.surface_vertex_count !== undefined && metadata.surface_vertex_count > vertexCount) {
    throw new Error('Mesh surface_vertex_count exceeds the available triangle vertices.');
  }
  if (layerId === 'city' && metadata.surface_vertex_count !== undefined) {
    for (let offset = 0; offset < mesh.length; offset += FLOATS_PER_VERTEX * 3) {
      const contour = offset / FLOATS_PER_VERTEX >= metadata.surface_vertex_count;
      const ids = [mesh[offset + 9], mesh[offset + 19], mesh[offset + 29]];
      if (ids.some(id => (id === -3) !== contour)) {
        throw new Error('City mesh surface_vertex_count must precede complete contour triangles.');
      }
    }
  }
  if (layerId === 'buildings') {
    const ids = new Set(metadata.buildings.map(building => building.id));
    for (let index = FLOATS_PER_VERTEX - 1; index < mesh.length; index += FLOATS_PER_VERTEX) {
      const id = mesh[index];
      if (!validBuildingId(id)) {
        throw new Error(`Building mesh ID at vertex ${(index + 1) / FLOATS_PER_VERTEX - 1} must be an integer from 1 through 1023.`);
      }
      if (!ids.has(id)) {
        throw new Error(`Building mesh ID ${id} is missing from metadata.`);
      }
    }
    for (let offset = 0; offset < mesh.length; offset += FLOATS_PER_VERTEX * 3) {
      if (mesh[offset + 9] !== mesh[offset + 19] || mesh[offset + 9] !== mesh[offset + 29]) {
        throw new Error(`Building triangle ${offset / (FLOATS_PER_VERTEX * 3)} contains mixed feature IDs.`);
      }
    }
  }
  return mesh;
}

export function validateGrid(bytes, metadata) {
  const grid = finiteFloatArray(bytes, 'Terrain grid');
  const expectedSize = metadata.grid_size * metadata.grid_size;
  if (grid.length !== expectedSize) {
    throw new Error(`Terrain grid contains ${grid.length} values; expected ${expectedSize}.`);
  }
  return grid;
}

async function readResponse(url, fetcher, format) {
  let response;
  try {
    response = await fetcher(url);
  } catch (error) {
    throw new Error(`Unable to download ${url}: ${error.message}`, {cause: error});
  }
  if (!response.ok) {
    throw new Error(`Unable to download ${url}: HTTP ${response.status}.`);
  }
  try {
    return await response[format]();
  } catch (error) {
    throw new Error(`Unable to read ${url}: ${error.message}`, {cause: error});
  }
}

// All data is validated before the caller uploads any part of this layer to the GPU.
export async function readLayerData(definition, fetcher = fetch) {
  const [metadata, bytes] = await Promise.all([
    readResponse(definition.metadataUrl, fetcher, 'json'),
    readResponse(definition.meshUrl, fetcher, 'arrayBuffer')
  ]);
  validateMetadata(metadata, definition.id);
  const mesh = validateMesh(bytes, metadata, definition.id);
  let grid = null;
  if (GRID_LAYERS.has(definition.id)) {
    const gridBytes = await readResponse(`./data/${definition.id}-grid.bin`, fetcher, 'arrayBuffer');
    grid = validateGrid(gridBytes, metadata);
  }
  return {metadata, mesh, grid};
}

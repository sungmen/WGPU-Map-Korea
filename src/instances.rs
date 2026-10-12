//! City overview boxes: immutable, compact CPU ownership and cached tile masks.
use crate::{render_plan::Bounds, vertex::GpuVertex};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

pub const TILE_CAPACITY: usize = 1024;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub const CUBE_VERTEX_COUNT: u32 = 36;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuInstance {
    pub bounds: [f32; 4],  // west, north, east, south in local X/Z meters
    pub ground: [f32; 4],  // NW, SW, NE, SE
    pub heights: [f32; 2], // relative floor and roof, meters
    pub color: [u8; 4],
    pub source_tile: u32,
}
pub const STRIDE: usize = std::mem::size_of::<GpuInstance>();
const _: () = assert!(STRIDE == 48);

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct CpuInstances {
    instances: Vec<GpuInstance>,
    tile_counts: Vec<u32>,
    bounds: Bounds,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl CpuInstances {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(
        bytes: Vec<u8>,
        expected_bytes: usize,
        expected_count: usize,
        max_bytes: usize,
    ) -> Result<Self, String> {
        if bytes.is_empty()
            || bytes.len() != expected_bytes
            || bytes.len() > max_bytes.min(MAX_BYTES)
            || expected_count.checked_mul(STRIDE) != Some(bytes.len())
        {
            return Err("Invalid overview instance length or memory limit".into());
        }
        let mut instances = Vec::with_capacity(expected_count);
        let mut tile_counts = vec![0; TILE_CAPACITY];
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        for raw in bytes.chunks_exact(STRIDE) {
            let float = |i: usize| f32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
            let bounds = std::array::from_fn(float);
            let ground = std::array::from_fn(|i| float(i + 4));
            let heights = [float(8), float(9)];
            let source_tile = u32::from_le_bytes(raw[44..48].try_into().unwrap());
            if bounds
                .into_iter()
                .chain(ground)
                .chain(heights)
                .any(|v| !v.is_finite())
                || bounds[0] >= bounds[2]
                || bounds[1] >= bounds[3]
                || heights[0] < 0.
                || heights[0] >= heights[1]
                || source_tile == 0
                || source_tile as usize >= TILE_CAPACITY
            {
                return Err("Invalid overview bounds, elevation, height or source tile".into());
            }
            let low = ground.into_iter().fold(f32::INFINITY, f32::min) + heights[0];
            let high = ground.into_iter().fold(f32::NEG_INFINITY, f32::max) + heights[1];
            if !low.is_finite() || !high.is_finite() {
                return Err("Overview absolute elevation exceeds Float32 range".into());
            }
            let low_corner = [bounds[0], low, bounds[1]];
            let high_corner = [bounds[2], high, bounds[3]];
            for i in 0..3 {
                minimum[i] = minimum[i].min(low_corner[i]);
                maximum[i] = maximum[i].max(high_corner[i]);
            }
            tile_counts[source_tile as usize] += 1;
            instances.push(GpuInstance {
                bounds,
                ground,
                heights,
                color: raw[40..44].try_into().unwrap(),
                source_tile,
            });
        }
        Ok(Self {
            instances,
            tile_counts,
            bounds: Bounds::from_extents(minimum, maximum),
        })
    }
    pub fn count(&self) -> usize {
        self.instances.len()
    }
    pub fn byte_length(&self) -> usize {
        self.instances.len() * STRIDE
    }
    pub fn cpu_bytes(&self) -> usize {
        self.instances.capacity() * STRIDE
            + self.tile_counts.capacity() * 4
            + std::mem::size_of::<Self>()
    }
}

/// V2 bounds and both corner surfaces are already in tile-relative Mercator.
/// The legacy 48-byte meter-space representation remains unchanged above.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuInstanceV2 {
    pub bounds: [f32; 4],
    pub floor: [f32; 4], // NW, SW, NE, SE
    pub roof: [f32; 4],
    pub color: [u8; 4],
    pub source_slot: u32,
}
pub const V2_STRIDE: usize = std::mem::size_of::<GpuInstanceV2>();
const _: () = assert!(V2_STRIDE == 56);

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct CpuInstancesV2 {
    instances: Vec<GpuInstanceV2>,
    bounds: Bounds,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl CpuInstancesV2 {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(
        bytes: Vec<u8>,
        expected_bytes: usize,
        expected_count: usize,
        max_bytes: usize,
    ) -> Result<Self, String> {
        if bytes.is_empty()
            || bytes.len() != expected_bytes
            || expected_count.checked_mul(V2_STRIDE) != Some(bytes.len())
            || bytes.len() > max_bytes.min(4 * 1024 * 1024)
        {
            return Err("Invalid V2 instance length or chunk memory limit".into());
        }
        let mut instances = Vec::with_capacity(expected_count);
        for raw in bytes.chunks_exact(V2_STRIDE) {
            let value = |i: usize| f32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
            let bounds = std::array::from_fn(value);
            let floor = std::array::from_fn(|i| value(i + 4));
            let roof = std::array::from_fn(|i| value(i + 8));
            let source_slot = u32::from_le_bytes(raw[52..56].try_into().unwrap());
            if bounds
                .iter()
                .chain(&floor)
                .chain(&roof)
                .any(|v| !v.is_finite())
                || bounds[0] >= bounds[2]
                || bounds[1] >= bounds[3]
                || (0..4).any(|i| floor[i] >= roof[i])
                || source_slot == 0
                || source_slot as usize >= TILE_CAPACITY
            {
                return Err("Invalid V2 instance bounds, corner surfaces or source slot".into());
            }
            instances.push(GpuInstanceV2 {
                bounds,
                floor,
                roof,
                color: raw[48..52].try_into().unwrap(),
                source_slot,
            });
        }
        Ok(Self::from_instances(instances))
    }
    /// Compaction occurs before upload, so excluded boxes submit no vertices.
    /// An empty admitted set is valid and removes its GPU layer.
    pub fn select_indices(&self, indices: Vec<u32>) -> Result<Self, String> {
        let mut seen = vec![false; self.instances.len()];
        let mut selected = Vec::with_capacity(indices.len());
        for index in indices {
            let i = index as usize;
            if i >= self.instances.len() || seen[i] {
                return Err("Invalid or duplicate admitted instance index".into());
            }
            seen[i] = true;
            selected.push(self.instances[i]);
        }
        Ok(Self::from_instances(selected))
    }
    pub fn count(&self) -> usize {
        self.instances.len()
    }
    pub fn byte_length(&self) -> usize {
        self.count() * V2_STRIDE
    }
    pub fn cpu_bytes(&self) -> usize {
        self.instances.capacity() * V2_STRIDE + std::mem::size_of::<Self>()
    }
}
impl CpuInstancesV2 {
    pub(crate) fn from_instances(instances: Vec<GpuInstanceV2>) -> Self {
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        for instance in &instances {
            minimum[0] = minimum[0].min(instance.bounds[0]);
            maximum[0] = maximum[0].max(instance.bounds[2]);
            minimum[2] = minimum[2].min(instance.bounds[1]);
            maximum[2] = maximum[2].max(instance.bounds[3]);
            for floor in instance.floor {
                minimum[1] = minimum[1].min(floor);
            }
            for roof in instance.roof {
                maximum[1] = maximum[1].max(roof);
            }
        }
        if instances.is_empty() {
            minimum = [0.; 3];
            maximum = [0.; 3];
        }
        Self {
            instances,
            bounds: Bounds::from_extents(minimum, maximum),
        }
    }
    pub fn instances(&self) -> &[GpuInstanceV2] {
        &self.instances
    }
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }
}
impl CpuInstances {
    pub fn instances(&self) -> &[GpuInstance] {
        &self.instances
    }
    pub fn tile_counts(&self) -> &[u32] {
        &self.tile_counts
    }
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }
}

/// Tile enablement is separate from the detailed building selection flags.
/// Duplicate IDs are harmless; unchanged masks do not schedule a GPU write.
pub struct InstanceVisibility {
    counts: Vec<u32>,
    flags: Vec<u32>,
    total: u32,
    visible: u32,
}
impl InstanceVisibility {
    pub fn new(counts: &[u32]) -> Self {
        Self {
            counts: counts.to_vec(),
            flags: vec![0; TILE_CAPACITY],
            total: counts.iter().sum(),
            visible: 0,
        }
    }
    pub fn update(&mut self, ids: &[u32]) -> Result<bool, String> {
        let mut flags = [0; TILE_CAPACITY];
        for &id in ids {
            if id == 0 || id as usize >= TILE_CAPACITY {
                return Err("Invalid overview source tile ID".into());
            }
            flags[id as usize] = 1;
        }
        if flags == self.flags.as_slice() {
            return Ok(false);
        }
        self.visible = self
            .counts
            .iter()
            .zip(flags)
            .filter(|(_, flag)| *flag != 0)
            .map(|(count, _)| *count)
            .sum();
        self.flags.copy_from_slice(&flags);
        Ok(true)
    }
    pub fn flags(&self) -> &[u32] {
        &self.flags
    }
    pub fn visible(&self) -> u32 {
        self.visible
    }
    pub fn total(&self) -> u32 {
        self.total
    }
}

/// All instances share one unit cube; normals remain constant per face.
pub fn cube_vertices() -> [GpuVertex; CUBE_VERTEX_COUNT as usize] {
    let faces = [
        ([0, 4, 6, 2], [-32767, 0, 0, 0]),
        ([1, 3, 7, 5], [32767, 0, 0, 0]),
        ([0, 1, 5, 4], [0, -32767, 0, 0]),
        ([2, 6, 7, 3], [0, 32767, 0, 0]),
        ([0, 2, 3, 1], [0, 0, -32767, 0]),
        ([4, 5, 7, 6], [0, 0, 32767, 0]),
    ];
    let mut vertices = [GpuVertex {
        position: [0.; 3],
        normal: [0; 4],
        color: [255; 4],
        feature_id: -1.,
    }; CUBE_VERTEX_COUNT as usize];
    for (face, (corners, normal)) in faces.into_iter().enumerate() {
        for (i, corner) in [
            corners[0], corners[1], corners[2], corners[0], corners[2], corners[3],
        ]
        .into_iter()
        .enumerate()
        {
            vertices[face * 6 + i] = GpuVertex {
                position: [
                    f32::from(corner & 1 != 0),
                    f32::from(corner & 2 != 0),
                    f32::from(corner & 4 != 0),
                ],
                normal,
                color: [255; 4],
                feature_id: -1.,
            };
        }
    }
    vertices
}

#[cfg(test)]
mod tests {
    use super::*;
    fn instance(tile: u32) -> GpuInstance {
        GpuInstance {
            bounds: [-1., -2., 3., 4.],
            ground: [10., 20., 30., 40.],
            heights: [2., 12.],
            color: [224, 229, 232, 255],
            source_tile: tile,
        }
    }
    fn load(values: &[GpuInstance]) -> Result<CpuInstances, String> {
        let bytes: Vec<u8> = bytemuck::cast_slice(values).to_vec();
        CpuInstances::new(bytes.clone(), bytes.len(), values.len(), MAX_BYTES)
    }
    #[test]
    fn binary_layout_counts_and_elevation_bounds_are_preserved() {
        assert_eq!(STRIDE, 48);
        assert_eq!(std::mem::offset_of!(GpuInstance, ground), 16);
        assert_eq!(std::mem::offset_of!(GpuInstance, heights), 32);
        assert_eq!(std::mem::offset_of!(GpuInstance, color), 40);
        assert_eq!(std::mem::offset_of!(GpuInstance, source_tile), 44);
        let owner = load(&[instance(1), instance(7), instance(1)]).unwrap();
        assert_eq!((owner.count(), owner.byte_length()), (3, 144));
        assert_eq!(owner.instances()[0].ground, [10., 20., 30., 40.]);
        assert_eq!(owner.tile_counts()[1], 2);
        assert!(owner.cpu_bytes() >= 144 + 4096);
        let mut matrix = [0.; 16];
        matrix[0] = 0.1;
        matrix[5] = 0.01;
        matrix[10] = 0.1;
        matrix[15] = 1.;
        assert!(owner.bounds().in_frustum(&matrix));
        matrix[13] = 5.;
        assert!(!owner.bounds().in_frustum(&matrix));
    }
    #[test]
    fn malformed_inputs_are_rejected_before_admission() {
        let bytes: Vec<u8> = bytemuck::bytes_of(&instance(1)).to_vec();
        for (expected_bytes, count, max) in [(47, 1, 48), (48, 2, 48), (48, 1, 47)] {
            assert!(CpuInstances::new(bytes.clone(), expected_bytes, count, max).is_err());
        }
        assert!(CpuInstances::new(vec![], 0, 0, MAX_BYTES).is_err());
        for offset in 0..10 {
            let mut bytes = bytes.clone();
            bytes[offset * 4..offset * 4 + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(CpuInstances::new(bytes, 48, 1, 48).is_err());
        }
        for tile in [0, 1024, u32::MAX] {
            assert!(load(&[instance(tile)]).is_err());
        }
        let mut bad = instance(1);
        bad.bounds[2] = bad.bounds[0];
        assert!(load(&[bad]).is_err());
        bad = instance(1);
        bad.heights = [12., 12.];
        assert!(load(&[bad]).is_err());
        bad = instance(1);
        bad.heights[0] = -1.;
        assert!(load(&[bad]).is_err());
        bad = instance(1);
        bad.ground = [f32::MAX; 4];
        bad.heights = [0., f32::MAX];
        assert!(load(&[bad]).is_err());
    }
    #[test]
    fn tile_masks_deduplicate_ids_skip_redundant_writes_and_preserve_on_error() {
        let owner = load(&[instance(1), instance(7), instance(1)]).unwrap();
        let mut mask = InstanceVisibility::new(owner.tile_counts());
        assert_eq!((mask.total(), mask.visible()), (3, 0));
        assert!(!mask.update(&[]).unwrap());
        assert!(mask.update(&[1, 1]).unwrap());
        assert_eq!(mask.visible(), 2);
        assert!(!mask.update(&[1]).unwrap());
        assert!(mask.update(&[1, 7]).unwrap());
        assert_eq!(mask.visible(), 3);
        assert!(mask.update(&[0]).is_err());
        assert_eq!(mask.visible(), 3);
        assert!(mask.update(&[]).unwrap());
        assert_eq!(mask.visible(), 0);
    }
    #[test]
    fn shared_cube_has_twelve_complete_triangles_and_six_normals() {
        let vertices = cube_vertices();
        assert_eq!(bytemuck::cast_slice::<_, u8>(&vertices).len(), 1008);
        for vertex in vertices {
            assert!(vertex.position.iter().all(|v| *v == 0. || *v == 1.));
        }
        for triangle in vertices.chunks_exact(3) {
            assert_eq!(triangle[0].normal, triangle[1].normal);
            assert_eq!(triangle[0].normal, triangle[2].normal);
            let a = std::array::from_fn::<_, 3, _>(|i| {
                triangle[1].position[i] - triangle[0].position[i]
            });
            let b = std::array::from_fn::<_, 3, _>(|i| {
                triangle[2].position[i] - triangle[0].position[i]
            });
            let cross = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            assert_eq!(cross.iter().map(|v| v.abs()).sum::<f32>(), 1.);
        }
    }
    #[test]
    fn v2_corner_surfaces_preserve_latitude_scaling_and_compact_before_submission() {
        let instance = GpuInstanceV2 {
            bounds: [0., 0., 1., 1.],
            floor: [0., 0.2, 0.4, 0.6],
            roof: [1., 1.3, 1.6, 1.9],
            color: [255, 0, 0, 255],
            source_slot: 1,
        };
        assert_eq!(V2_STRIDE, 56);
        assert_eq!(std::mem::offset_of!(GpuInstanceV2, roof), 32);
        assert_eq!(std::mem::offset_of!(GpuInstanceV2, source_slot), 52);
        let bytes = bytemuck::cast_slice(&[instance, instance, instance]).to_vec();
        let owner = CpuInstancesV2::new(bytes.clone(), 168, 3, 168).unwrap();
        let compacted = owner.select_indices(vec![2, 0]).unwrap();
        assert_eq!((compacted.count(), compacted.byte_length()), (2, 112));
        assert_eq!(compacted.instances()[0].roof, instance.roof);
        assert_eq!(owner.select_indices(vec![]).unwrap().count(), 0);
        assert!(owner.select_indices(vec![0, 0]).is_err());
        assert!(owner.select_indices(vec![3]).is_err());
        assert!(CpuInstancesV2::new(bytes.clone(), 168, 3, 167).is_err());
        for offset in 0..12 {
            let mut corrupt = bytes.clone();
            corrupt[offset * 4..offset * 4 + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(CpuInstancesV2::new(corrupt, 168, 3, 168).is_err());
        }
        for corner in 0..4 {
            let mut corrupt = bytes.clone();
            corrupt[(8 + corner) * 4..(9 + corner) * 4]
                .copy_from_slice(&instance.floor[corner].to_le_bytes());
            assert!(CpuInstancesV2::new(corrupt, 168, 3, 168).is_err());
        }
        for source in [0u32, 1024, u32::MAX] {
            let mut corrupt = bytes.clone();
            corrupt[52..56].copy_from_slice(&source.to_le_bytes());
            assert!(CpuInstancesV2::new(corrupt, 168, 3, 168).is_err());
        }
    }
}

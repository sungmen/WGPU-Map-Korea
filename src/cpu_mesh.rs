//! Immutable CPU mesh ownership and indexed picking, shared by native/WASM tests.
use crate::render_plan::Bounds;
use crate::vertex::{GpuVertex, STRIDE, pack};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
const MIN_W: f64 = 1e-8;
const EDGE_EPSILON: f64 = 1e-7;
type Clip = [f64; 4];
static NEXT_RESOURCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn resource_id() -> u64 {
    NEXT_RESOURCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct CpuMesh {
    vertices: Vec<GpuVertex>,
    indices: Vec<u32>,
    bounds: Bounds,
    picker: Option<Picker>,
    resource: u64,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl CpuMesh {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(
        values: Vec<f32>,
        expected_bytes: usize,
        expected_vertices: usize,
        max_bytes: usize,
        ids: Vec<u32>,
    ) -> Result<CpuMesh, String> {
        let bytes = values.len().checked_mul(4).ok_or("Mesh byte overflow")?;
        if values.is_empty()
            || !values.len().is_multiple_of(30)
            || bytes != expected_bytes
            || values.len() / 10 != expected_vertices
            || bytes > max_bytes
        {
            return Err("Invalid mesh length, triangle count or memory limit".into());
        }
        let vertices = pack(&values)?;
        let picker = if ids.is_empty() {
            None
        } else {
            Some(Picker::new(&vertices, &[], &ids)?)
        };
        let bounds = Bounds::from_mesh(&values);
        Ok(Self {
            vertices,
            indices: Vec::new(),
            bounds,
            picker,
            resource: resource_id(),
        })
    }
    /// V2 download layout: position xyz, color rgb (six Float32), feature Uint32.
    /// Normals are derived in Rust, keeping browser adapters out of geometry work.
    pub fn from_packed(
        bytes: Vec<u8>,
        expected_bytes: usize,
        expected_vertices: usize,
        max_bytes: usize,
        ids: Vec<u32>,
    ) -> Result<CpuMesh, String> {
        Self::decode_packed(
            bytes,
            expected_bytes,
            expected_vertices,
            max_bytes,
            ids,
            Vec::new(),
            None,
        )
    }
    pub fn from_indexed_packed(
        bytes: Vec<u8>,
        expected_bytes: usize,
        expected_vertices: usize,
        max_bytes: usize,
        ids: Vec<u32>,
        indices: Vec<u32>,
    ) -> Result<CpuMesh, String> {
        if indices.is_empty() {
            return Err("Indexed terrain requires at least one complete rendered triangle".into());
        }
        Self::decode_packed(
            bytes,
            expected_bytes,
            expected_vertices,
            max_bytes,
            ids,
            indices,
            None,
        )
    }
    /// Indexed terrain keeps its first grid vertices visible and its appended
    /// edge skirts depth-only. This uses the spare packed normal component,
    /// preserving the 28-byte GPU and downloaded vertex contracts. The tile
    /// origin converts Mercator height to physical metres for the surface tint.
    #[allow(clippy::too_many_arguments)]
    pub fn from_indexed_surface(
        bytes: Vec<u8>,
        expected_bytes: usize,
        expected_vertices: usize,
        max_bytes: usize,
        ids: Vec<u32>,
        indices: Vec<u32>,
        surface_vertex_count: usize,
        origin_z: f64,
    ) -> Result<CpuMesh, String> {
        if indices.is_empty()
            || surface_vertex_count < 3
            || surface_vertex_count > expected_vertices
        {
            return Err("Invalid indexed terrain surface/skirt partition".into());
        }
        if !(0. ..=1.).contains(&origin_z) {
            return Err("Invalid normalized Mercator terrain origin".into());
        }
        let mut mesh = Self::decode_packed(
            bytes,
            expected_bytes,
            expected_vertices,
            max_bytes,
            ids,
            indices,
            Some(surface_vertex_count),
        )?;
        // Rows in the surface grid share a latitude. Adjacent tile edges use
        // the same physical colour scale, independently of the tile's LOD.
        let mut last_row = f32::NAN;
        let mut scale = 1.;
        for vertex in &mut mesh.vertices[..surface_vertex_count] {
            let [_, y, z] = vertex.position;
            if z != last_row {
                scale = crate::korea_ground::meter_scale(origin_z + f64::from(z));
                last_row = z;
            }
            vertex.color[..3].copy_from_slice(&elevation_color(f64::from(y) / scale));
        }
        Ok(mesh)
    }
    /// Build the same indexed surface and skirts as the terrain packager.
    pub fn from_terrain_grid(
        heights: Vec<f32>,
        validity: Vec<u8>,
        origin_z: f64,
        side: f64,
        expected_indices: usize,
        expected_bytes: usize,
    ) -> Result<CpuMesh, String> {
        use crate::terrain_geometry::{GRID, terrain_mesh};
        if heights.len() != GRID * GRID
            || validity.len() != heights.len()
            || heights.iter().any(|height| !height.is_finite())
            || validity.iter().any(|valid| *valid > 1)
            || !side.is_finite()
            || side <= 0.
            || !(0. ..=1.).contains(&origin_z)
            || origin_z + side > 1.
        {
            return Err("Invalid terrain grid".into());
        }
        let (vertices, mut indices) = terrain_mesh(&heights, &validity, origin_z, side);
        if indices.len() != expected_indices || vertices.len() + indices.len() * 4 != expected_bytes
        {
            return Err("Generated terrain does not match the reserved mesh".into());
        }
        // The generator reserves for a complete tile. Invalid cells can leave
        // most of that capacity unused, so keep only the generated indices.
        indices.shrink_to_fit();
        let length = vertices.len();
        Self::from_indexed_surface(
            vertices,
            length,
            length / 28,
            expected_bytes,
            Vec::new(),
            indices,
            GRID * GRID,
            origin_z,
        )
    }

    fn decode_packed(
        bytes: Vec<u8>,
        expected_bytes: usize,
        expected_vertices: usize,
        max_bytes: usize,
        ids: Vec<u32>,
        indices: Vec<u32>,
        surface_vertex_count: Option<usize>,
    ) -> Result<CpuMesh, String> {
        let index_bytes = indices
            .len()
            .checked_mul(4)
            .ok_or("Mesh index byte overflow")?;
        if bytes.is_empty()
            || bytes.len() != expected_bytes
            || expected_vertices.checked_mul(28) != Some(bytes.len())
            || bytes
                .len()
                .checked_add(index_bytes)
                .is_none_or(|size| size > max_bytes)
            || (indices.is_empty() && !expected_vertices.is_multiple_of(3))
            || (!indices.is_empty()
                && (!indices.len().is_multiple_of(3)
                    || indices.iter().any(|i| *i as usize >= expected_vertices)))
        {
            return Err("Invalid packed mesh, triangle indices or memory limit".into());
        }
        let mut vertices = Vec::with_capacity(expected_vertices);
        for raw in bytes.chunks_exact(28) {
            let value = |i: usize| f32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
            let position = std::array::from_fn(value);
            let color: [f32; 3] = std::array::from_fn(|i| value(i + 3));
            let feature = u32::from_le_bytes(raw[24..28].try_into().unwrap());
            if position.iter().any(|v| !v.is_finite())
                || color
                    .iter()
                    .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
                || feature >= 1024
            {
                return Err("Invalid packed mesh position, color or feature ID".into());
            }
            vertices.push(GpuVertex {
                position,
                normal: [0; 4],
                color: [
                    (color[0] * 255.).round() as u8,
                    (color[1] * 255.).round() as u8,
                    (color[2] * 255.).round() as u8,
                    255,
                ],
                feature_id: if feature == 0 { -1. } else { feature as f32 },
            });
        }
        if surface_vertex_count.is_some() && !ids.is_empty() {
            return Err(
                "Indexed terrain surface cannot contain selectable feature metadata".into(),
            );
        }
        if ids.is_empty() && !indices.is_empty() && vertices.iter().any(|v| v.feature_id != -1.) {
            return Err("Indexed terrain must use feature ID zero".into());
        }
        Self::from_vertices(vertices, indices, &ids, surface_vertex_count)
    }
}

fn elevation_color(metres: f64) -> [u8; 3] {
    // Keep the displayed terrain legend in beta_3/style.css in sync.
    const STOPS: [(f64, [u8; 3]); 6] = [
        (0., [178, 191, 138]),
        (300., [118, 145, 100]),
        (700., [146, 151, 99]),
        (1100., [179, 153, 109]),
        (1500., [169, 158, 141]),
        (1950., [234, 226, 210]),
    ];
    for band in STOPS.windows(2) {
        let (low, a) = band[0];
        let (high, b) = band[1];
        if metres <= high {
            let t = ((metres - low) / (high - low)).max(0.);
            return std::array::from_fn(|i| {
                (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t).round() as u8
            });
        }
    }
    STOPS[STOPS.len() - 1].1
}

impl CpuMesh {
    pub(crate) fn from_vertices(
        mut vertices: Vec<GpuVertex>,
        indices: Vec<u32>,
        ids: &[u32],
        surface_vertex_count: Option<usize>,
    ) -> Result<Self, String> {
        if indices.is_empty()
            && vertices.chunks_exact(3).any(|face| {
                face[0].feature_id != face[1].feature_id || face[0].feature_id != face[2].feature_id
            })
        {
            return Err("Packed triangle feature IDs differ".into());
        }
        if indices.chunks_exact(3).any(|face| {
            let a = vertices[face[0] as usize].feature_id;
            a != vertices[face[1] as usize].feature_id || a != vertices[face[2] as usize].feature_id
        }) {
            return Err("Indexed triangle feature IDs differ".into());
        }
        let mut normals = vec![[0f64; 3]; vertices.len()];
        let mut triangle = |triangle: [usize; 3]| {
            let [a, b, c] = triangle.map(|i| vertices[i].position.map(f64::from));
            let ab = std::array::from_fn::<_, 3, _>(|i| b[i] - a[i]);
            let ac = std::array::from_fn::<_, 3, _>(|i| c[i] - a[i]);
            let cross = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            let skirt =
                surface_vertex_count.is_some_and(|count| triangle.iter().any(|i| *i >= count));
            for index in triangle {
                // Shared grid edge vertices derive their visible normal only
                // from the ground surface, never from a vertical skirt face.
                if skirt && surface_vertex_count.is_some_and(|count| index < count) {
                    continue;
                }
                for (axis, value) in cross.iter().enumerate() {
                    normals[index][axis] += value;
                }
            }
        };
        if indices.is_empty() {
            for first in (0..vertices.len()).step_by(3) {
                triangle([first, first + 1, first + 2]);
            }
        } else {
            for face in indices.chunks_exact(3) {
                triangle([face[0] as usize, face[1] as usize, face[2] as usize]);
            }
        }
        for (index, (vertex, normal)) in vertices.iter_mut().zip(normals).enumerate() {
            let length = normal.iter().map(|v| v * v).sum::<f64>().sqrt();
            vertex.normal = if length > 0. && length.is_finite() {
                [
                    (normal[0] / length * 32767.).round() as i16,
                    (normal[1] / length * 32767.).round() as i16,
                    (normal[2] / length * 32767.).round() as i16,
                    0,
                ]
            } else {
                [0, 32767, 0, 0]
            };
            if surface_vertex_count.is_some_and(|count| index >= count) {
                vertex.normal[3] = 32767;
            } else if surface_vertex_count.is_some() && vertex.position[1] == 0. {
                // Valid zero-metre terrain remains in the shared depth buffer
                // and the foundation sampler. Its paint is transparent so sea
                // level planes cannot tint entire coastal tiles as rectangles.
                vertex.color[3] = 0;
            }
        }
        let picker = if ids.is_empty() {
            None
        } else {
            Some(Picker::new(&vertices, &indices, ids)?)
        };
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        for vertex in &vertices {
            for axis in 0..3 {
                minimum[axis] = minimum[axis].min(vertex.position[axis]);
                maximum[axis] = maximum[axis].max(vertex.position[axis]);
            }
        }
        Ok(Self {
            vertices,
            indices,
            bounds: Bounds::from_extents(minimum, maximum),
            picker,
            resource: resource_id(),
        })
    }
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl CpuMesh {
    /// The identity a renderer layer records on upload. Picking answers only
    /// for the mesh with this identity.
    pub fn layer_resource(&self) -> f64 {
        self.resource as f64
    }
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }
    pub fn index_count(&self) -> usize {
        self.indices.len()
    }
    pub fn feature_ids(&self) -> Vec<u32> {
        self.picker
            .as_ref()
            .map_or_else(Vec::new, |p| p.features.iter().map(|f| f.id).collect())
    }
    /// Uniform unit conversion for legacy Seoul geometry such as subway tubes.
    /// Native Rust owns the coordinate update and all picking-bound invalidation.
    pub fn scale_mercator(&mut self, scale: f64) -> Result<(), String> {
        if !scale.is_finite()
            || scale <= 0.
            || self.vertices.iter().any(|v| {
                v.position
                    .iter()
                    .any(|p| !((*p as f64 * scale) as f32).is_finite())
            })
        {
            return Err("Invalid mesh coordinate scale".into());
        }
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        for vertex in &mut self.vertices {
            for axis in 0..3 {
                vertex.position[axis] = (vertex.position[axis] as f64 * scale) as f32;
                minimum[axis] = minimum[axis].min(vertex.position[axis]);
                maximum[axis] = maximum[axis].max(vertex.position[axis]);
            }
        }
        self.bounds = Bounds::from_extents(minimum, maximum);
        self.resource = resource_id();
        if let Some(picker) = &mut self.picker {
            for feature in &mut picker.features {
                for bound in &mut feature.bounds {
                    *bound = (*bound as f64 * scale) as f32;
                }
            }
            picker.camera = None;
        }
        Ok(())
    }
    pub fn length(&self) -> usize {
        self.vertices.len() * 10
    }
    pub fn byte_length(&self) -> usize {
        self.vertices.len() * STRIDE + self.indices.len() * 4
    }
    pub fn cpu_bytes(&self) -> usize {
        self.vertices.capacity() * STRIDE
            + self.indices.capacity() * 4
            + self.picker.as_ref().map_or(0, Picker::heap_bytes)
            + std::mem::size_of::<Self>()
    }
    pub(crate) fn contiguous_footprint_bytes(
        vertices: usize,
        indices: usize,
        features: usize,
    ) -> usize {
        // Footprint triangles are emitted feature by feature. The picker never
        // allocates its scattered-triangle arrays for these meshes.
        vertices * STRIDE
            + indices * 4
            + features * std::mem::size_of::<Feature>()
            + std::mem::size_of::<Self>()
    }
    /// Result pairs are [ID, nearest WebGPU depth]. All overlapping IDs remain.
    pub fn pick(&mut self, matrix: &[f32], x: f64, y: f64, width: f64, height: f64) -> Vec<f64> {
        self.picker.as_mut().map_or_else(Vec::new, |p| {
            p.pick(
                &self.vertices,
                &self.indices,
                matrix,
                [x, y],
                [width, height],
            )
        })
    }
    pub fn pick_stats(&self) -> Vec<u32> {
        self.picker.as_ref().map_or_else(
            || vec![0; 6],
            |p| {
                vec![
                    p.features.len() as u32,
                    (if self.indices.is_empty() {
                        self.vertices.len()
                    } else {
                        self.indices.len()
                    } / 3) as u32,
                    p.heap_bytes() as u32,
                    p.projection_builds,
                    p.candidates,
                    p.tested,
                ]
            },
        )
    }
}
impl CpuMesh {
    pub fn vertices(&self) -> &[GpuVertex] {
        &self.vertices
    }
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }
    pub fn resource_id(&self) -> u64 {
        self.resource
    }
    /// Take the identity of an earlier mesh that had the same contents.
    pub(crate) fn adopt_resource(&mut self, resource: f64) -> Result<(), String> {
        let issued = NEXT_RESOURCE.load(std::sync::atomic::Ordering::Relaxed);
        if !(resource >= 1. && resource < issued as f64 && resource.fract() == 0.) {
            return Err("Unknown mesh identity".into());
        }
        self.resource = resource as u64;
        Ok(())
    }

    /// Nearest depth written by a mesh at a screen point, including
    /// transparent terrain skirts. Match the submitted vertex/index limit.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn nearest_depth(
        &self,
        matrix: &[f32],
        point: [f64; 2],
        viewport: [f64; 2],
        draw_count: usize,
    ) -> Option<f64> {
        if !valid_pick_query(matrix, point, viewport) {
            return None;
        }
        let ndc = [
            2. * point[0] / viewport[0] - 1.,
            1. - 2. * point[1] / viewport[1],
        ];
        // screen_depth allows slight extrapolation at shared edges. Account
        // for its barycentric tolerance within the clipped [-1, 1] range.
        let margin = 4. * EDGE_EPSILON;
        let planes = [(0, 1.), (0, -1.), (1, 1.), (1, -1.)].map(|(axis, sign)| {
            std::array::from_fn(|column| {
                sign * f64::from(matrix[column * 4 + axis])
                    + (margin - sign * ndc[axis]) * f64::from(matrix[column * 4 + 3])
            })
        });
        if !self.bounds.overlaps_planes(&planes) {
            return None;
        }
        let count = if self.indices.is_empty() {
            self.vertices.len()
        } else {
            self.indices.len()
        };
        let mut nearest = f64::INFINITY;
        for offset in (0..draw_count.min(count) / 3 * 3).step_by(3) {
            let clip = triangle_at(&self.vertices, &self.indices, offset)
                .map(|vertex| transform(vertex.position.map(f64::from), matrix));
            // The signed homogeneous terms remain linear across clipped
            // triangles. Avoid the full clipper for faces away from the point.
            let outside = ndc.iter().enumerate().any(|(axis, coordinate)| {
                let gaps = clip.map(|p| p[axis] - coordinate * p[3]);
                let padding = clip.map(|p| margin * p[3].abs());
                (0..3).all(|i| gaps[i] > padding[i]) || (0..3).all(|i| gaps[i] < -padding[i])
            });
            if !outside && let Some(depth) = clipped_depth(clip, point, viewport) {
                nearest = nearest.min(depth);
            }
        }
        nearest.is_finite().then_some(nearest)
    }
}

fn valid_pick_query(matrix: &[f32], point: [f64; 2], viewport: [f64; 2]) -> bool {
    matrix.len() == 16
        && matrix.iter().all(|v| v.is_finite())
        && viewport.iter().all(|v| v.is_finite() && *v > 0.)
        && point
            .iter()
            .zip(viewport)
            .all(|(value, size)| value.is_finite() && *value >= 0. && *value <= size)
}

struct Feature {
    id: u32,
    bounds: [f32; 6],
    screen: [f64; 4],
    first: usize,
    last: usize,
    // Empty for contiguous generated buildings: no per-triangle offset array.
    scattered: Vec<u32>,
}
impl Feature {
    fn add(&mut self, offset: usize, vertices: &[GpuVertex]) {
        if offset != self.last + 3 && offset != self.first && self.scattered.is_empty() {
            self.scattered
                .extend((self.first..=self.last).step_by(3).map(|v| v as u32));
        }
        if !self.scattered.is_empty() {
            self.scattered.push(offset as u32);
        }
        self.last = offset;
        for step in [0, 1, 2] {
            for axis in 0..3 {
                let v = vertices[step].position[axis];
                self.bounds[axis] = self.bounds[axis].min(v);
                self.bounds[axis + 3] = self.bounds[axis + 3].max(v);
            }
        }
    }
    fn project(&mut self, m: &[f32], viewport: [f64; 2]) {
        self.screen = screen_rect(self.bounds, m, viewport);
    }
}
/// The screen rectangle a box `[min xyz, max xyz]` covers, padded for
/// rounding; the whole plane when a corner is behind the camera.
fn screen_rect(bounds: [f32; 6], m: &[f32], viewport: [f64; 2]) -> [f64; 4] {
    const EVERYWHERE: [f64; 4] = [
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::INFINITY,
    ];
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for corner in 0..8 {
        let p =
            std::array::from_fn(|i| bounds[if corner & (1 << i) == 0 { i } else { i + 3 }] as f64);
        let clip = transform(p, m);
        if clip[3] < MIN_W || !clip.iter().all(|v| v.is_finite()) {
            return EVERYWHERE;
        }
        let px = (clip[0] / clip[3] + 1.) * viewport[0] / 2.;
        let py = (1. - clip[1] / clip[3]) * viewport[1] / 2.;
        if !px.is_finite() || !py.is_finite() {
            return EVERYWHERE;
        }
        b[0] = b[0].min(px);
        b[1] = b[1].min(py);
        b[2] = b[2].max(px);
        b[3] = b[3].max(py);
    }
    let px = (b[2] - b[0]).max(1.) * 1e-6 + b[0].abs().max(b[2].abs()) * 1e-9;
    let py = (b[3] - b[1]).max(1.) * 1e-6 + b[1].abs().max(b[3].abs()) * 1e-9;
    [b[0] - px, b[1] - py, b[2] + px, b[3] + py]
}
/// Whether a box drawn with `matrix` can cover a screen point. Conservative:
/// a box partly behind the camera covers every point.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn bounds_may_cover(
    bounds: Bounds,
    matrix: &[f32],
    point: [f64; 2],
    viewport: [f64; 2],
) -> bool {
    if !valid_pick_query(matrix, point, viewport) {
        return false;
    }
    let b = screen_rect(bounds.extents(), matrix, viewport);
    point[0] >= b[0] && point[1] >= b[1] && point[0] <= b[2] && point[1] <= b[3]
}
struct Picker {
    features: Vec<Feature>,
    camera: Option<[f32; 16]>,
    viewport: [f64; 2],
    projection_builds: u32,
    candidates: u32,
    tested: u32,
}
impl Picker {
    fn new(mesh: &[GpuVertex], indices: &[u32], ids: &[u32]) -> Result<Self, String> {
        let mut allowed = [false; 1024];
        for id in ids {
            if *id == 0 || *id >= 1024 || allowed[*id as usize] {
                return Err("Invalid or duplicate building ID".into());
            }
            allowed[*id as usize] = true;
        }
        let mut slots = [usize::MAX; 1024];
        let mut features: Vec<Feature> = Vec::with_capacity(ids.len());
        let count = if indices.is_empty() {
            mesh.len()
        } else {
            indices.len()
        };
        for offset in (0..count).step_by(3) {
            let triangle = triangle_at(mesh, indices, offset);
            let id = triangle[0].feature_id;
            if !(1. ..1024.).contains(&id)
                || id.fract() != 0.
                || !allowed[id as usize]
                || triangle[1].feature_id != id
                || triangle[2].feature_id != id
            {
                return Err("Building triangle and metadata IDs differ".into());
            }
            let slot = &mut slots[id as usize];
            if *slot == usize::MAX {
                *slot = features.len();
                features.push(Feature {
                    id: id as u32,
                    bounds: [
                        f32::INFINITY,
                        f32::INFINITY,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                    ],
                    screen: [0.; 4],
                    first: offset,
                    last: offset,
                    scattered: Vec::new(),
                });
            }
            features[*slot].add(offset, &triangle);
        }
        if features.len() != ids.len() {
            return Err("Building metadata has no geometry".into());
        }
        Ok(Self {
            features,
            camera: None,
            viewport: [0.; 2],
            projection_builds: 0,
            candidates: 0,
            tested: 0,
        })
    }
    fn heap_bytes(&self) -> usize {
        self.features.capacity() * std::mem::size_of::<Feature>()
            + self
                .features
                .iter()
                .map(|f| f.scattered.capacity() * 4)
                .sum::<usize>()
    }
    fn pick(
        &mut self,
        mesh: &[GpuVertex],
        indices: &[u32],
        matrix: &[f32],
        point: [f64; 2],
        viewport: [f64; 2],
    ) -> Vec<f64> {
        self.candidates = 0;
        self.tested = 0;
        if !valid_pick_query(matrix, point, viewport) {
            return Vec::new();
        }
        let camera: [f32; 16] = matrix.try_into().unwrap();
        if self.camera != Some(camera) || self.viewport != viewport {
            for feature in &mut self.features {
                feature.project(matrix, viewport);
            }
            self.camera = Some(camera);
            self.viewport = viewport;
            self.projection_builds += 1;
        }
        let mut hits = Vec::new();
        for feature in &self.features {
            let b = feature.screen;
            if point[0] < b[0] || point[1] < b[1] || point[0] > b[2] || point[1] > b[3] {
                continue;
            }
            self.candidates += 1;
            let mut nearest = f64::INFINITY;
            let mut test = |offset: usize| {
                self.tested += 1;
                if let Some(depth) =
                    triangle_hit(&triangle_at(mesh, indices, offset), matrix, point, viewport)
                {
                    nearest = nearest.min(depth);
                }
            };
            if feature.scattered.is_empty() {
                for offset in (feature.first..=feature.last).step_by(3) {
                    test(offset);
                }
            } else {
                for offset in &feature.scattered {
                    test(*offset as usize);
                }
            }
            if nearest.is_finite() {
                hits.push((feature.id, nearest));
            }
        }
        hits.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        hits.into_iter()
            .flat_map(|(id, depth)| [id as f64, depth])
            .collect()
    }
}
fn triangle_at(mesh: &[GpuVertex], indices: &[u32], offset: usize) -> [GpuVertex; 3] {
    std::array::from_fn(|i| {
        mesh[if indices.is_empty() {
            offset + i
        } else {
            indices[offset + i] as usize
        }]
    })
}
fn transform(p: [f64; 3], m: &[f32]) -> Clip {
    std::array::from_fn(|r| {
        m[r] as f64 * p[0] + m[4 + r] as f64 * p[1] + m[8 + r] as f64 * p[2] + m[12 + r] as f64
    })
}
fn plane(p: Clip, index: usize) -> f64 {
    match index {
        0 => p[3] - MIN_W,
        1 => p[0] + p[3],
        2 => p[3] - p[0],
        3 => p[1] + p[3],
        4 => p[3] - p[1],
        5 => p[2],
        _ => p[3] - p[2],
    }
}
fn triangle_hit(
    vertices: &[GpuVertex; 3],
    matrix: &[f32],
    point: [f64; 2],
    viewport: [f64; 2],
) -> Option<f64> {
    let clip = vertices.map(|vertex| transform(vertex.position.map(f64::from), matrix));
    clipped_depth(clip, point, viewport)
}
fn clipped_depth(clip: [Clip; 3], point: [f64; 2], viewport: [f64; 2]) -> Option<f64> {
    // A triangle clipped by seven convex planes has at most ten vertices.
    // Fixed storage avoids heap allocation inside every triangle/plane loop.
    let mut polygon = [[0.; 4]; 16];
    let mut count = 3;
    polygon[..3].copy_from_slice(&clip);
    for index in 0..7 {
        let mut clipped = [[0.; 4]; 16];
        let mut n = 0;
        for i in 0..count {
            let a = polygon[(i + count - 1) % count];
            let b = polygon[i];
            let da = plane(a, index);
            let db = plane(b, index);
            if !da.is_finite() || !db.is_finite() {
                return None;
            }
            if (da >= 0.) != (db >= 0.) {
                let t = da / (da - db);
                if n == 16 {
                    return None;
                }
                clipped[n] = std::array::from_fn(|axis| a[axis] + (b[axis] - a[axis]) * t);
                n += 1;
            }
            if db >= 0. {
                if n == 16 {
                    return None;
                }
                clipped[n] = b;
                n += 1;
            }
        }
        if n < 3 {
            return None;
        }
        polygon = clipped;
        count = n;
    }
    let mut screen = [[0.; 3]; 16];
    for (i, p) in polygon[..count].iter().enumerate() {
        if p[3] < MIN_W {
            return None;
        }
        screen[i] = [
            (p[0] / p[3] + 1.) * viewport[0] / 2.,
            (1. - p[1] / p[3]) * viewport[1] / 2.,
            p[2] / p[3],
        ];
        if screen[i].iter().any(|v| !v.is_finite()) {
            return None;
        }
    }
    let mut nearest = f64::INFINITY;
    for i in 1..count - 1 {
        if let Some(depth) = screen_depth(screen[0], screen[i], screen[i + 1], point) {
            nearest = nearest.min(depth);
        }
    }
    nearest.is_finite().then_some(nearest)
}
fn screen_depth(a: [f64; 3], b: [f64; 3], c: [f64; 3], p: [f64; 2]) -> Option<f64> {
    let area = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if !area.is_finite() || area.abs() < 1e-9 {
        return None;
    }
    let u = ((b[1] - c[1]) * (p[0] - c[0]) + (c[0] - b[0]) * (p[1] - c[1])) / area;
    let v = ((c[1] - a[1]) * (p[0] - c[0]) + (a[0] - c[0]) * (p[1] - c[1])) / area;
    let w = 1. - u - v;
    if [u, v, w].iter().any(|v| !v.is_finite()) || u.min(v).min(w) < -EDGE_EPSILON {
        return None;
    }
    let depth = u * a[2] + v * b[2] + w * c[2];
    (depth.is_finite() && (-EDGE_EPSILON..=1. + EDGE_EPSILON).contains(&depth))
        .then_some(depth.clamp(0., 1.))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_box_covers_only_points_inside_its_projection() {
        let box_ = Bounds::from_extents([-0.2, -0.2, 0.2], [0.2, 0.2, 0.4]);
        let viewport = [800., 800.];
        assert!(bounds_may_cover(box_, &CAMERA, [400., 400.], viewport));
        assert!(bounds_may_cover(box_, &CAMERA, [330., 470.], viewport));
        assert!(!bounds_may_cover(box_, &CAMERA, [100., 400.], viewport));
        assert!(!bounds_may_cover(box_, &CAMERA, [400., 700.], viewport));
        // A corner behind the camera: keep the layer as a candidate.
        let mut behind = CAMERA;
        behind[15] = 0.;
        assert!(bounds_may_cover(box_, &behind, [100., 400.], viewport));
    }
    #[test]
    fn the_largest_footprint_mesh_fits_the_shared_anchoring_slot() {
        use crate::footprint_codec::{
            MAX_ANCHORED_CPU_BYTES, MAX_FOOTPRINT_BUILDINGS, MAX_FOOTPRINT_GEOMETRY_BYTES,
            PICKING_FEATURE_BYTES,
        };
        assert!(std::mem::size_of::<Feature>() <= PICKING_FEATURE_BYTES);
        // Anchoring keeps a subset of the packed source geometry, which the
        // source mesh caps; vertices are the larger part of that geometry.
        let largest = CpuMesh::contiguous_footprint_bytes(
            MAX_FOOTPRINT_GEOMETRY_BYTES / STRIDE,
            0,
            MAX_FOOTPRINT_BUILDINGS,
        );
        assert!(largest <= MAX_ANCHORED_CPU_BYTES);
    }
    fn triangle(id: f32, z: f32) -> Vec<f32> {
        [-0.2, 0.2, z, -0.2, -0.2, z, 0.2, -0.2, z]
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 0., 1., 0., 1., 1., 1., id])
            .collect()
    }
    const CAMERA: [f32; 16] = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    #[test]
    fn terrain_grid_reproduces_the_packed_surface_with_a_missing_sample() {
        use crate::terrain_geometry::{GRID, terrain_mesh};

        let heights = vec![0.000_01; GRID * GRID];
        let mut validity = vec![0; GRID * GRID];
        for row in 1..4 {
            validity[row * GRID + 1..row * GRID + 4].fill(1);
        }
        let origin = 0.375;
        let side = 1. / 128.;
        let (vertices, indices) = terrain_mesh(&heights, &validity, origin, side);
        let work = indices.len();
        let vertex_bytes = vertices.len();
        let mesh_bytes = vertex_bytes + work * 4;
        let packed = CpuMesh::from_indexed_surface(
            vertices,
            vertex_bytes,
            vertex_bytes / 28,
            mesh_bytes,
            Vec::new(),
            indices,
            GRID * GRID,
            origin,
        )
        .unwrap();
        let generated = CpuMesh::from_terrain_grid(
            heights.clone(),
            validity.clone(),
            origin,
            side,
            work,
            mesh_bytes,
        )
        .unwrap();
        assert_eq!(generated.indices, packed.indices);
        assert_eq!(
            generated.cpu_bytes(),
            generated.byte_length() + std::mem::size_of::<CpuMesh>(),
        );
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&generated.vertices),
            bytemuck::cast_slice::<_, u8>(&packed.vertices),
        );
        assert!(
            CpuMesh::from_terrain_grid(heights, validity, origin, side, work + 3, mesh_bytes)
                .is_err()
        );
    }

    #[test]
    fn validates_before_admission() {
        assert!(CpuMesh::new(triangle(1., 0.4), 120, 3, 119, vec![1]).is_err());
        assert!(CpuMesh::new(triangle(1., 0.4), 120, 3, 120, vec![2]).is_err());
        assert!(CpuMesh::new(triangle(1., f32::NAN), 120, 3, 120, vec![1]).is_err());
        assert!(CpuMesh::new(triangle(1., 0.4), 120, 3, 120, vec![1, 1]).is_err());
    }
    #[test]
    fn overlapping_interleaved_features_keep_nearest_depth() {
        let values = [
            triangle(9., 0.7),
            triangle(3., 0.4),
            triangle(9., 0.2),
            triangle(7., 0.2),
        ]
        .concat();
        let mut m = CpuMesh::new(values, 480, 12, 480, vec![3, 7, 9]).unwrap();
        let hits = m.pick(&CAMERA, 45., 55., 100., 100.);
        assert_eq!(
            hits.iter().step_by(2).copied().collect::<Vec<_>>(),
            vec![7., 9., 3.]
        );
        m.pick(&CAMERA, 44., 55., 100., 100.);
        assert_eq!(m.pick_stats()[3], 1);
        m.pick(&CAMERA, 44., 55., 200., 200.);
        assert_eq!(m.pick_stats()[3], 2);
    }
    #[test]
    fn contiguous_features_do_not_allocate_triangle_offsets() {
        let m = CpuMesh::new(
            [triangle(1., 0.4), triangle(1., 0.5)].concat(),
            240,
            6,
            240,
            vec![1],
        )
        .unwrap();
        assert_eq!(m.picker.unwrap().features[0].scattered.capacity(), 0);
    }
    fn packed(points: &[[f32; 3]], id: u32) -> Vec<u8> {
        points
            .iter()
            .flat_map(|p| {
                p.iter()
                    .copied()
                    .chain([1., 0.5, 0.])
                    .flat_map(f32::to_le_bytes)
                    .chain(id.to_le_bytes())
            })
            .collect()
    }
    #[test]
    fn packed_buildings_keep_selection_and_derive_normals_without_legacy_expansion() {
        let bytes = packed(&[[-0.2, 0.2, 0.4], [-0.2, -0.2, 0.4], [0.2, -0.2, 0.4]], 7);
        let mut mesh = CpuMesh::from_packed(bytes.clone(), 84, 3, 84, vec![7]).unwrap();
        assert_eq!(mesh.byte_length(), 84);
        assert_eq!(mesh.vertex_count(), 3);
        assert_eq!(mesh.index_count(), 0);
        assert_eq!(mesh.vertices()[0].normal, [0, 0, 32767, 0]);
        assert_eq!(mesh.pick(&CAMERA, 45., 55., 100., 100.)[0], 7.);
        let old_resource = mesh.resource_id();
        mesh.scale_mercator(0.5).unwrap();
        assert_ne!(mesh.resource_id(), old_resource);
        assert_eq!(mesh.pick(&CAMERA, 47., 53., 100., 100.)[0], 7.);
        for bad in [f32::NAN, f32::INFINITY] {
            let mut corrupt = bytes.clone();
            corrupt[..4].copy_from_slice(&bad.to_le_bytes());
            assert!(CpuMesh::from_packed(corrupt, 84, 3, 84, vec![7]).is_err());
        }
        let mut corrupt = bytes.clone();
        corrupt[24..28].copy_from_slice(&1024u32.to_le_bytes());
        assert!(CpuMesh::from_packed(corrupt, 84, 3, 84, vec![]).is_err());
        let mut corrupt = bytes.clone();
        corrupt[24..28].copy_from_slice(&8u32.to_le_bytes());
        assert!(CpuMesh::from_packed(corrupt, 84, 3, 84, vec![]).is_err());
        assert!(CpuMesh::from_packed(bytes, 84, 3, 83, vec![7]).is_err());
    }
    #[test]
    fn indexed_selectable_mesh_preserves_overlap_and_scattered_triangle_picking() {
        let points = [[-0.2, 0.2, 0.7], [-0.2, -0.2, 0.7], [0.2, -0.2, 0.7]];
        let mut bytes = packed(&points, 9);
        bytes.extend(packed(&points.map(|p| [p[0], p[1], 0.2]), 3));
        // Return to feature9 after the near feature, exercising index offsets.
        let mut mesh = CpuMesh::from_indexed_packed(
            bytes.clone(),
            168,
            6,
            204,
            vec![9, 3],
            vec![0, 1, 2, 3, 4, 5, 0, 1, 2],
        )
        .unwrap();
        let hit = mesh.pick(&CAMERA, 45., 55., 100., 100.);
        assert_eq!(hit.len(), 4);
        assert_eq!([hit[0], hit[2]], [3., 9.]);
        assert_eq!(mesh.pick_stats()[1], 3);
        assert!(
            CpuMesh::from_indexed_packed(bytes, 168, 6, 204, vec![9, 3], vec![0, 1, 3]).is_err()
        );
    }
    #[test]
    fn depth_query_keeps_skirts_and_honors_index_limit() {
        let shape = [[-0.2, 0.2, 0.7], [-0.2, -0.2, 0.7], [0.2, -0.2, 0.7]];
        let skirt = shape.map(|p| [p[0], p[1], 0.3]);
        let mut mesh = CpuMesh::from_indexed_surface(
            packed(&[shape, skirt].concat(), 0),
            168,
            6,
            192,
            vec![],
            vec![0, 1, 2, 3, 4, 5],
            3,
            0.4,
        )
        .unwrap();
        let point = [45., 55.];
        let viewport = [100., 100.];
        assert!(
            mesh.pick(&CAMERA, point[0], point[1], 100., 100.)
                .is_empty()
        );
        assert_eq!(
            mesh.nearest_depth(&CAMERA, point, viewport, 5),
            Some(f64::from(0.7f32))
        );
        assert_eq!(
            mesh.nearest_depth(&CAMERA, point, viewport, 6),
            Some(f64::from(0.3f32))
        );
        assert_eq!(mesh.nearest_depth(&CAMERA, [10., 10.], viewport, 6), None);
        // Inside the tile bounds but outside the triangle.
        assert_eq!(mesh.nearest_depth(&CAMERA, [56., 44.], viewport, 6), None);
        assert_eq!(mesh.nearest_depth(&CAMERA, point, [0., 100.], 6), None);
    }

    #[test]
    fn occluder_and_building_share_depth_after_perspective_clipping() {
        let points = [[-0.16, -0.16, 0.25], [0.16, -0.16, 0.25], [0., 0.16, -0.75]];
        let mut matrix = CAMERA;
        matrix[10] = 0.;
        matrix[11] = 1.;
        matrix[14] = 0.25;
        matrix[15] = 0.5;
        let surface =
            CpuMesh::from_indexed_packed(packed(&points, 0), 84, 3, 96, vec![], vec![0, 1, 2])
                .unwrap();
        let mut building = CpuMesh::from_packed(packed(&points, 7), 84, 3, 84, vec![7]).unwrap();
        let result = building.pick(&matrix, 50., 55., 100., 100.);
        assert_eq!(result.len(), 2);
        assert_eq!(
            surface.nearest_depth(&matrix, [50., 55.], [100., 100.], 3),
            Some(result[1])
        );
    }
    #[test]
    fn indexed_surface_memory_counts_indices_and_rejects_incomplete_or_out_of_range_faces() {
        let bytes = packed(&[[0., 0., 0.], [0., 0., 1.], [1., 0., 1.], [1., 0., 0.]], 0);
        let mesh = CpuMesh::from_indexed_packed(
            bytes.clone(),
            112,
            4,
            136,
            vec![],
            vec![0, 1, 2, 0, 2, 3],
        )
        .unwrap();
        assert_eq!(
            (mesh.vertex_count(), mesh.index_count(), mesh.byte_length()),
            (4, 6, 136)
        );
        assert!(mesh.vertices().iter().all(|v| v.normal == [0, 32767, 0, 0]));
        for indices in [vec![], vec![0, 1], vec![0, 1, 4], vec![0, 1, u32::MAX]] {
            assert!(
                CpuMesh::from_indexed_packed(bytes.clone(), 112, 4, 136, vec![], indices).is_err()
            );
        }
        assert!(
            CpuMesh::from_indexed_packed(
                bytes.clone(),
                112,
                4,
                135,
                vec![],
                vec![0, 1, 2, 0, 2, 3]
            )
            .is_err()
        );
        assert!(CpuMesh::from_indexed_packed(bytes, 112, 4, 136, vec![1], vec![0, 1, 2]).is_err());
    }
    #[test]
    fn depth_only_skirts_preserve_visible_grid_normals_and_legacy_attributes() {
        let bytes = packed(
            &[
                [0., 0., 0.],
                [0., 0., 1.],
                [1., 0., 1.],
                [1., 0., 0.],
                [0., -1., 0.],
                [0., -1., 1.],
            ],
            0,
        );
        let indices = vec![0, 1, 2, 0, 2, 3, 0, 1, 4, 4, 1, 5];
        let surface = CpuMesh::from_indexed_surface(
            bytes.clone(),
            168,
            6,
            216,
            vec![],
            indices.clone(),
            4,
            0.4,
        )
        .unwrap();
        assert!(
            surface.vertices()[..4]
                .iter()
                .all(|v| v.normal == [0, 32767, 0, 0])
        );
        assert!(surface.vertices()[4..].iter().all(|v| v.normal[3] == 32767));
        assert!(surface.vertices()[..4].iter().all(|v| v.color[3] == 0));
        assert!(surface.vertices()[4..].iter().all(|v| v.color[3] == 255));
        assert_eq!(surface.byte_length(), 216);
        let legacy =
            CpuMesh::from_indexed_packed(bytes.clone(), 168, 6, 216, vec![], indices.clone())
                .unwrap();
        assert!(legacy.vertices().iter().all(|v| v.normal[3] == 0));
        assert!(legacy.vertices().iter().all(|v| v.color[3] == 255));
        assert_ne!(legacy.vertices()[0].normal, surface.vertices()[0].normal);
        for invalid in [0, 2, 7] {
            assert!(
                CpuMesh::from_indexed_surface(
                    bytes.clone(),
                    168,
                    6,
                    216,
                    vec![],
                    indices.clone(),
                    invalid,
                    0.4,
                )
                .is_err()
            );
        }
        assert!(CpuMesh::from_indexed_surface(bytes, 168, 6, 216, vec![], vec![], 4, 0.4).is_err());
    }

    #[test]
    fn terrain_palette_uses_physical_height_at_each_latitude() {
        let origin = 0.37;
        let heights = [300., 1950., 700., 1950.];
        let positions = heights
            .into_iter()
            .enumerate()
            .map(|(i, height)| {
                let z = (i / 2) as f32 / 128.;
                let y = height * crate::korea_ground::meter_scale(origin + f64::from(z));
                [(i % 2) as f32 / 128., y as f32, z]
            })
            .collect::<Vec<_>>();
        let bytes = packed(&positions, 0);
        let mesh = CpuMesh::from_indexed_surface(
            bytes.clone(),
            112,
            4,
            136,
            vec![],
            vec![0, 2, 1, 1, 2, 3],
            4,
            origin,
        )
        .unwrap();
        for (vertex, height) in mesh.vertices().iter().zip(heights) {
            assert_eq!(vertex.color[..3], elevation_color(height));
            assert_eq!(vertex.color[3], 255);
        }
        assert_eq!(
            mesh.vertices()
                .iter()
                .map(|v| v.position)
                .collect::<Vec<_>>(),
            positions
        );
        assert_ne!(elevation_color(300.), elevation_color(700.));
        assert_eq!(elevation_color(-20.), elevation_color(0.));
        assert_eq!(elevation_color(2000.), elevation_color(1950.));
        assert!(
            CpuMesh::from_indexed_surface(
                bytes,
                112,
                4,
                136,
                vec![],
                vec![0, 2, 1, 1, 2, 3],
                4,
                f64::NAN,
            )
            .is_err()
        );
    }
}

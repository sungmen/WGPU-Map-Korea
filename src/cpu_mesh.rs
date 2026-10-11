//! Immutable CPU mesh ownership and indexed picking, shared by native/WASM tests.
use crate::render_plan::Bounds;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
const MIN_W: f64 = 1e-8;
const EDGE_EPSILON: f64 = 1e-7;
type Clip = [f64; 4];

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct CpuMesh {
    values: Vec<f32>,
    bounds: Bounds,
    picker: Option<Picker>,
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
        if values.iter().any(|v| !v.is_finite()) {
            return Err("Non-finite mesh value".into());
        }
        let picker = if ids.is_empty() {
            None
        } else {
            Some(Picker::new(&values, &ids)?)
        };
        let bounds = Bounds::from_mesh(&values);
        Ok(Self {
            values,
            bounds,
            picker,
        })
    }
    pub fn length(&self) -> usize {
        self.values.len()
    }
    pub fn byte_length(&self) -> usize {
        self.values.len() * 4
    }
    pub fn cpu_bytes(&self) -> usize {
        self.values.capacity() * 4
            + self.picker.as_ref().map_or(0, Picker::heap_bytes)
            + std::mem::size_of::<Self>()
    }
    /// Result pairs are [ID, nearest WebGPU depth]. All overlapping IDs remain.
    pub fn pick(&mut self, matrix: &[f32], x: f64, y: f64, width: f64, height: f64) -> Vec<f64> {
        self.picker.as_mut().map_or_else(Vec::new, |p| {
            p.pick(&self.values, matrix, [x, y], [width, height])
        })
    }
    pub fn pick_stats(&self) -> Vec<u32> {
        self.picker.as_ref().map_or_else(
            || vec![0; 6],
            |p| {
                vec![
                    p.features.len() as u32,
                    (self.values.len() / 30) as u32,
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
    pub fn values(&self) -> &[f32] {
        &self.values
    }
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }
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
    fn add(&mut self, offset: usize, vertices: &[f32]) {
        if offset != self.last + 30 && offset != self.first && self.scattered.is_empty() {
            self.scattered
                .extend((self.first..=self.last).step_by(30).map(|v| v as u32));
        }
        if !self.scattered.is_empty() {
            self.scattered.push(offset as u32);
        }
        self.last = offset;
        for step in [0, 10, 20] {
            for axis in 0..3 {
                let v = vertices[step + axis];
                self.bounds[axis] = self.bounds[axis].min(v);
                self.bounds[axis + 3] = self.bounds[axis + 3].max(v);
            }
        }
    }
    fn project(&mut self, m: &[f32], viewport: [f64; 2]) {
        let mut b = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for corner in 0..8 {
            let p = std::array::from_fn(|i| {
                self.bounds[if corner & (1 << i) == 0 { i } else { i + 3 }] as f64
            });
            let clip = transform(p, m);
            if clip[3] < MIN_W || !clip.iter().all(|v| v.is_finite()) {
                self.screen = [
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                    f64::INFINITY,
                    f64::INFINITY,
                ];
                return;
            }
            let px = (clip[0] / clip[3] + 1.) * viewport[0] / 2.;
            let py = (1. - clip[1] / clip[3]) * viewport[1] / 2.;
            if !px.is_finite() || !py.is_finite() {
                self.screen = [
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                    f64::INFINITY,
                    f64::INFINITY,
                ];
                return;
            }
            b[0] = b[0].min(px);
            b[1] = b[1].min(py);
            b[2] = b[2].max(px);
            b[3] = b[3].max(py);
        }
        let px = (b[2] - b[0]).max(1.) * 1e-6 + b[0].abs().max(b[2].abs()) * 1e-9;
        let py = (b[3] - b[1]).max(1.) * 1e-6 + b[1].abs().max(b[3].abs()) * 1e-9;
        self.screen = [b[0] - px, b[1] - py, b[2] + px, b[3] + py];
    }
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
    fn new(mesh: &[f32], ids: &[u32]) -> Result<Self, String> {
        let mut allowed = [false; 1024];
        for id in ids {
            if *id == 0 || *id >= 1024 || allowed[*id as usize] {
                return Err("Invalid or duplicate building ID".into());
            }
            allowed[*id as usize] = true;
        }
        let mut slots = [usize::MAX; 1024];
        let mut features: Vec<Feature> = Vec::with_capacity(ids.len());
        for (i, triangle) in mesh.chunks_exact(30).enumerate() {
            let id = triangle[9];
            if !(1. ..1024.).contains(&id)
                || id.fract() != 0.
                || !allowed[id as usize]
                || triangle[19] != id
                || triangle[29] != id
            {
                return Err("Building triangle and metadata IDs differ".into());
            }
            let offset = i * 30;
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
            features[*slot].add(offset, triangle);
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
        mesh: &[f32],
        matrix: &[f32],
        point: [f64; 2],
        viewport: [f64; 2],
    ) -> Vec<f64> {
        self.candidates = 0;
        self.tested = 0;
        if matrix.len() != 16
            || matrix.iter().any(|v| !v.is_finite())
            || viewport.iter().any(|v| !v.is_finite() || *v <= 0.)
            || point.iter().any(|v| !v.is_finite())
            || point[0] < 0.
            || point[1] < 0.
            || point[0] > viewport[0]
            || point[1] > viewport[1]
        {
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
                    triangle_hit(&mesh[offset..offset + 30], matrix, point, viewport)
                {
                    nearest = nearest.min(depth);
                }
            };
            if feature.scattered.is_empty() {
                for offset in (feature.first..=feature.last).step_by(30) {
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
    vertices: &[f32],
    matrix: &[f32],
    point: [f64; 2],
    viewport: [f64; 2],
) -> Option<f64> {
    // A triangle clipped by seven convex planes has at most ten vertices.
    // Fixed storage avoids heap allocation inside every triangle/plane loop.
    let mut polygon = [[0.; 4]; 16];
    let mut count = 3;
    for (i, offset) in [0, 10, 20].into_iter().enumerate() {
        polygon[i] = transform(
            [
                vertices[offset] as f64,
                vertices[offset + 1] as f64,
                vertices[offset + 2] as f64,
            ],
            matrix,
        );
    }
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
}

/// Conservative camera culling. Clip Z follows WebGPU's [0, W] range.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}
impl Bounds {
    pub fn from_extents(min: [f32; 3], max: [f32; 3]) -> Self {
        Self { min, max }
    }
    /// `[min xyz, max xyz]`.
    pub fn extents(&self) -> [f32; 6] {
        [
            self.min[0],
            self.min[1],
            self.min[2],
            self.max[0],
            self.max[1],
            self.max[2],
        ]
    }
    pub fn from_mesh(mesh: &[f32]) -> Self {
        let mut bounds = Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for v in mesh.chunks_exact(10) {
            for (i, value) in v.iter().enumerate().take(3) {
                bounds.min[i] = bounds.min[i].min(*value);
                bounds.max[i] = bounds.max[i].max(*value);
            }
        }
        bounds
    }
    pub fn in_frustum(&self, matrix: &[f32]) -> bool {
        let mut outside = [true; 6];
        for corner in 0..8 {
            let p = std::array::from_fn::<_, 3, _>(|i| {
                if corner & (1 << i) == 0 {
                    self.min[i]
                } else {
                    self.max[i]
                }
            });
            let v = std::array::from_fn::<_, 4, _>(|r| {
                matrix[r] * p[0] + matrix[4 + r] * p[1] + matrix[8 + r] * p[2] + matrix[12 + r]
            });
            let planes = [
                v[0] + v[3],
                v[3] - v[0],
                v[1] + v[3],
                v[3] - v[1],
                v[2],
                v[3] - v[2],
            ];
            for i in 0..6 {
                outside[i] &= planes[i] < 0.0;
            }
        }
        !outside.into_iter().any(|v| v)
    }

    /// Test whether each inward-facing plane can intersect the box.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn overlaps_planes(&self, planes: &[[f64; 4]]) -> bool {
        planes.iter().all(|plane| {
            let mut maximum = plane[3];
            for (axis, coefficient) in plane[..3].iter().enumerate() {
                let extent = if *coefficient >= 0. {
                    self.max[axis]
                } else {
                    self.min[axis]
                };
                maximum += coefficient * f64::from(extent);
            }
            maximum >= 0.
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const IDENTITY: [f32; 16] = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    #[test]
    fn visible_and_crossing_boxes_are_retained() {
        for (min, max) in [
            ([-0.5, -0.5, 0.2], [0.5, 0.5, 0.8]),
            ([-2., -2., -2.], [2., 2., 2.]),
        ] {
            assert!(Bounds { min, max }.in_frustum(&IDENTITY));
        }
    }
    #[test]
    fn all_six_camera_planes_cull() {
        for center in [
            [-3., 0., 0.5],
            [3., 0., 0.5],
            [0., -3., 0.5],
            [0., 3., 0.5],
            [0., 0., -3.],
            [0., 0., 3.],
        ] {
            let b = Bounds {
                min: center.map(|v| v - 0.1),
                max: center.map(|v| v + 0.1),
            };
            assert!(!b.in_frustum(&IDENTITY));
        }
    }
    #[test]
    fn camera_translation_changes_visibility_without_changing_mesh() {
        let b = Bounds {
            min: [4., 0., 0.2],
            max: [5., 0.5, 0.8],
        };
        assert!(!b.in_frustum(&IDENTITY));
        let mut m = IDENTITY;
        m[12] = -4.5;
        assert!(b.in_frustum(&m));
    }
    #[test]
    fn shared_edge_contact_is_visible() {
        assert!(
            Bounds {
                min: [1., 0., 0.],
                max: [2., 0.5, 1.]
            }
            .in_frustum(&IDENTITY)
        );
    }
}

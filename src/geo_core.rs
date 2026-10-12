//! GIS/camera/coverage kernels. Browser adapters pass data and display results.
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
const CIRCUMFERENCE: f64 = 2. * std::f64::consts::PI * 6_371_008.8;
fn origin(lon: f64, lat: f64) -> Result<[f64; 3], String> {
    if !lon.is_finite() || !lat.is_finite() || lon.abs() > 180. || lat.abs() > 85.05112878 {
        return Err("Invalid Mercator origin".into());
    }
    let p = mercator(lon, lat);
    Ok([p[0], p[1], 1. / (CIRCUMFERENCE * lat.to_radians().cos())])
}
fn mercator(lon: f64, lat: f64) -> [f64; 2] {
    [
        (lon + 180.) / 360.,
        (1. - (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.)
            .tan()
            .ln()
            / std::f64::consts::PI)
            / 2.,
    ]
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn local_coordinates(
    lon: f64,
    lat: f64,
    origin_lon: f64,
    origin_lat: f64,
) -> Result<Vec<f64>, String> {
    let o = origin(origin_lon, origin_lat)?;
    if !lon.is_finite() || !lat.is_finite() || lat.abs() > 85.05112878 {
        return Err("Invalid Mercator position".into());
    }
    let p = mercator(lon, lat);
    Ok(vec![(p[0] - o[0]) / o[2], (p[1] - o[1]) / o[2]])
}
pub fn camera_matrix(matrix: &[f64], lon: f64, lat: f64) -> Result<[f32; 16], String> {
    if matrix.len() != 16 || matrix.iter().any(|v| !v.is_finite()) {
        return Err("Invalid map camera matrix".into());
    }
    let [x, y, s] = origin(lon, lat)?;
    let mut result = [0f32; 16];
    for row in 0..4 {
        result[row] = (matrix[row] * s) as f32;
        result[4 + row] = (matrix[8 + row] * s) as f32;
        result[8 + row] = (matrix[4 + row] * s) as f32;
        result[12 + row] = (matrix[row] * x + matrix[4 + row] * y + matrix[12 + row]) as f32;
    }
    for col in 0..4 {
        result[col * 4 + 2] =
            ((result[col * 4 + 2] as f64 + result[col * 4 + 3] as f64) * 0.5) as f32;
    }
    if result.iter().any(|v| !v.is_finite()) {
        return Err("Camera exceeds Float32 range".into());
    }
    Ok(result)
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn compose_camera(matrix: &[f64], lon: f64, lat: f64) -> Result<Vec<f32>, String> {
    Ok(camera_matrix(matrix, lon, lat)?.to_vec())
}

/// Low two bits select terrain LOD (coarse/medium/fine); bit two enables
/// detailed building tiles. Overview buildings remain independent of this bit.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn building_view_policy(zoom: f64, buildings_enabled: bool) -> Result<u32, String> {
    if !zoom.is_finite() {
        return Err("Invalid map zoom".into());
    }
    let detailed = buildings_enabled && zoom >= 14.3;
    let lod = if detailed || zoom >= 15.3 {
        2
    } else if zoom >= 13. {
        1
    } else {
        0
    };
    Ok(lod | if detailed { 4 } else { 0 })
}

/// Camera zoom noise may refine at the usual thresholds, but must move a
/// quarter zoom level back before an already displayed LOD becomes coarser.
/// The stateless legacy policy remains available for existing callers.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn building_view_policy_stable(
    zoom: f64,
    buildings_enabled: bool,
    previous: u32,
) -> Result<u32, String> {
    if !matches!(previous, 0 | 1 | 2 | 6) {
        return Err("Invalid previous building view policy".into());
    }
    let base = building_view_policy(zoom, buildings_enabled)?;
    let detailed = buildings_enabled && (zoom >= 14.3 || (previous & 4 != 0 && zoom >= 14.05));
    let lod = if detailed || (previous & 3 == 2 && zoom >= 15.05) {
        2
    } else if base & 3 == 0 && previous & 3 >= 1 && zoom >= 12.75 {
        1
    } else {
        base & 3
    };
    Ok(lod | if detailed { 4 } else { 0 })
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct GroundField {
    values: Vec<f32>,
    rows: usize,
    extent: f64,
    step: f64,
    origin: [f64; 3],
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl GroundField {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(
        values: Vec<f32>,
        rows: usize,
        step: f64,
        extent: f64,
        lon: f64,
        lat: f64,
    ) -> Result<Self, String> {
        if rows < 2
            || rows.checked_mul(rows) != Some(values.len())
            || values.len() > 4 * 1024 * 1024
            || !step.is_finite()
            || step <= 0.
            || !extent.is_finite()
            || extent <= 0.
            || ((rows - 1) as f64 * step - 2. * extent).abs() > 1e-6
            || values.iter().any(|v| !v.is_finite())
        {
            return Err("Invalid bounded ground grid".into());
        }
        Ok(Self {
            values,
            rows,
            step,
            extent,
            origin: origin(lon, lat)?,
        })
    }
    pub fn cpu_bytes(&self) -> usize {
        self.values.capacity() * 4 + std::mem::size_of::<Self>()
    }
    pub fn sample(&self, lon: f64, lat: f64) -> Option<f64> {
        if !lon.is_finite() || !lat.is_finite() || lat.abs() > 85.05112878 {
            return None;
        }
        let p = mercator(lon, lat);
        self.local(
            (p[0] - self.origin[0]) / self.origin[2],
            (p[1] - self.origin[1]) / self.origin[2],
        )
    }
    pub fn local(&self, x: f64, z: f64) -> Option<f64> {
        if !x.is_finite() || !z.is_finite() || x.abs() > self.extent || z.abs() > self.extent {
            return None;
        }
        let c = (x + self.extent) / self.step;
        let r = (z + self.extent) / self.step;
        let a = (c.floor() as usize).min(self.rows - 2);
        let b = (r.floor() as usize).min(self.rows - 2);
        let fx = c - a as f64;
        let fz = r - b as f64;
        Some(
            self.values[b * self.rows + a] as f64 * (1. - fx) * (1. - fz)
                + self.values[b * self.rows + a + 1] as f64 * fx * (1. - fz)
                + self.values[(b + 1) * self.rows + a] as f64 * (1. - fx) * fz
                + self.values[(b + 1) * self.rows + a + 1] as f64 * fx * fz,
        )
    }
}
fn valid_rect(r: &[f64]) -> bool {
    r.len() == 4 && r.iter().all(|v| v.is_finite()) && r[0] < r[2] && r[1] < r[3]
}
fn intersects(a: &[f64], b: &[f64]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}
pub fn covered(bounds: &[f64], terrain: &[f64]) -> bool {
    if !valid_rect(bounds)
        || !terrain.len().is_multiple_of(4)
        || terrain.chunks_exact(4).any(|r| !valid_rect(r))
    {
        return false;
    }
    let tiles = terrain
        .chunks_exact(4)
        .filter(|r| intersects(bounds, r))
        .collect::<Vec<_>>();
    if tiles
        .iter()
        .any(|r| r[0] <= bounds[0] && r[1] <= bounds[1] && r[2] >= bounds[2] && r[3] >= bounds[3])
    {
        return true;
    }
    let mut xs = vec![bounds[0], bounds[2]];
    let mut zs = vec![bounds[1], bounds[3]];
    for r in &tiles {
        for x in [r[0], r[2]] {
            if x > bounds[0] && x < bounds[2] {
                xs.push(x);
            }
        }
        for z in [r[1], r[3]] {
            if z > bounds[1] && z < bounds[3] {
                zs.push(z);
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    zs.sort_by(f64::total_cmp);
    zs.dedup();
    for z in zs.windows(2) {
        for x in xs.windows(2) {
            let px = (x[0] + x[1]) / 2.;
            let pz = (z[0] + z[1]) / 2.;
            if !tiles
                .iter()
                .any(|r| px >= r[0] && px <= r[2] && pz >= r[1] && pz <= r[3])
            {
                return false;
            }
        }
    }
    true
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn coverage_mask(buildings: &[f64], terrain: &[f64]) -> Vec<u8> {
    if !buildings.len().is_multiple_of(4)
        || buildings.len() > 4 * 1023
        || !terrain.len().is_multiple_of(4)
        || terrain.len() > 4 * 144
    {
        return Vec::new();
    }
    buildings
        .chunks_exact(4)
        .map(|r| u8::from(covered(r, terrain)))
        .collect()
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct TileIndex {
    bounds: Vec<f64>,
    keys: Vec<String>,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl TileIndex {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(bounds: Vec<f64>, keys: Vec<String>) -> Result<Self, String> {
        if !bounds.len().is_multiple_of(4)
            || bounds.len() / 4 != keys.len()
            || bounds.chunks_exact(4).any(|r| !valid_rect(r))
            || keys.iter().any(|k| k.is_empty())
        {
            return Err("Invalid tile catalog".into());
        }
        let unique = keys.iter().collect::<std::collections::HashSet<_>>();
        if unique.len() != keys.len() {
            return Err("Duplicate tile key".into());
        }
        Ok(Self { bounds, keys })
    }
    pub fn cpu_bytes(&self) -> usize {
        self.bounds.capacity() * 8
            + self.keys.capacity() * std::mem::size_of::<String>()
            + self.keys.iter().map(String::capacity).sum::<usize>()
            + std::mem::size_of::<Self>()
    }
    pub fn visible(&self, view: &[f64], x: f64, z: f64) -> Result<Vec<u32>, String> {
        if view.len() != 4
            || view.iter().any(|v| !v.is_finite())
            || view[0] > view[2]
            || view[1] > view[3]
            || !x.is_finite()
            || !z.is_finite()
        {
            return Err("Invalid tile viewport".into());
        }
        let mut visible = self
            .bounds
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, r)| intersects(r, view))
            .map(|(i, r)| {
                let dx = (r[0] + r[2]) / 2. - x;
                let dz = (r[1] + r[3]) / 2. - z;
                (i, dx * dx + dz * dz)
            })
            .collect::<Vec<_>>();
        visible.sort_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| self.keys[a.0].cmp(&self.keys[b.0]))
        });
        Ok(visible.into_iter().map(|(i, _)| i as u32).collect())
    }

    /// Retain installed geometry across camera rotation inside a bounded
    /// viewport margin. Browser callers still apply their byte/count caps to
    /// this priority order. Ground may pass retained building rectangles as
    /// support bounds so terrain coverage survives the same camera movement.
    #[allow(clippy::too_many_arguments)]
    pub fn visible_stable(
        &self,
        view: &[f64],
        x: f64,
        z: f64,
        retained: &[u32],
        guard: f64,
        support: &[f64],
        prefetch_guard: bool,
    ) -> Result<Vec<u32>, String> {
        // Reuse the existing input validation and distance/key ordering.
        let visible = self.visible(view, x, z)?;
        if !guard.is_finite()
            || !(0. ..=0.2).contains(&guard)
            || retained.len() > self.keys.len()
            || retained.iter().any(|i| *i as usize >= self.keys.len())
            || !support.len().is_multiple_of(4)
            || support.len() > 4 * 24
            || support.chunks_exact(4).any(|r| !valid_rect(r))
        {
            return Err("Invalid bounded retained tile viewport".into());
        }
        let mut selected = vec![false; self.keys.len()];
        for i in retained {
            if std::mem::replace(&mut selected[*i as usize], true) {
                return Err("Duplicate retained tile index".into());
            }
        }
        selected.fill(false);
        let dx = (view[2] - view[0]) * guard;
        let dz = (view[3] - view[1]) * guard;
        let expanded = [view[0] - dx, view[1] - dz, view[2] + dx, view[3] + dz];
        if expanded.iter().any(|v| !v.is_finite()) {
            return Err("Retained tile viewport exceeds Float64 range".into());
        }
        let mut result = Vec::new();
        for i in retained {
            let i = *i as usize;
            if intersects(&self.bounds[i * 4..i * 4 + 4], &expanded) {
                result.push(i as u32);
                selected[i] = true;
            }
        }
        let requested = if prefetch_guard {
            self.visible(&expanded, x, z)?
        } else {
            visible
        };
        // Dependencies come before fresh terrain, but retained native owners
        // keep their order and identity until leaving the guarded region.
        let mut supported = self
            .bounds
            .chunks_exact(4)
            .enumerate()
            .filter(|(i, r)| {
                !selected[*i]
                    && support
                        .chunks_exact(4)
                        .any(|s| intersects(s, &expanded) && intersects(r, s))
            })
            .map(|(i, r)| {
                let dx = (r[0] + r[2]) * 0.5 - x;
                let dz = (r[1] + r[3]) * 0.5 - z;
                (i, dx * dx + dz * dz)
            })
            .collect::<Vec<_>>();
        supported.sort_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| self.keys[a.0].cmp(&self.keys[b.0]))
        });
        for (i, _) in supported {
            selected[i] = true;
            result.push(i as u32);
        }
        for i in requested {
            if !selected[i as usize] {
                result.push(i);
                selected[i as usize] = true;
            }
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ground_interpolates_edges_and_rejects_unsafe_grids() {
        let g = GroundField::new(
            vec![0., 10., 20., 10., 20., 30., 20., 30., 40.],
            3,
            30.,
            30.,
            126.978,
            37.5665,
        )
        .unwrap();
        assert_eq!(g.local(15., 15.), Some(30.));
        assert_eq!(g.local(30., 30.), Some(40.));
        assert_eq!(g.local(31., 0.), None);
        assert!(GroundField::new(vec![0.; 8], 3, 30., 30., 126.978, 37.5665).is_err());
    }
    #[test]
    fn coverage_preserves_seams_and_rejects_holes() {
        assert!(covered(
            &[5., 2., 15., 8.],
            &[0., 0., 10., 10., 10., 0., 20., 10.]
        ));
        assert!(!covered(
            &[5., 2., 15., 8.],
            &[0., 0., 9., 10., 10., 0., 20., 10.]
        ));
        assert!(!covered(&[5., 2., 15., 8.], &[]));
    }
    #[test]
    fn overview_coverage_accepts_the_complete_catalog_with_bounded_inputs() {
        let source = [5., 2., 15., 8.];
        let terrain = [0., 0., 10., 10., 10., 0., 20., 10.];
        // The previous 24-source limit hid every overview building.
        assert_eq!(coverage_mask(&source.repeat(777), &terrain), vec![1; 777]);
        assert_eq!(coverage_mask(&source.repeat(1023), &terrain), vec![1; 1023]);
        assert!(coverage_mask(&source.repeat(1024), &terrain).is_empty());
        assert!(coverage_mask(&source[..3], &terrain).is_empty());
        assert!(coverage_mask(&source, &terrain[..7]).is_empty());
        assert_eq!(
            coverage_mask(&source, &[0., 0., 20., 10.].repeat(144)),
            vec![1]
        );
        assert!(coverage_mask(&source, &[0., 0., 20., 10.].repeat(145)).is_empty());
        assert_eq!(coverage_mask(&[f64::NAN, 2., 15., 8.], &terrain), vec![0]);
        assert_eq!(
            coverage_mask(&source, &[0., 0., f64::INFINITY, 10.]),
            vec![0]
        );
        assert_eq!(coverage_mask(&source, &[]), vec![0]);
    }
    #[test]
    fn building_view_policy_keeps_overview_terrain_coarse_and_bounds_detail_transitions() {
        for (zoom, enabled, expected) in [
            (9., true, 0),
            (10.8, true, 0),
            (12.999, true, 0),
            (13., true, 1),
            (13.6, true, 1),
            (14.299, true, 1),
            (14.3, true, 6),
            (14.3, false, 1),
            (15.299, false, 1),
            (15.3, false, 2),
            (15.3, true, 6),
            (19., false, 2),
            (19., true, 6),
            (-1., true, 0),
        ] {
            assert_eq!(building_view_policy(zoom, enabled).unwrap(), expected);
        }
        for zoom in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(building_view_policy(zoom, true).is_err());
        }
    }
    #[test]
    fn tile_priority_is_stable_and_inclusive() {
        let index = TileIndex::new(
            vec![0., 0., 10., 10., 10., 0., 20., 10., 20., 0., 30., 10.],
            vec!["a".into(), "b".into(), "c".into()],
        )
        .unwrap();
        assert_eq!(
            index.visible(&[10., 0., 20., 10.], 15., 5.).unwrap(),
            vec![1, 0, 2]
        );
        assert!(index.visible(&[10., 0., 20., 10.], f64::NAN, 5.).is_err());
        assert!(
            TileIndex::new(
                vec![0., 0., 10., 10., 0., 0., 10., 10.],
                vec!["a".into(), "a".into()]
            )
            .is_err()
        );
    }
    #[test]
    fn installed_detail_priority_survives_orbit_margin_then_releases_distant_tiles() {
        let index = TileIndex::new(
            vec![
                0., 0., 10., 10., 10., 0., 20., 10., 20., 0., 30., 10., 30., 0., 40., 10.,
            ],
            vec!["a".into(), "b".into(), "c".into(), "d".into()],
        )
        .unwrap();
        let old = [1, 0];
        assert_eq!(
            index.visible(&[11., 0., 31., 10.], 25., 5.).unwrap(),
            vec![2, 1, 3]
        );
        assert_eq!(
            index
                .visible_stable(&[11., 0., 31., 10.], 25., 5., &old, 0.2, &[], false)
                .unwrap(),
            vec![1, 0, 2, 3]
        );
        // The same native handles keep their order across changing centers.
        assert_eq!(
            index
                .visible_stable(&[11.2, 0., 31.2, 10.], 27., 5., &old, 0.2, &[], false)
                .unwrap(),
            vec![1, 0, 2, 3]
        );
        assert_eq!(
            index
                .visible_stable(&[24.01, 0., 44.01, 10.], 34., 5., &old, 0.2, &[], false)
                .unwrap(),
            vec![3, 2]
        );
        assert!(
            index
                .visible_stable(&[0., 0., 10., 10.], 5., 5., &[0, 0], 0.2, &[], false)
                .is_err()
        );
        assert!(
            index
                .visible_stable(&[0., 0., 10., 10.], 5., 5., &[4], 0.2, &[], false)
                .is_err()
        );
        assert!(
            index
                .visible_stable(&[0., 0., 10., 10.], 5., 5., &[], 0.21, &[], false)
                .is_err()
        );
    }
    #[test]
    fn guard_terrain_covers_whole_retained_building_tiles_without_remote_dependencies() {
        let index = TileIndex::new(
            vec![0., 0., 10., 10., 10., 0., 20., 10., 20., 0., 30., 10.],
            vec!["a".into(), "b".into(), "c".into()],
        )
        .unwrap();
        let bounds = [0., 0., 10., 10.];
        assert_eq!(
            index
                .visible_stable(&bounds, 5., 5., &[0], 0.2, &[], true)
                .unwrap(),
            vec![0, 1]
        );
        let building = [10.5, 1., 29.9, 9.];
        let selected = index
            .visible_stable(&bounds, 5., 5., &[0], 0.2, &building, true)
            .unwrap();
        assert_eq!(selected, vec![0, 1, 2]);
        let terrain = selected
            .iter()
            .flat_map(|i| index.bounds[*i as usize * 4..*i as usize * 4 + 4].to_vec())
            .collect::<Vec<_>>();
        assert!(covered(&building, &terrain));
        assert_eq!(
            index
                .visible_stable(&bounds, 5., 5., &[0], 0.2, &[20., 1., 29., 9.], true)
                .unwrap(),
            vec![0, 1]
        );
        assert!(
            index
                .visible_stable(&bounds, 5., 5., &[], 0.2, &building.repeat(25), true)
                .is_err()
        );
    }
    #[test]
    fn stable_lod_policy_refines_at_original_thresholds_and_requires_clear_zoom_out() {
        let mut policy = 0;
        for (zoom, enabled, expected) in [
            (12.99, true, 0),
            (13., true, 1),
            (12.99, true, 1),
            (12.76, true, 1),
            (12.74, true, 0),
            (14.3, true, 6),
            (14.29, true, 6),
            (14.06, true, 6),
            (14.04, true, 1),
            (15.3, false, 2),
            (15.29, false, 2),
            (15.06, false, 2),
            (15.04, false, 1),
            (14.3, true, 6),
            (14.29, false, 1),
        ] {
            policy = building_view_policy_stable(zoom, enabled, policy).unwrap();
            assert_eq!(policy, expected, "zoom={zoom} enabled={enabled}");
        }
        assert!(building_view_policy_stable(f64::NAN, true, 0).is_err());
        assert!(building_view_policy_stable(14., true, 7).is_err());
    }
    #[test]
    fn camera_rejects_nonfinite_and_overflowed_matrices() {
        assert!(camera_matrix(&[f64::NAN; 16], 126.978, 37.5665).is_err());
        assert!(camera_matrix(&[f64::MAX; 16], 126.978, 37.5665).is_err());
    }
}

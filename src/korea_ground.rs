//! Surface-only sampling and corner anchoring for the active national LOD.
//! Indexed skirts occlude cracks but must never change the building foundation.
use crate::instances::CpuInstancesV2;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
const GRID: usize = 129;
const CIRCUMFERENCE: f64 = 2. * std::f64::consts::PI * 6_371_008.8;
struct TileGround {
    origin: [f64; 2],
    side: f64,
    values: Vec<f32>,
    valid: Vec<u8>,
}
impl TileGround {
    fn sample(&self, x: f64, z: f64) -> Option<f64> {
        let c = (x - self.origin[0]) / self.side * 128.;
        let r = (z - self.origin[1]) / self.side * 128.;
        if !c.is_finite()
            || !r.is_finite()
            || c < -1e-7
            || r < -1e-7
            || c > 128. + 1e-7
            || r > 128. + 1e-7
        {
            return None;
        }
        let c = c.clamp(0., 128.);
        let r = r.clamp(0., 128.);
        let a = (c.floor() as usize).min(127);
        let b = (r.floor() as usize).min(127);
        let fx = c - a as f64;
        let fz = r - b as f64;
        let nw = b * GRID + a;
        let sw = nw + GRID;
        let ne = nw + 1;
        let se = sw + 1;
        let (ids, weights) = if fx + fz <= 1. {
            ([nw, sw, ne], [1. - fx - fz, fz, fx])
        } else {
            ([ne, sw, se], [1. - fz, 1. - fx, fx + fz - 1.])
        };
        if ids.iter().any(|i| self.valid[*i] != 1) {
            return None;
        }
        Some(
            ids.into_iter()
                .zip(weights)
                .map(|(i, w)| f64::from(self.values[i]) * w)
                .sum(),
        )
    }
    fn cpu_bytes(&self) -> usize {
        self.values.capacity() * 4 + self.valid.capacity() + std::mem::size_of::<Self>()
    }
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct GroundAtlas {
    tiles: BTreeMap<String, TileGround>,
    active: BTreeSet<String>,
    lookup: BTreeMap<(u32, u32, u32), String>,
    fallback: Vec<String>,
    generation: u32,
    active_levels: u8,
    terrain_enabled: bool,
}
impl Default for GroundAtlas {
    fn default() -> Self {
        Self::new()
    }
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl GroundAtlas {
    pub fn anchor_footprints(
        &self,
        owner: &crate::FootprintMesh,
        admitted: Vec<u32>,
        roof_only: Vec<u8>,
        origin_x: f64,
        origin_z: f64,
    ) -> Result<crate::CpuMesh, String> {
        owner.anchor(
            self.terrain_enabled.then_some(self),
            admitted,
            roof_only,
            [origin_x, origin_z],
        )
    }
    /// Rebuild a footprint mesh the browser uploaded and then freed, so a click
    /// can pick against it. Anchoring is deterministic: the same owner,
    /// admission, roof flags, origin and ground generation give the same
    /// geometry. The caller passes those inputs, and the uploaded mesh's
    /// `layer_resource`, which the rebuilt mesh takes.
    #[allow(clippy::too_many_arguments)]
    pub fn reanchor_footprints(
        &self,
        owner: &crate::FootprintMesh,
        admitted: Vec<u32>,
        roof_only: Vec<u8>,
        origin_x: f64,
        origin_z: f64,
        generation: f64,
        layer_resource: f64,
    ) -> Result<crate::CpuMesh, String> {
        if generation != self.anchor_generation() {
            return Err("Ground changed since the footprint mesh was uploaded".into());
        }
        let mut mesh = self.anchor_footprints(owner, admitted, roof_only, origin_x, origin_z)?;
        mesh.adopt_resource(layer_resource)?;
        Ok(mesh)
    }
    /// The ground state anchoring sees: the sampling generation, or -1 while
    /// terrain is off and footprints stand on flat ground.
    pub fn anchor_generation(&self) -> f64 {
        if self.terrain_enabled {
            f64::from(self.generation)
        } else {
            -1.
        }
    }
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new() -> Self {
        Self {
            tiles: BTreeMap::new(),
            active: BTreeSet::new(),
            lookup: BTreeMap::new(),
            fallback: Vec::new(),
            generation: 0,
            active_levels: 0,
            terrain_enabled: true,
        }
    }
    pub fn set_terrain_enabled(&mut self, enabled: bool) {
        self.terrain_enabled = enabled;
    }
    pub fn insert(
        &mut self,
        key: String,
        values: Vec<f32>,
        valid: Vec<u8>,
        origin_x: f64,
        origin_z: f64,
        side: f64,
    ) -> Result<usize, String> {
        if key.is_empty()
            || key.len() > 256
            || values.len() != GRID * GRID
            || valid.len() != GRID * GRID
            || values.iter().any(|v| !v.is_finite())
            || valid.iter().any(|v| *v > 1)
            || [origin_x, origin_z, side].iter().any(|v| !v.is_finite())
            || side <= 0.
            || side > 1.
            || origin_x < 0.
            || origin_z < 0.
            || origin_x + side > 1. + 1e-12
            || origin_z + side > 1. + 1e-12
        {
            return Err("Invalid V2 bounded terrain surface".into());
        }
        let tile = TileGround {
            origin: [origin_x, origin_z],
            side,
            values,
            valid,
        };
        // Reserve the active-set and aligned-lookup entries before activation.
        let bytes = tile.cpu_bytes() + key.capacity() * 3 + 256;
        let previous = self.tiles.get(&key).map_or(0, TileGround::cpu_bytes);
        if self
            .cpu_bytes()
            .saturating_sub(previous)
            .saturating_add(bytes)
            > 128 * 1024 * 1024
        {
            return Err("National ground ownership exceeds CPU budget".into());
        }
        let active = self.active.contains(&key);
        if active {
            self.generation = self.generation.wrapping_add(1);
        }
        self.tiles.insert(key, tile);
        if active {
            self.rebuild_lookup();
        }
        Ok(bytes)
    }
    pub fn remove(&mut self, key: &str) {
        let active = self.active.remove(key);
        if active {
            self.generation = self.generation.wrapping_add(1);
        }
        self.tiles.remove(key);
        if active {
            self.rebuild_lookup();
        }
    }
    pub fn set_active(&mut self, keys: Vec<String>) -> Result<bool, String> {
        if keys.len() > 2048 || keys.iter().any(|k| !self.tiles.contains_key(k)) {
            return Err("Active terrain surface is missing".into());
        }
        let active = keys.into_iter().collect();
        if self.active == active {
            return Ok(false);
        }
        self.active = active;
        self.rebuild_lookup();
        self.generation = self.generation.wrapping_add(1);
        Ok(true)
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
    pub fn cpu_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .tiles
                .iter()
                .map(|(k, t)| k.capacity() + 64 + t.cpu_bytes())
                .sum::<usize>()
            + self.active.iter().map(|k| k.capacity() + 48).sum::<usize>()
            + self
                .lookup
                .values()
                .map(|k| k.capacity() + 64)
                .sum::<usize>()
            + self.fallback.iter().map(String::capacity).sum::<usize>()
    }
    pub fn sample_mercator(&self, x: f64, z: f64) -> Option<f64> {
        if !x.is_finite() || !z.is_finite() {
            return None;
        }
        // At most seven levels, independent of active tile count. Check both
        // neighbors at exact boundaries so a valid adjacent triangle can win.
        for level in (7..=13).rev() {
            if self.active_levels & (1 << (level - 7)) == 0 {
                continue;
            }
            let n = f64::from(1u32 << level);
            let cx = x * n;
            let cz = z * n;
            let (columns, column_count) = tile_neighbors(cx);
            let (rows, row_count) = tile_neighbors(cz);
            for row in rows.iter().take(row_count) {
                for column in columns.iter().take(column_count) {
                    if let Some(key) = self.lookup.get(&(level, *column, *row))
                        && let Some(value) = self.tiles[key].sample(x, z)
                    {
                        return Some(value);
                    }
                }
            }
        }
        self.fallback
            .iter()
            .filter_map(|key| {
                let tile = &self.tiles[key];
                Some((tile.side, tile.sample(x, z)?))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, value)| value)
    }
    pub fn sample_ground(&self, lon: f64, lat: f64) -> Option<f64> {
        let p = crate::korea_runtime::mercator_from_lng_lat(lon, lat).ok()?;
        Some(self.sample_mercator(p[0], p[1])? / meter_scale(p[1]))
    }
    /// The visible terrain supplies the ground Y for each corner. In flat mode
    /// the floor is zero and the roof uses the building's physical thickness.
    pub fn anchor_selected(
        &self,
        owner: &CpuInstancesV2,
        indices: Vec<u32>,
        min_heights: Vec<f64>,
        roof_heights: Vec<f64>,
        origin_x: f64,
        origin_z: f64,
    ) -> Result<CpuInstancesV2, String> {
        if min_heights.len() != owner.count()
            || roof_heights.len() != owner.count()
            || [origin_x, origin_z].iter().any(|v| !v.is_finite())
            || min_heights.iter().zip(&roof_heights).any(|(min, roof)| {
                !min.is_finite() || !roof.is_finite() || *min < 0. || min >= roof
            })
        {
            return Err("Invalid instance physical height metadata".into());
        }
        let mut seen = BTreeSet::new();
        let mut selected = Vec::with_capacity(indices.len());
        for index in indices {
            if index as usize >= owner.count() || !seen.insert(index) {
                return Err("Invalid or duplicate admitted instance index".into());
            }
            let i = index as usize;
            let mut instance = owner.instances()[i];
            let [w, n, e, s] = instance.bounds;
            // Each rectangle has only two distinct latitudes. Reuse physical
            // offsets at NW/NE and SW/SE instead of four transcendental calls.
            let north = origin_z + f64::from(n);
            let south = origin_z + f64::from(s);
            let scales = [meter_scale(north), meter_scale(south)];
            let (min_height, roof_height) = if self.terrain_enabled {
                (min_heights[i], roof_heights[i])
            } else {
                (0., roof_heights[i] - min_heights[i])
            };
            let floors = scales.map(|scale| min_height * scale);
            let roofs = scales.map(|scale| roof_height * scale);
            let mut complete = true;
            for (corner, (x, z)) in [(w, n), (w, s), (e, n), (e, s)].into_iter().enumerate() {
                let x = origin_x + f64::from(x);
                let z = origin_z + f64::from(z);
                let ground = if self.terrain_enabled {
                    self.sample_mercator(x, z)
                } else {
                    Some(0.)
                };
                let Some(ground) = ground else {
                    complete = false;
                    break;
                };
                instance.floor[corner] = (ground + floors[corner % 2]) as f32;
                instance.roof[corner] = (ground + roofs[corner % 2]) as f32;
                if !instance.floor[corner].is_finite()
                    || !instance.roof[corner].is_finite()
                    || instance.floor[corner] >= instance.roof[corner]
                {
                    return Err("Anchored instance exceeds Float32 range".into());
                }
            }
            if complete {
                selected.push(instance)
            }
        }
        Ok(CpuInstancesV2::from_instances(selected))
    }
}
impl GroundAtlas {
    fn rebuild_lookup(&mut self) {
        self.lookup.clear();
        self.fallback.clear();
        self.active_levels = 0;
        for key in &self.active {
            let tile = &self.tiles[key];
            let level = (-tile.side.log2()).round() as u32;
            let n = 2f64.powi(level as i32);
            let x = tile.origin[0] * n;
            let z = tile.origin[1] * n;
            if (7..=13).contains(&level)
                && (n * tile.side - 1.).abs() < 1e-12
                && (x - x.round()).abs() < 1e-8
                && (z - z.round()).abs() < 1e-8
            {
                self.active_levels |= 1 << (level - 7);
                self.lookup
                    .insert((level, x.round() as u32, z.round() as u32), key.clone());
            } else {
                self.fallback.push(key.clone());
            }
        }
    }
}
fn tile_neighbors(position: f64) -> ([u32; 2], usize) {
    let current = position.floor() as u32;
    let neighbor = if (position - position.round()).abs() < 1e-9 {
        (position.round() as u32).saturating_sub(1)
    } else {
        current
    };
    ([current, neighbor], if current == neighbor { 1 } else { 2 })
}
pub(crate) fn meter_scale(y: f64) -> f64 {
    // cos(atan(sinh(t))) = 1/cosh(t). This is the identical latitude
    // correction with one transcendental operation rather than three.
    (std::f64::consts::PI * (1. - 2. * y)).cosh() / CIRCUMFERENCE
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::GpuInstanceV2;
    #[test]
    fn aligned_lookup_prefers_fine_ground_and_valid_boundary_neighbor() {
        let mut atlas = GroundAtlas::new();
        let x = 110. / 128.;
        let z = 50. / 128.;
        for (key, side, base, valid) in [
            ("parent", 1. / 128., 1e-5, 1),
            ("fine", 1. / 256., 2e-5, 1),
            ("hole", 1. / 256., 3e-5, 0),
        ] {
            let origin = if key == "hole" { x + 1. / 256. } else { x };
            atlas
                .insert(
                    key.into(),
                    vec![base; GRID * GRID],
                    vec![valid; GRID * GRID],
                    origin,
                    z,
                    side,
                )
                .unwrap();
        }
        atlas
            .set_active(vec!["parent".into(), "fine".into(), "hole".into()])
            .unwrap();
        assert!(atlas.fallback.is_empty());
        assert_eq!(atlas.lookup.len(), 3);
        assert_eq!(atlas.active_levels, 0b000_0011);
        assert_eq!(
            atlas.sample_mercator(x + 1. / 512., z + 1. / 512.),
            Some(f64::from(2e-5f32))
        );
        assert_eq!(
            atlas.sample_mercator(x + 1. / 256., z + 1. / 512.),
            Some(f64::from(2e-5f32))
        );
        assert_eq!(
            atlas.sample_mercator(x + 3. / 512., z + 1. / 512.),
            Some(f64::from(1e-5f32))
        );
        atlas.remove("parent");
        assert_eq!(atlas.active_levels, 0b000_0010);
        assert_eq!(atlas.sample_mercator(x + 3. / 512., z + 1. / 512.), None);
    }
    #[test]
    fn inactive_ownership_preserves_sampling_generation_and_boundary_probes_are_unique() {
        assert_eq!(tile_neighbors(110.5), ([110, 110], 1));
        assert_eq!(tile_neighbors(110.), ([110, 109], 2));
        assert_eq!(tile_neighbors(0.), ([0, 0], 1));
        let mut atlas = GroundAtlas::new();
        let (x, z, side) = (110. / 128., 50. / 128., 1. / 128.);
        atlas
            .insert(
                "active".into(),
                vec![1e-5; GRID * GRID],
                vec![1; GRID * GRID],
                x,
                z,
                side,
            )
            .unwrap();
        atlas.set_active(vec!["active".into()]).unwrap();
        let generation = atlas.generation();
        let lookup = atlas.lookup.clone();
        assert_eq!(atlas.active_levels, 1);
        atlas
            .insert(
                "inactive".into(),
                vec![2e-5; GRID * GRID],
                vec![1; GRID * GRID],
                x,
                z,
                side / 2.,
            )
            .unwrap();
        atlas.remove("overview:unrelated");
        atlas.remove("inactive");
        assert_eq!(atlas.generation(), generation);
        assert_eq!(atlas.lookup, lookup);
        assert_eq!(atlas.active_levels, 1);
        assert_eq!(
            atlas.sample_mercator(x + side / 4., z + side / 4.),
            Some(f64::from(1e-5f32))
        );
        atlas
            .insert(
                "active".into(),
                vec![3e-5; GRID * GRID],
                vec![1; GRID * GRID],
                x,
                z,
                side,
            )
            .unwrap();
        assert_ne!(atlas.generation(), generation);
        assert_eq!(
            atlas.sample_mercator(x + side / 4., z + side / 4.),
            Some(f64::from(3e-5f32))
        );
    }
    #[test]
    fn two_latitude_offsets_remain_within_five_mm_and_nodata_only_omits_affected_subset() {
        for lat in [32.05f64, 33.5, 35.18, 37.5665, 39.05] {
            let y = crate::korea_runtime::mercator_from_lng_lat(127., lat).unwrap()[1];
            let old =
                1. / (CIRCUMFERENCE * (std::f64::consts::PI * (1. - 2. * y)).sinh().atan().cos());
            assert!(((meter_scale(y) - old) * 5000. / old).abs() < 0.000_001);
        }
        let mut atlas = GroundAtlas::new();
        let side = 1. / 8192.;
        let step = side / 128.;
        let x = 6980. / 8192.;
        let z = 3176. / 8192.;
        let ground = 3e-5f32;
        for (key, origin, valid) in [("ground", x, 1), ("missing", x + side, 0)] {
            atlas
                .insert(
                    key.into(),
                    vec![ground; GRID * GRID],
                    vec![valid; GRID * GRID],
                    origin,
                    z,
                    side,
                )
                .unwrap();
        }
        atlas
            .set_active(vec!["ground".into(), "missing".into()])
            .unwrap();
        let template = GpuInstanceV2 {
            bounds: [0.; 4],
            floor: [0.; 4],
            roof: [1e-6; 4],
            color: [255; 4],
            source_slot: 1,
        };
        let bounds = [
            [step * 4., step * 4., step * 5., step * 5.],
            [side - step / 2., step * 4., side + step / 2., step * 5.],
            [step * 8., step * 8., step * 9., step * 9.],
        ];
        let records = bounds
            .into_iter()
            .enumerate()
            .map(|(i, b)| GpuInstanceV2 {
                bounds: b.map(|v| v as f32),
                source_slot: i as u32 + 1,
                ..template
            })
            .collect();
        let owner = CpuInstancesV2::from_instances(records);
        let mins = vec![0., 5., 10.];
        let roofs = vec![25., 30., 35.];
        let anchored = atlas
            .anchor_selected(&owner, vec![2, 1, 0], mins.clone(), roofs.clone(), x, z)
            .unwrap();
        assert_eq!(
            anchored
                .instances()
                .iter()
                .map(|r| r.source_slot)
                .collect::<Vec<_>>(),
            vec![3, 1]
        );
        for record in anchored.instances() {
            let original = &owner.instances()[record.source_slot as usize - 1];
            assert_eq!(record.bounds, original.bounds);
            for corner in 0..4 {
                let y = z + f64::from(original.bounds[if corner % 2 == 0 { 1 } else { 3 }]);
                let old_scale = 1.
                    / (CIRCUMFERENCE * (std::f64::consts::PI * (1. - 2. * y)).sinh().atan().cos());
                let i = record.source_slot as usize - 1;
                assert!(
                    ((f64::from(record.floor[corner]) - f64::from(ground)) / old_scale - mins[i])
                        .abs()
                        < 0.005
                );
                assert!(
                    ((f64::from(record.roof[corner]) - f64::from(ground)) / old_scale - roofs[i])
                        .abs()
                        < 0.005
                );
            }
        }
        let subset = atlas
            .anchor_selected(&owner, vec![1, 2], mins, roofs, x, z)
            .unwrap();
        assert_eq!(subset.count(), 1);
        assert_eq!(subset.instances()[0].source_slot, 3);
    }
    fn tile(atlas: &mut GroundAtlas, key: &str, side: f64, base: f32) {
        let values = (0..GRID * GRID)
            .map(|i| base + (i % GRID) as f32 * 1e-9 + (i / GRID) as f32 * 2e-9)
            .collect();
        atlas
            .insert(key.into(), values, vec![1; GRID * GRID], 0.85, 0.39, side)
            .unwrap();
    }
    #[test]
    fn visible_lod_triangle_is_sampled_and_missing_ground_is_not_zero() {
        let mut atlas = GroundAtlas::new();
        tile(&mut atlas, "parent", 1. / 128., 1e-5);
        tile(&mut atlas, "child", 1. / 256., 2e-5);
        assert_eq!(atlas.sample_mercator(0.85, 0.39), None);
        atlas.set_active(vec!["parent".into()]).unwrap();
        let old = atlas.sample_mercator(0.85, 0.39).unwrap();
        let generation = atlas.generation();
        assert!(!atlas.set_active(vec!["parent".into()]).unwrap());
        assert_eq!(atlas.generation(), generation);
        atlas
            .set_active(vec!["parent".into(), "child".into()])
            .unwrap();
        assert!(atlas.sample_mercator(0.85, 0.39).unwrap() > old);
        let side = 1. / 256.;
        let x = 0.85 + side / 128. * 0.75;
        let z = 0.39 + side / 128. * 0.75;
        let expected = f64::from(2e-5f32) + 0.75 * 1e-9 + 0.75 * 2e-9;
        assert!((atlas.sample_mercator(x, z).unwrap() - expected).abs() < 2e-12);
        atlas.remove("child");
        assert!(atlas.sample_mercator(0.85, 0.39).unwrap() < 2e-5);
        assert_eq!(atlas.sample_mercator(0., 0.), None);
        assert!(atlas.set_active(vec!["missing".into()]).is_err());
    }
    #[test]
    fn building_corners_follow_new_active_terrain_with_less_than_five_mm_error() {
        let mut atlas = GroundAtlas::new();
        tile(&mut atlas, "ground", 1. / 8192., 3e-5);
        atlas.set_active(vec!["ground".into()]).unwrap();
        let original = GpuInstanceV2 {
            bounds: [1e-6, 1e-6, 2e-6, 2e-6],
            floor: [0.; 4],
            roof: [1e-6; 4],
            color: [255; 4],
            source_slot: 1,
        };
        let owner = CpuInstancesV2::from_instances(vec![original]);
        let anchored = atlas
            .anchor_selected(&owner, vec![0], vec![0.], vec![25.], 0.85, 0.39)
            .unwrap();
        for (i, (x, z)) in [
            (1e-6f32, 1e-6f32),
            (1e-6f32, 2e-6f32),
            (2e-6f32, 1e-6f32),
            (2e-6f32, 2e-6f32),
        ]
        .into_iter()
        .enumerate()
        {
            let z = 0.39 + f64::from(z);
            let ground = atlas.sample_mercator(0.85 + f64::from(x), z).unwrap();
            assert!(
                (f64::from(anchored.instances()[0].floor[i]) - ground).abs() / meter_scale(z)
                    < 0.005
            );
            assert!(
                ((f64::from(anchored.instances()[0].roof[i]) - ground) / meter_scale(z) - 25.)
                    .abs()
                    < 0.005
            );
        }
        assert!(
            atlas
                .anchor_selected(&owner, vec![0, 0], vec![0.], vec![25.], 0.85, 0.39)
                .is_err()
        );
        atlas.set_active(vec![]).unwrap();
        assert_eq!(
            atlas
                .anchor_selected(&owner, vec![0], vec![0.], vec![25.], 0.85, 0.39)
                .unwrap()
                .count(),
            0
        );
    }
    #[test]
    fn invalid_ground_dimensions_and_nodata_triangles_are_rejected() {
        let mut atlas = GroundAtlas::new();
        assert!(
            atlas
                .insert("bad".into(), vec![0.], vec![1], 0.85, 0.39, 1. / 8192.)
                .is_err()
        );
        atlas
            .insert(
                "nodata".into(),
                vec![0.; GRID * GRID],
                vec![0; GRID * GRID],
                0.85,
                0.39,
                1. / 8192.,
            )
            .unwrap();
        atlas.set_active(vec!["nodata".into()]).unwrap();
        assert_eq!(atlas.sample_ground(126., 37.), None);
        assert_eq!(atlas.sample_mercator(0.85, 0.39), None);
    }
}

//! Original polygon ownership. Bounds are for admission only, never geometry.
//! Each feature's roof is a prefix of its complete, indexed extrusion.
use crate::{CpuMesh, GroundAtlas, korea_ground::meter_scale, vertex::GpuVertex};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feature {
    id: u32,
    #[serde(default)]
    min_height: f64,
    vertex_range: [usize; 2],
    index_range: [usize; 2],
    roof_index_count: usize,
}
#[derive(Deserialize)]
struct Metadata {
    buildings: Vec<Feature>,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct FootprintMesh {
    vertices: Vec<GpuVertex>,
    indices: Vec<u32>,
    features: Vec<Feature>,
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl FootprintMesh {
    pub fn from_packed(
        bytes: Vec<u8>,
        indices: Vec<u32>,
        metadata: &str,
        max_bytes: usize,
    ) -> Result<Self, String> {
        let metadata: Metadata = serde_json::from_str(metadata).map_err(|e| e.to_string())?;
        if metadata.buildings.is_empty() || metadata.buildings.len() > 1023 {
            return Err("Invalid footprint feature count".into());
        }
        let size = bytes.len();
        if size == 0
            || !size.is_multiple_of(28)
            || indices.is_empty()
            || !indices.len().is_multiple_of(3)
            || size
                .checked_add(indices.len().saturating_mul(4))
                .is_none_or(|n| n > max_bytes)
            || indices.iter().any(|i| *i as usize >= size / 28)
        {
            return Err("Invalid bounded indexed footprint geometry".into());
        }
        let mut vertices = Vec::with_capacity(size / 28);
        for raw in bytes.chunks_exact(28) {
            let value = |i: usize| f32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap());
            let position: [f32; 3] = std::array::from_fn(value);
            let color: [f32; 3] = std::array::from_fn(|i| value(i + 3));
            let id = u32::from_le_bytes(raw[24..28].try_into().unwrap());
            if position.iter().any(|v| !v.is_finite())
                || color
                    .iter()
                    .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
                || id == 0
                || id >= 1024
            {
                return Err("Invalid footprint vertex attributes".into());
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
                feature_id: id as f32,
            });
        }
        let (mut vertex_end, mut index_end) = (0, 0);
        let mut seen = BTreeSet::new();
        for f in &metadata.buildings {
            let [first, count] = f.vertex_range;
            let [start, work] = f.index_range;
            if !seen.insert(f.id)
                || !f.min_height.is_finite()
                || f.min_height < 0.
                || first != vertex_end
                || start != index_end
                || count < 3
                || work < 3
                || !work.is_multiple_of(3)
                || f.roof_index_count < 3
                || !f.roof_index_count.is_multiple_of(3)
                || f.roof_index_count > work
                || first.checked_add(count).is_none_or(|n| n > vertices.len())
                || start.checked_add(work).is_none_or(|n| n > indices.len())
            {
                return Err("Invalid complete footprint ranges".into());
            }
            vertex_end = first + count;
            index_end = start + work;
            if vertices[first..vertex_end]
                .iter()
                .any(|v| v.feature_id != f.id as f32)
                || indices[start..index_end]
                    .iter()
                    .any(|i| (*i as usize) < first || *i as usize >= vertex_end)
            {
                return Err("Footprint ranges cross canonical features".into());
            }
        }
        if vertex_end != vertices.len() || index_end != indices.len() {
            return Err("Footprint ranges do not cover geometry".into());
        }
        Ok(Self {
            vertices,
            indices,
            features: metadata.buildings,
        })
    }
    pub fn cpu_bytes(&self) -> usize {
        self.vertices.capacity() * 28
            + self.indices.capacity() * 4
            + self.features.capacity() * std::mem::size_of::<Feature>()
            + std::mem::size_of::<Self>()
    }
    pub fn byte_length(&self) -> usize {
        self.vertices.len() * 28 + self.indices.len() * 4
    }
    pub fn count(&self) -> usize {
        self.features.len()
    }
}
impl FootprintMesh {
    pub(crate) fn anchor(
        &self,
        atlas: Option<&GroundAtlas>,
        admitted: Vec<u32>,
        roof_only: Vec<u8>,
        origin: [f64; 2],
    ) -> Result<CpuMesh, String> {
        if admitted.len() != roof_only.len()
            || admitted.len() > self.features.len()
            || origin.iter().any(|v| !v.is_finite())
            || roof_only.iter().any(|v| *v > 1)
        {
            return Err("Invalid footprint admission".into());
        }
        let mut seen = BTreeSet::new();
        let mut vertex_capacity = 0usize;
        let mut index_capacity = 0usize;
        for (candidate, roof) in admitted.iter().zip(&roof_only) {
            let f = self
                .features
                .get(*candidate as usize)
                .ok_or("Footprint admission index outside catalog")?;
            if !seen.insert(*candidate) {
                return Err("Duplicate footprint admission".into());
            }
            // Roof indices address the existing roof vertex prefix. Reserving
            // every unused wall vertex here kept roof CPU caches nearly as
            // large as full extrusion caches despite their smaller GPU mesh.
            vertex_capacity += if *roof == 1 {
                self.indices[f.index_range[0]..f.index_range[0] + f.roof_index_count]
                    .iter()
                    .copied()
                    .max()
                    .unwrap() as usize
                    + 1
                    - f.vertex_range[0]
            } else {
                f.vertex_range[1]
            };
            index_capacity += if *roof == 1 {
                f.roof_index_count
            } else {
                f.index_range[1]
            };
        }
        let mut vertices = Vec::with_capacity(vertex_capacity);
        let mut indices = Vec::with_capacity(index_capacity);
        let mut ids = Vec::new();
        for (candidate, roof) in admitted.into_iter().zip(roof_only) {
            let f = self
                .features
                .get(candidate as usize)
                .ok_or("Footprint admission index outside catalog")?;
            let [first, count] = f.vertex_range;
            let source = &self.vertices[first..first + count];
            let mut anchored = Vec::new();
            let positioned = if let Some(atlas) = atlas {
                // Reuse samples at shared roof, base and wall positions.
                let mut samples = HashMap::new();
                anchored.reserve_exact(count);
                for original in source {
                    let [x, y, z] = original.position;
                    let key = (x.to_bits(), z.to_bits());
                    let ground = *samples.entry(key).or_insert_with(|| {
                        atlas.sample_mercator(origin[0] + f64::from(x), origin[1] + f64::from(z))
                    });
                    let Some(ground) = ground else { break };
                    let mut vertex = *original;
                    vertex.position[1] = (ground + f64::from(y)) as f32;
                    if !vertex.position[1].is_finite() {
                        return Err("Anchored footprint exceeds Float32".into());
                    }
                    anchored.push(vertex);
                }
                // A feature is atomic, including multipart shells and courtyard.
                if anchored.len() != count {
                    continue;
                }
                &anchored[..]
            } else {
                source
            };
            let work = if roof == 1 {
                f.roof_index_count
            } else {
                f.index_range[1]
            };
            let mut remap = vec![u32::MAX; count];
            for source in &self.indices[f.index_range[0]..f.index_range[0] + work] {
                let local = *source as usize - first;
                if remap[local] == u32::MAX {
                    remap[local] =
                        u32::try_from(vertices.len()).map_err(|_| "Footprint index overflow")?;
                    let mut vertex = positioned[local];
                    if atlas.is_none() && f.min_height > 0. {
                        // The source stores heights above terrain. Remove the
                        // floor offset from roof and walls by the same amount.
                        let scale = meter_scale(origin[1] + f64::from(vertex.position[2]));
                        let floor = (f.min_height * scale) as f32;
                        let above_floor = vertex.position[1] - floor;
                        // Rounded XZ and Y can reconstruct the base a few ULPs apart.
                        vertex.position[1] = if above_floor <= floor * (2. * f32::EPSILON) {
                            0.
                        } else {
                            above_floor
                        };
                    }
                    vertices.push(vertex);
                }
                indices.push(remap[local]);
            }
            ids.push(f.id);
        }
        CpuMesh::from_vertices(vertices, indices, &ids, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> FootprintMesh {
        let points = [
            [1e-6f32, 2e-6, 1e-6],
            [1e-6, 2e-6, 2e-6],
            [2e-6, 2e-6, 2e-6],
            [2e-6, 2e-6, 1e-6],
            [1e-6, 0., 1e-6],
            [1e-6, 0., 2e-6],
            [2e-6, 0., 2e-6],
            [2e-6, 0., 1e-6],
        ];
        let bytes = points
            .iter()
            .flat_map(|p| {
                p.iter()
                    .copied()
                    .chain([1., 0.5, 0.])
                    .flat_map(f32::to_le_bytes)
                    .chain(7u32.to_le_bytes())
            })
            .collect();
        let indices = vec![
            0, 1, 2, 0, 2, 3, 0, 4, 5, 0, 5, 1, 1, 5, 6, 1, 6, 2, 2, 6, 7, 2, 7, 3, 3, 7, 4, 3, 4,
            0,
        ];
        FootprintMesh::from_packed(bytes,indices,r#"{"buildings":[{"id":7,"vertexRange":[0,8],"indexRange":[0,30],"roofIndexCount":6}]}"#,4096).unwrap()
    }
    fn ground(height: f32) -> GroundAtlas {
        let mut atlas = GroundAtlas::new();
        atlas
            .insert(
                "terrain".into(),
                vec![height; 129 * 129],
                vec![1; 129 * 129],
                0.85,
                0.39,
                1. / 8192.,
            )
            .unwrap();
        atlas.set_active(vec!["terrain".into()]).unwrap();
        atlas
    }
    #[test]
    fn roof_and_full_share_original_positions_and_ground_changes_never_accumulate() {
        let original = fixture();
        let a = ground(3e-5);
        let full = a
            .anchor_footprints(&original, vec![0], vec![0], 0.85, 0.39)
            .unwrap();
        let roof = a
            .anchor_footprints(&original, vec![0], vec![1], 0.85, 0.39)
            .unwrap();
        assert_eq!(full.index_count(), 30);
        assert_eq!(roof.index_count(), 6);
        assert_eq!(full.feature_ids(), [7]);
        assert_eq!(roof.feature_ids(), [7]);
        assert!(roof.cpu_bytes() < full.cpu_bytes());
        for v in roof.vertices() {
            assert!(full.vertices().iter().any(|a| a.position == v.position));
        }
        let b = ground(5e-5);
        let newer = b
            .anchor_footprints(&original, vec![0], vec![0], 0.85, 0.39)
            .unwrap();
        for (old, new) in full.vertices().iter().zip(newer.vertices()) {
            assert_eq!(
                [old.position[0], old.position[2]],
                [new.position[0], new.position[2]]
            );
            assert!(
                (f64::from(new.position[1]) - f64::from(old.position[1]) - f64::from(5e-5f32)
                    + f64::from(3e-5f32))
                .abs()
                    < 1e-11
            );
        }
        let again = a
            .anchor_footprints(&original, vec![0], vec![0], 0.85, 0.39)
            .unwrap();
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(full.vertices()),
            bytemuck::cast_slice::<_, u8>(again.vertices())
        );
    }
    #[test]
    fn missing_foundation_is_atomic_and_admission_is_validated() {
        let original = fixture();
        let mut atlas = ground(3e-5);
        atlas.set_active(vec![]).unwrap();
        let omitted = atlas
            .anchor_footprints(&original, vec![0], vec![0], 0.85, 0.39)
            .unwrap();
        assert_eq!(omitted.vertex_count(), 0);
        assert!(
            atlas
                .anchor_footprints(&original, vec![0, 0], vec![0, 0], 0.85, 0.39)
                .is_err()
        );
        assert!(
            atlas
                .anchor_footprints(&original, vec![1], vec![0], 0.85, 0.39)
                .is_err()
        );
        assert!(
            atlas
                .anchor_footprints(&original, vec![0], vec![2], 0.85, 0.39)
                .is_err()
        );
        assert!(
            atlas
                .anchor_footprints(&original, vec![0], vec![], 0.85, 0.39)
                .is_err()
        );
    }
    #[test]
    fn complete_feature_ranges_cannot_cross_or_leave_unowned_geometry() {
        let original = fixture();
        let bytes = original
            .vertices
            .iter()
            .flat_map(|v| {
                v.position
                    .into_iter()
                    .chain([1., 0.5, 0.])
                    .flat_map(f32::to_le_bytes)
                    .chain(7u32.to_le_bytes())
            })
            .collect::<Vec<_>>();
        for record in [
            r#"{"id":7,"vertexRange":[0,7],"indexRange":[0,30],"roofIndexCount":6}"#,
            r#"{"id":7,"vertexRange":[0,8],"indexRange":[0,27],"roofIndexCount":6}"#,
            r#"{"id":7,"vertexRange":[0,8],"indexRange":[0,30],"roofIndexCount":5}"#,
        ] {
            assert!(
                FootprintMesh::from_packed(
                    bytes.clone(),
                    original.indices.clone(),
                    &format!("{{\"buildings\":[{record}]}}"),
                    4096
                )
                .is_err()
            );
        }
    }
}

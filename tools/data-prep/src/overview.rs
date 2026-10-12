//! Distant building boxes retain source heights and the active terrain LOD.
use crate::common::*;
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::Path,
};

const INSTANCE_BYTES: usize = 48;
const CELL_METERS: f64 = 4000.;
const MAX_VARIANT_BYTES: usize = 8 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 16 * 1024 * 1024;
const LODS: [(&str, usize); 3] = [("coarse", 4), ("medium", 2), ("fine", 1)];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Instance {
    bounds: [f32; 4],
    ground_corners: [f32; 4],
    heights: [f32; 2],
    rgba: [u8; 4],
    source_tile_id: u32,
}

impl Instance {
    fn bytes(self) -> [u8; INSTANCE_BYTES] {
        let mut out = [0; INSTANCE_BYTES];
        for (index, value) in self
            .bounds
            .into_iter()
            .chain(self.ground_corners)
            .chain(self.heights)
            .enumerate()
        {
            out[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        out[40..44].copy_from_slice(&self.rgba);
        out[44..48].copy_from_slice(&self.source_tile_id.to_le_bytes());
        out
    }
}

#[derive(Debug)]
struct Building {
    bounds: [f32; 4],
    heights: [f32; 2],
    rgba: [u8; 4],
    source_tile_id: u32,
}

fn number(value: &Value, field: &str) -> Result<f64> {
    value[field]
        .as_f64()
        .filter(|v| v.is_finite())
        .with_context(|| format!("Missing or non-finite {field}"))
}

fn bounds(value: &Value) -> Result<[f32; 4]> {
    let raw = value["bounds"].as_array().context("Missing bounds")?;
    ensure!(raw.len() == 4, "Expected four bounds");
    let mut bounds = [0.; 4];
    for (index, value) in raw.iter().enumerate() {
        bounds[index] = value.as_f64().context("Invalid bounds")? as f32;
    }
    ensure!(
        bounds.iter().all(|v| v.is_finite()) && bounds[0] < bounds[2] && bounds[1] < bounds[3],
        "Degenerate or non-finite bounds"
    );
    Ok(bounds)
}

fn building(value: &Value, source_tile_id: u32) -> Result<Building> {
    ensure!(source_tile_id > 0, "Source tile IDs start at one");
    let ground = number(value, "groundElevation")?;
    let base = number(value, "baseHeight")?;
    let roof = number(value, "renderHeight")?;
    let minimum = base - ground;
    ensure!(
        minimum >= 0. && roof > minimum,
        "Invalid relative building heights"
    );
    let unknown = value["source"] == "unknown";
    ensure!(
        !unknown || (roof - 1.5).abs() < 1e-9,
        "Unknown heights must retain the 1.5 m display marker"
    );
    let heights = [minimum as f32, roof as f32];
    ensure!(heights.iter().all(|v| v.is_finite()), "Height overflow");
    Ok(Building {
        bounds: bounds(value)?,
        heights,
        rgba: if unknown {
            [184, 196, 201, 255]
        } else {
            [224, 230, 232, 255]
        },
        source_tile_id,
    })
}

/// Subsample the same grid nodes and diagonal used by terrain_mesh.
fn sample_lod(grid: &Grid, x: f64, z: f64, stride: usize) -> Result<f32> {
    ensure!(
        stride > 0
            && (grid.size - 1).is_multiple_of(stride)
            && x.is_finite()
            && z.is_finite()
            && x.abs() <= grid.extent
            && z.abs() <= grid.extent,
        "Invalid terrain LOD sample"
    );
    let cells = (grid.size - 1) / stride;
    ensure!(cells > 0, "Terrain LOD has no cells");
    let col = (x + grid.extent) / (grid.step * stride as f64);
    let row = (z + grid.extent) / (grid.step * stride as f64);
    let a = (col.floor() as usize).min(cells - 1);
    let b = (row.floor() as usize).min(cells - 1);
    let fx = col - a as f64;
    let fz = row - b as f64;
    let at = |r: usize, c: usize| grid.values[r * stride * grid.size + c * stride] as f64;
    let [nw, sw, ne, se] = [at(b, a), at(b + 1, a), at(b, a + 1), at(b + 1, a + 1)];
    Ok(if fx + fz <= 1. {
        nw + (ne - nw) * fx + (sw - nw) * fz
    } else {
        se + (sw - se) * (1. - fx) + (ne - se) * (1. - fz)
    } as f32)
}

fn instance(building: &Building, grid: &Grid, stride: usize) -> Result<Instance> {
    let [west, north, east, south] = building.bounds.map(f64::from);
    Ok(Instance {
        bounds: building.bounds,
        ground_corners: [
            sample_lod(grid, west, north, stride)?,
            sample_lod(grid, west, south, stride)?,
            sample_lod(grid, east, north, stride)?,
            sample_lod(grid, east, south, stride)?,
        ],
        heights: building.heights,
        rgba: building.rgba,
        source_tile_id: building.source_tile_id,
    })
}

pub fn generate(out: &Path) -> Result<()> {
    let source_bytes = fs::read(out.join("buildings-catalog.json"))?;
    let source: Value = serde_json::from_slice(&source_bytes)?;
    let grid = Grid::load(out, true)?;
    let grid_bytes = fs::read(out.join("ground-grid.bin"))?;
    let grid_meta_bytes = fs::read(out.join("ground-grid.json"))?;
    let grid_sha = sha(&grid_bytes);
    let grid_meta_sha = sha(&grid_meta_bytes);
    ensure!(
        source["origin"] == grid.projection.origin()
            && source["groundGridSha256"] == grid_sha
            && source["groundGridMetadataSha256"] == grid_meta_sha,
        "Building catalogue and terrain provenance differ"
    );
    let source_tiles = source["tiles"].as_array().context("Missing source tiles")?;
    let terrain = read_json(out.join("terrain-catalog.json"))?;
    ensure!(
        terrain["origin"] == source["origin"],
        "Wrong terrain origin"
    );
    let mut occupied_gpu_ids = HashSet::new();
    for catalog in [&source, &terrain] {
        for tile in catalog["tiles"].as_array().context("Missing tiles")? {
            if let Some(id) = tile["gpuId"].as_u64() {
                occupied_gpu_ids.insert(id);
            }
        }
    }
    let mut unique = HashSet::new();
    let mut cells: BTreeMap<(i32, i32), Vec<Building>> = BTreeMap::new();
    let mut source_mapping = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (index, tile) in source_tiles.iter().enumerate() {
        let id = u32::try_from(index + 1)?;
        let url = tile["metadataUrl"]
            .as_str()
            .context("Missing metadata URL")?;
        let local = url.strip_prefix("data/").context("Metadata outside data")?;
        ensure!(
            Path::new(local)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Invalid metadata path"
        );
        let compressed = fs::read(out.join(local))?;
        ensure!(
            tile["metadataCompressedByteLength"] == compressed.len()
                && tile["metadataCompressedSha256"] == sha(&compressed),
            "Metadata compressed integrity mismatch"
        );
        let mut metadata = Vec::new();
        GzDecoder::new(compressed.as_slice())
            .take(MAX_METADATA_BYTES + 1)
            .read_to_end(&mut metadata)?;
        ensure!(
            metadata.len() as u64 <= MAX_METADATA_BYTES
                && tile["metadataByteLength"] == metadata.len()
                && tile["metadataSha256"] == sha(&metadata),
            "Metadata integrity mismatch"
        );
        let document: Value = serde_json::from_slice(&metadata)?;
        ensure!(
            document["origin"] == source["origin"] && document["key"] == tile["key"],
            "Wrong source tile metadata"
        );
        let records = document["buildings"]
            .as_array()
            .context("Missing buildings")?;
        ensure!(
            tile["buildingCount"] == records.len(),
            "Source tile count mismatch"
        );
        source_mapping.push(json!({"id":id,"key":tile["key"],"bounds":tile["bounds"]}));
        for value in records {
            let global_id = value["globalId"].as_str().context("Missing globalId")?;
            ensure!(
                unique.insert(global_id.to_owned()),
                "Duplicate globalId: {global_id}"
            );
            let b = building(value, id)?;
            *counts
                .entry(value["source"].as_str().context("Missing source")?.into())
                .or_default() += 1;
            let [west, north, east, south] = b.bounds.map(f64::from);
            let cell = (
                (((west + east) / 2.) / CELL_METERS).floor() as i32,
                (((north + south) / 2.) / CELL_METERS).floor() as i32,
            );
            cells.entry(cell).or_default().push(b);
        }
    }
    ensure!(
        source["totalBuildings"] == unique.len()
            && unique
                .len()
                .checked_mul(INSTANCE_BYTES)
                .context("Instance size overflow")?
                <= MAX_VARIANT_BYTES,
        "Unexpected building count or overview budget exceeded"
    );
    let mut tiles = Vec::new();
    let mut totals = json!({});
    for (index, ((x, z), buildings)) in cells.iter().enumerate() {
        let key = format!("x{x}-z{z}");
        let gpu_id = 20000 + index as u64;
        ensure!(
            !occupied_gpu_ids.contains(&gpu_id),
            "Overview GPU ID collision"
        );
        let mut union = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for building in buildings {
            union[0] = union[0].min(building.bounds[0]);
            union[1] = union[1].min(building.bounds[1]);
            union[2] = union[2].max(building.bounds[2]);
            union[3] = union[3].max(building.bounds[3]);
        }
        let mut tile = json!({"key":key,"gpuId":gpu_id,"bounds":union,"instanceCount":buildings.len(),"lods":{}});
        for (lod, stride) in LODS {
            let mut raw = Vec::with_capacity(buildings.len() * INSTANCE_BYTES);
            for building in buildings {
                raw.extend(instance(building, &grid, stride)?.bytes());
            }
            let compressed = gzip(&raw, 9)?;
            let filename = format!("{key}-{lod}.bin.gz");
            write(out.join("overview").join(&filename), &compressed)?;
            tile["lods"][lod] = json!({"url":format!("data/overview/{filename}"),"byteLength":raw.len(),"compressedByteLength":compressed.len(),"instanceCount":buildings.len(),"step":grid.step*stride as f64,"sha256":sha(&compressed),"uncompressedSha256":sha(&raw)});
        }
        tiles.push(tile);
    }
    for (lod, stride) in LODS {
        totals[lod] = json!({"instanceCount":unique.len(),"byteLength":unique.len()*INSTANCE_BYTES,"compressedByteLength":tiles.iter().map(|t|t["lods"][lod]["compressedByteLength"].as_u64().unwrap()).sum::<u64>(),"step":grid.step*stride as f64});
    }
    let catalog = json!({
        "version":"beta_2", "formatVersion":1, "instanceStride":INSTANCE_BYTES,
        "format":"Little-endian: bounds f32[4], groundCorners f32[4] (NW,SW,NE,SE), heights f32[2] (minHeight,renderHeight), RGBA u8[4], sourceTileId u32. X east, Y up, Z south.",
        "origin":source["origin"], "snapshot":source["snapshot"], "totalBuildings":unique.len(), "instanceCount":unique.len(), "counts":counts,
        "cellSizeMeters":CELL_METERS, "maxVariantByteLength":MAX_VARIANT_BYTES,
        "source":source["source"], "sourceUrl":source["sourceUrl"], "license":source["license"],
        "sourceCatalogSha256":sha(&source_bytes), "groundGridSha256":grid_sha, "groundGridMetadataSha256":grid_meta_sha,
        "heightPolicy":source["heightPolicy"],
        "groundPolicy":"Each box corner uses the same subsampled ground-grid triangle as its terrain LOD: coarse 120 m, medium 60 m, fine 30 m; diagonal NW-SW-NE / NE-SW-SE. Bottom=corner ground+source minHeight; roof=corner ground+source renderHeight. Estimated ground, not surveyed DTM.",
        "approximationPolicy":"Distant axis-aligned footprint boxes approximate source bounds. Rotation, courtyards and separated polygon parts are not preserved. Original relative height values are preserved; unknown heights remain 1.5 m display markers. Long edges may cross terrain cells between sampled corners.",
        "sourceTilePolicy":"sourceTileId is the one-based index in the exact source building catalogue order; sourceTiles records that mapping for detail suppression.",
        "generator":"wgpu-map-data Rust / seoul-overview", "lods":totals, "sourceTiles":source_mapping, "tiles":tiles
    });
    write_json(out.join("overview-catalog.json"), &catalog)?;
    println!(
        "{} buildings, {} overview chunks, {} bytes per LOD",
        unique.len(),
        tiles.len(),
        unique.len() * INSTANCE_BYTES
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Grid {
        let mut values = vec![0.; 9 * 9];
        values[8 * 9 + 8] = 16.;
        values[4 * 9 + 4] = 8.;
        Grid {
            size: 9,
            step: 30.,
            extent: 120.,
            values,
            projection: Projection::seoul(),
        }
    }

    #[test]
    fn wire_contract_and_relative_heights_remain_exact() {
        assert_eq!(std::mem::size_of::<Instance>(), INSTANCE_BYTES);
        let b = building(&json!({"bounds":[-10.,-20.,30.,40.],"groundElevation":12.,"baseHeight":15.,"renderHeight":25.,"source":"OSM height"}), 777).unwrap();
        let i = instance(&b, &grid(), 1).unwrap();
        let bytes = i.bytes();
        assert_eq!(f32::from_le_bytes(bytes[32..36].try_into().unwrap()), 3.);
        assert_eq!(f32::from_le_bytes(bytes[36..40].try_into().unwrap()), 25.);
        assert_eq!(&bytes[40..44], &[224, 230, 232, 255]);
        assert_eq!(u32::from_le_bytes(bytes[44..48].try_into().unwrap()), 777);
    }

    #[test]
    fn lod_corner_samples_use_subsampled_triangle_not_bilinear() {
        let g = grid();
        // Coarse cell NW/SW/NE are zero and SE is eight: lower triangle stays zero.
        assert_eq!(sample_lod(&g, -90., -90., 4).unwrap(), 0.);
        assert_eq!(sample_lod(&g, -30., -30., 4).unwrap(), 4.);
        assert_eq!(sample_lod(&g, 120., 120., 4).unwrap(), 16.);
        assert_eq!(sample_lod(&g, 0., 0., 2).unwrap(), 8.);
        assert_eq!(
            sample_lod(&g, -15., -15., 1).unwrap(),
            g.sample(-15., -15., true).unwrap() as f32
        );
        assert!(sample_lod(&g, 121., 0., 1).is_err());
        assert!(sample_lod(&g, 0., 0., 3).is_err());
    }

    #[test]
    fn unknown_marker_and_invalid_inputs_have_explicit_contracts() {
        let value = json!({"bounds":[0.,0.,2.,2.],"groundElevation":5.,"baseHeight":5.,"renderHeight":1.5,"source":"unknown"});
        assert_eq!(building(&value, 1).unwrap().heights, [0., 1.5]);
        assert!(building(&value, 0).is_err());
        let mut invalid = value.clone();
        invalid["renderHeight"] = json!(10.);
        assert!(building(&invalid, 1).is_err());
        invalid = value.clone();
        invalid["bounds"] = json!([0., 0., 0., 2.]);
        assert!(building(&invalid, 1).is_err());
        invalid = value;
        invalid["baseHeight"] = json!(4.);
        assert!(building(&invalid, 1).is_err());
    }
}

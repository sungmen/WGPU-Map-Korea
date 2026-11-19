//! Preserve the existing public Seoul metro approximation in bounded V2 chunks.
use crate::common::*;
use anyhow::{Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};
const MAX_CHUNK: usize = 4 * 1024 * 1024 / 84 * 84;
fn save(out: &Path, index: usize, raw: &[u8], bounds: [f64; 4], origin: [f64; 3]) -> Result<Value> {
    let url = format!("subway/seoul-{index}.bin.gz");
    let compressed = gzip(raw, 6)?;
    write(out.join(&url), &compressed)?;
    let cpu = raw.len() * 2;
    let transient = raw.len() * 4 + compressed.len() * 2;
    Ok(
        json!({"key":format!("subway:{index}"),"origin":origin,"bounds":bounds,"mesh":{"url":url,"byteLength":raw.len(),"compressedByteLength":compressed.len(),"sha256":sha(&compressed),"uncompressedSha256":sha(raw)},"vertexStride":28,"vertexCount":raw.len()/28,"cpuBytes":cpu,"gpuBytes":raw.len(),"transientBytes":transient,"work":raw.len()/28}),
    )
}
pub fn generate(out: &Path) -> Result<Vec<Value>> {
    generate_source(out, &seoul_subway_source())
}
fn seoul_subway_source() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/seoul-subway")
}
fn generate_source(out: &Path, folder: &Path) -> Result<Vec<Value>> {
    let source = folder.join("subway.bin.gz");
    if !source.is_file() {
        return Ok(vec![]);
    }
    let metadata = read_json(folder.join("subway.json"))?;
    let projection = Projection::seoul();
    ensure!(
        metadata["origin"] == projection.origin(),
        "Legacy subway projection changed"
    );
    let origin = [projection.ox, 0., projection.oz];
    let mut reader = GzDecoder::new(fs::File::open(source)?);
    let mut triangle = [0u8; 120];
    let mut wire = Vec::with_capacity(MAX_CHUNK);
    let mut resources = Vec::new();
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut vertices = 0u64;
    loop {
        let n = reader.read(&mut triangle[..1])?;
        if n == 0 {
            break;
        }
        reader.read_exact(&mut triangle[1..])?;
        if wire.len() + 84 > MAX_CHUNK {
            resources.push(save(out, resources.len(), &wire, bounds, origin)?);
            wire.clear();
            bounds = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
        }
        for vertex in triangle.chunks_exact(40) {
            let coordinate: [f64; 3] = std::array::from_fn(|i| {
                f32::from_le_bytes(vertex[i * 4..i * 4 + 4].try_into().unwrap()) as f64
                    * projection.scale
            });
            ensure!(
                coordinate.iter().all(|v| v.is_finite()),
                "Non-finite legacy subway coordinates"
            );
            bounds[0] = bounds[0].min(origin[0] + coordinate[0]);
            bounds[1] = bounds[1].min(origin[2] + coordinate[2]);
            bounds[2] = bounds[2].max(origin[0] + coordinate[0]);
            bounds[3] = bounds[3].max(origin[2] + coordinate[2]);
            for value in coordinate {
                wire.extend((value as f32).to_le_bytes());
            }
            wire.extend(&vertex[24..36]);
            wire.extend(0u32.to_le_bytes());
            vertices += 1;
        }
    }
    if !wire.is_empty() {
        resources.push(save(out, resources.len(), &wire, bounds, origin)?);
    }
    ensure!(
        metadata["vertexCount"].as_u64() == Some(vertices),
        "Legacy subway vertex count changed"
    );
    write_json(
        out.join("subway/seoul-stations.json"),
        &json!({"scope":"Seoul metro existing beta_2 approximation","origin":origin,"stations":metadata["stations"],"policy":"Existing estimated rail elevations and projected route geometry are retained; this is not surveyed 3D tunnel alignment."}),
    )?;
    Ok(resources)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserved_seoul_subway_is_triangle_aligned_and_bounded() {
        let folder = seoul_subway_source();
        assert!(folder.join("subway.bin.gz").is_file());
        let out = std::env::temp_dir().join(format!("wgpu-korea-subway-{}", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        let resources = generate_source(&out, &folder).unwrap();
        assert_eq!(
            resources
                .iter()
                .map(|r| r["vertexCount"].as_u64().unwrap())
                .sum::<u64>(),
            293904
        );
        assert!(
            resources.iter().all(
                |r| r["mesh"]["byteLength"].as_u64().unwrap() <= MAX_CHUNK as u64
                    && r["mesh"]["byteLength"].as_u64().unwrap().is_multiple_of(84)
            )
        );
        fs::remove_dir_all(out).unwrap();
    }
}

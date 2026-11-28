//! Convert explicitly supplied local Seoul metro meshes into bounded V2 chunks.
use crate::common::*;
use anyhow::{Context, Result, ensure};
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
pub struct Source {
    mesh: fs::File,
    metadata: Value,
}

impl Source {
    pub fn open(folder: &Path) -> Result<Self> {
        let mesh_path = folder.join("subway.bin.gz");
        let metadata_path = folder.join("subway.json");
        let mesh = fs::File::open(&mesh_path)
            .with_context(|| format!("Open local subway mesh: {}", mesh_path.display()))?;
        let metadata = read_json(&metadata_path)
            .with_context(|| format!("Read local subway metadata: {}", metadata_path.display()))?;
        ensure!(
            metadata["origin"] == Projection::seoul().origin(),
            "Legacy subway projection changed"
        );
        ensure!(
            metadata["vertexCount"]
                .as_u64()
                .is_some_and(|count| count > 0 && count.is_multiple_of(3)),
            "Invalid legacy subway vertex count"
        );
        Ok(Self { mesh, metadata })
    }
}

pub fn require_clean_output(out: &Path) -> Result<()> {
    ensure!(
        !out.join("subway").try_exists()?,
        "Output contains previous subway files; use a separate output directory for a subway-free dataset"
    );
    Ok(())
}

pub fn write_layer(out: &Path, source: Option<Source>, manifest: &mut Value) -> Result<()> {
    if let Some(source) = source {
        manifest["subway"] = json!(generate_source(out, source)?);
        manifest["subwayStationsUrl"] = json!("subway/seoul-stations.json");
    } else {
        manifest["subway"] = json!([]);
    }
    Ok(())
}

fn generate_source(out: &Path, Source { mesh, metadata }: Source) -> Result<Vec<Value>> {
    let projection = Projection::seoul();
    let origin = [projection.ox, 0., projection.oz];
    let mut reader = GzDecoder::new(mesh);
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
    fn subway_manifest_and_chunking_work_with_synthetic_data() {
        let temporary =
            std::env::temp_dir().join(format!("wgpu-korea-subway-{}", std::process::id()));
        let folder = temporary.join("source");
        let out = temporary.join("out");
        let mut manifest = json!({});
        require_clean_output(&out).unwrap();
        write_layer(&out, None, &mut manifest).unwrap();
        assert_eq!(manifest, json!({"subway":[]}));
        assert!(!out.exists());
        assert!(Source::open(&folder).is_err());

        let triangle: Vec<_> = [[0., -5., 0.], [10., -5., 0.], [0., -5., 10.]]
            .into_iter()
            .flat_map(|p| float_bytes(&[p[0], p[1], p[2], 0., 0., 0., 1., 0.5, 0.25, 0.]))
            .collect();
        let triangles = MAX_CHUNK / 84 + 1;
        let stations = json!([{"name":"Test station","line":1}]);
        write(
            folder.join("subway.bin.gz"),
            gzip(&triangle.repeat(triangles), 1).unwrap(),
        )
        .unwrap();
        write_json(
            folder.join("subway.json"),
            &json!({"origin":Projection::seoul().origin(),"vertexCount":triangles * 3,"stations":stations}),
        )
        .unwrap();
        write_layer(&out, Some(Source::open(&folder).unwrap()), &mut manifest).unwrap();
        assert_eq!(manifest["subwayStationsUrl"], "subway/seoul-stations.json");
        let resources = manifest["subway"].as_array().unwrap();
        assert_eq!(
            resources
                .iter()
                .map(|r| r["vertexCount"].as_u64().unwrap())
                .sum::<u64>(),
            (triangles * 3) as u64
        );
        assert_eq!(
            resources
                .iter()
                .map(|r| r["mesh"]["byteLength"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [MAX_CHUNK as u64, 84]
        );
        assert_eq!(
            read_json(out.join("subway/seoul-stations.json")).unwrap()["stations"],
            stations
        );
        assert!(require_clean_output(&out).is_err());
        fs::remove_dir_all(temporary).unwrap();
    }
}

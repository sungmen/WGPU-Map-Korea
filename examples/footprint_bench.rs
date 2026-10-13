//! Real-data native CPU anchor timings; not browser frame rate or GPU timings.
//! Args: decoded vertices.bin indices.bin metadata.json (transport stays JS).
use korea_3d_wgpu_map::{FootprintMesh, GroundAtlas};
use std::{fs, hint::black_box, time::Instant};
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args.len(), 3, "vertices indices metadata paths required");
    let vertices = fs::read(&args[0]).unwrap();
    let raw_indices = fs::read(&args[1]).unwrap();
    let indices = raw_indices
        .chunks_exact(4)
        .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
        .collect::<Vec<_>>();
    let soup_bytes = indices.len() * 28;
    let text = fs::read_to_string(&args[2]).unwrap();
    let metadata: serde_json::Value = serde_json::from_str(&text).unwrap();
    let owner = FootprintMesh::from_packed(vertices, indices, &text, 4 * 1024 * 1024).unwrap();
    let origin = [
        metadata["origin"][0].as_f64().unwrap(),
        metadata["origin"][2].as_f64().unwrap(),
    ];
    let tile_origin = origin.map(|p| (p * 128.).floor() / 128.);
    let mut atlas = GroundAtlas::new();
    // A reproducible active surface, sampled by the production atlas. This
    // isolates anchor/picker cost; original building coordinates are real data.
    for x in 0..2 {
        for z in 0..2 {
            let key = format!("ground-{x}-{z}");
            atlas
                .insert(
                    key,
                    vec![1e-5; 129 * 129],
                    vec![1; 129 * 129],
                    tile_origin[0] + x as f64 / 128.,
                    tile_origin[1] + z as f64 / 128.,
                    1. / 128.,
                )
                .unwrap();
        }
    }
    atlas
        .set_active(vec![
            "ground-0-0".into(),
            "ground-0-1".into(),
            "ground-1-0".into(),
            "ground-1-1".into(),
        ])
        .unwrap();
    let selected = (0..owner.count() as u32).collect::<Vec<_>>();
    for roof in [0, 1] {
        let modes = vec![roof; owner.count()];
        let mut samples = Vec::new();
        let mut bytes = 0;
        let mut cpu = 0;
        let mut work = 0;
        for iteration in 0..7 {
            let started = Instant::now();
            let mesh = atlas
                .anchor_footprints(
                    &owner,
                    selected.clone(),
                    modes.clone(),
                    origin[0],
                    origin[1],
                )
                .unwrap();
            let elapsed = started.elapsed().as_secs_f64() * 1000.;
            assert_eq!(
                mesh.feature_ids().len(),
                owner.count(),
                "benchmark admits every complete source feature"
            );
            bytes = mesh.byte_length();
            cpu = mesh.cpu_bytes();
            work = mesh.index_count();
            black_box(&mesh);
            if iteration >= 2 {
                samples.push(elapsed);
            }
        }
        println!(
            "{}",
            serde_json::json!({"lod":if roof==1{"roof"}else{"full"},"features":owner.count(),"meanMs":samples.iter().sum::<f64>()/samples.len() as f64,"samplesMs":samples,"gpuGeometryBytes":bytes,"sourceCpuBytes":owner.cpu_bytes(),"anchoredCpuBytes":cpu,"indexWork":work,"equivalentTriangleSoupBytes":soup_bytes})
        );
    }
}

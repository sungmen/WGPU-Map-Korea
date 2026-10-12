//! Reproducible native CPU anchor benchmark, not browser FPS or GPU time.
//! Run: cargo run --release --example korea_ground_bench
//!
//! This uses 50,000 parsed 56-byte instances, sixteen active z7 terrain tiles,
//! two warmups and five measured samples. Input clones and API validation are
//! included; fixture creation and independent reference verification are not.
//! The reference checks the original triangle basis and sinh/atan/cos latitude
//! conversion. It does not time an approximation of the previous implementation.
//!
//! The original and optimized implementations were separately timed using this
//! same fixture/protocol in an isolated native opt-level=3 harness: 38.173 ms
//! versus 6.264 ms on 2026-10-13. This example reports current timings only and
//! uses this package's release profile, so those historical values are not a
//! timing assertion or directly comparable to its opt-level="s" output.

use korea_3d_wgpu_map::{
    CpuInstancesV2, GroundAtlas,
    instances::{GpuInstanceV2, V2_STRIDE},
};
use std::{hint::black_box, time::Instant};

const COUNT: usize = 50_000;
const GRID: usize = 129;
const SIDE: f64 = 1. / 128.;
const ORIGIN: [f64; 2] = [109. / 128., 49. / 128.];
const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
const CIRCUMFERENCE: f64 = 2. * std::f64::consts::PI * 6_371_008.8;

fn original_meter_scale(y: f64) -> f64 {
    let latitude = (std::f64::consts::PI * (1. - 2. * y)).sinh().atan();
    1. / (CIRCUMFERENCE * latitude.cos())
}

// Every fixture tile has this same lattice. Independent triangle interpolation
// checks NW/SW/NE and NE/SW/SE against the actual f32 values stored in the atlas.
fn reference_ground(values: &[f32], x: f64, z: f64) -> f64 {
    let c = (x * 128. - 109.) * 128.;
    let r = (z * 128. - 49.) * 128.;
    assert!((0. ..=128.).contains(&c) && (0. ..=128.).contains(&r));
    let a = (c.floor() as usize).min(127);
    let b = (r.floor() as usize).min(127);
    let fx = c - a as f64;
    let fz = r - b as f64;
    let nw = b * GRID + a;
    let sw = nw + GRID;
    let ne = nw + 1;
    let se = sw + 1;
    if fx + fz <= 1. {
        f64::from(values[nw]) * (1. - fx - fz)
            + f64::from(values[sw]) * fz
            + f64::from(values[ne]) * fx
    } else {
        f64::from(values[ne]) * (1. - fz)
            + f64::from(values[sw]) * (1. - fx)
            + f64::from(values[se]) * (fx + fz - 1.)
    }
}

fn verify(owner: &CpuInstancesV2, anchored: &CpuInstancesV2, values: &[f32]) -> f64 {
    assert_eq!(anchored.count(), COUNT);
    let mut maximum_error_m: f64 = 0.;
    for (source, output) in owner.instances().iter().zip(anchored.instances()) {
        assert_eq!(source.bounds, output.bounds);
        assert_eq!(source.color, output.color);
        assert_eq!(source.source_slot, output.source_slot);
        let [w, n, e, s] = source.bounds;
        for (corner, (x, z)) in [(w, n), (w, s), (e, n), (e, s)].into_iter().enumerate() {
            let x = ORIGIN[0] + f64::from(x);
            let z = ORIGIN[1] + f64::from(z);
            let ground = reference_ground(values, x, z);
            let scale = original_meter_scale(z);
            for (actual, metres) in [(output.floor[corner], 5.), (output.roof[corner], 25.)] {
                let error_m = (f64::from(actual) - ground - metres * scale).abs() / scale;
                assert!(error_m < 0.005, "surface offset error {error_m} metres");
                maximum_error_m = maximum_error_m.max(error_m);
            }
        }
    }
    maximum_error_m
}

fn main() {
    let dx = (SIDE / 260.) as f32;
    let dz = (SIDE / 210.) as f32;
    let records = (0..COUNT)
        .map(|i| {
            let c = (i % 250) as f32;
            let r = (i / 250) as f32;
            GpuInstanceV2 {
                bounds: [c * dx, r * dz, (c + 0.4) * dx, (r + 0.4) * dz],
                floor: [0.; 4],
                roof: [1e-6; 4],
                color: [255; 4],
                source_slot: (i % 1023 + 1) as u32,
            }
        })
        .collect::<Vec<_>>();
    let source_bytes = COUNT * V2_STRIDE;
    let owner = CpuInstancesV2::new(
        bytemuck::cast_slice(&records).to_vec(),
        source_bytes,
        COUNT,
        MAX_SOURCE_BYTES,
    )
    .expect("valid bounded instance fixture");
    let values = (0..GRID * GRID)
        .map(|i| 1e-5f32 + (i % GRID) as f32 * 1e-9 + (i / GRID) as f32 * 2e-9)
        .collect::<Vec<_>>();
    let mut atlas = GroundAtlas::new();
    let mut keys = Vec::new();
    for x in 109..113 {
        for z in 49..53 {
            let key = format!("terrain:7/{x}/{z}");
            atlas
                .insert(
                    key.clone(),
                    values.clone(),
                    vec![1; GRID * GRID],
                    f64::from(x) / 128.,
                    f64::from(z) / 128.,
                    SIDE,
                )
                .expect("valid aligned ground fixture");
            keys.push(key);
        }
    }
    atlas.set_active(keys).expect("all terrain owners exist");
    let indices = (0..COUNT as u32).collect::<Vec<_>>();
    let min = vec![5.; COUNT];
    let roof = vec![25.; COUNT];
    let mut samples_ms = Vec::with_capacity(5);
    let mut maximum_error_m: f64 = 0.;
    for run in 0..7 {
        let start = Instant::now();
        let anchored = atlas
            .anchor_selected(
                &owner,
                indices.clone(),
                min.clone(),
                roof.clone(),
                ORIGIN[0],
                ORIGIN[1],
            )
            .expect("all four building corners have valid ground");
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
        if run >= 2 {
            samples_ms.push(elapsed_ms);
        }
        maximum_error_m = maximum_error_m.max(verify(&owner, &anchored, &values));
        black_box(anchored);
    }
    let average = samples_ms.iter().sum::<f64>() / samples_ms.len() as f64;
    println!("Native CPU anchoring only; not browser FPS or GPU time.");
    println!("{COUNT} actual 56-byte instances, {source_bytes} source bytes (4 MiB cap).");
    println!("16 active z7 tiles, 129x129 grids; 2 warmups + 5 measured samples.");
    println!("Current release profile samples (ms): {samples_ms:?}; average {average:.3} ms.");
    println!(
        "Every bound, colour and source slot matched; maximum physical error {maximum_error_m:.6} m (< 0.005 m)."
    );
}

//! Indexed terrain derived from the validated Mercator grid.
pub(crate) const GRID: usize = 129;
const CIRCUMFERENCE: f64 = 2.0 * std::f64::consts::PI * 6371008.8;

pub(crate) fn meter_scale(y: f64) -> f64 {
    let latitude = (std::f64::consts::PI * (1. - 2. * y)).sinh().atan();
    1. / (CIRCUMFERENCE * latitude.cos())
}

pub(crate) fn packed_vertex(out: &mut Vec<u8>, p: [f32; 3], color: [f32; 3], id: u32) {
    for value in p.into_iter().chain(color) {
        out.extend(value.to_le_bytes());
    }
    out.extend(id.to_le_bytes());
}

pub(crate) fn terrain_mesh(
    values: &[f32],
    valid: &[u8],
    origin_z: f64,
    side: f64,
) -> (Vec<u8>, Vec<u32>) {
    let mut vertices = Vec::with_capacity((GRID * GRID + GRID * 8) * 28);
    let mut indices = Vec::with_capacity(128 * 128 * 6 + 128 * 4 * 6);
    for r in 0..GRID {
        for c in 0..GRID {
            let y = values[r * GRID + c];
            let physical = y as f64 / meter_scale(origin_z + r as f64 / 128. * side);
            let t = (physical / 1800.).clamp(0., 1.) as f32;
            packed_vertex(
                &mut vertices,
                [
                    (c as f64 / 128. * side) as f32,
                    y,
                    (r as f64 / 128. * side) as f32,
                ],
                [0.30 + 0.28 * t, 0.49 + 0.10 * t, 0.34 + 0.15 * t],
                0,
            );
        }
    }
    for r in 0..128 {
        for c in 0..128 {
            let nw = (r * GRID + c) as u32;
            let sw = nw + GRID as u32;
            let ne = nw + 1;
            let se = sw + 1;
            for tri in [[nw, sw, ne], [ne, sw, se]] {
                if tri.iter().all(|i| valid[*i as usize] != 0) {
                    indices.extend(tri);
                }
            }
        }
    }
    // Skirts only close rendered edges. Ground samplers above ignore skirt Y.
    let skirt_meters = (side / meter_scale(origin_z) / 128. * 2.).max(60.);
    for edge in 0..4 {
        for i in 0..128 {
            let (a, b) = match edge {
                0 => (i, i + 1),
                1 => (i * GRID + 128, (i + 1) * GRID + 128),
                2 => (128 * GRID + i, 128 * GRID + i + 1),
                _ => (i * GRID, (i + 1) * GRID),
            };
            if valid[a] == 0 || valid[b] == 0 {
                continue;
            }
            let start = (vertices.len() / 28) as u32;
            for index in [a, b] {
                let c = index % GRID;
                let r = index / GRID;
                let world_y = origin_z + r as f64 / 128. * side;
                packed_vertex(
                    &mut vertices,
                    [
                        (c as f64 / 128. * side) as f32,
                        values[index] - (skirt_meters * meter_scale(world_y)) as f32,
                        (r as f64 / 128. * side) as f32,
                    ],
                    [0.28, 0.40, 0.29],
                    0,
                );
            }
            indices.extend([a as u32, b as u32, start, start, b as u32, start + 1]);
        }
    }
    (vertices, indices)
}

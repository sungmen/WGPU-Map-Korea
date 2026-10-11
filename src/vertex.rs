//! Shared CPU/GPU layout. Positions and feature IDs remain exact Float32.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuVertex {
    pub position: [f32; 3],
    pub normal: [i16; 4],
    pub color: [u8; 4],
    pub feature_id: f32,
}
pub const STRIDE: usize = std::mem::size_of::<GpuVertex>();
const _: () = assert!(STRIDE == 28);

/// Input/download contract remains ten floats per vertex and complete triangles.
/// Reject unsupported ranges rather than silently clipping corrupted source data.
pub fn pack(values: &[f32]) -> Result<Vec<GpuVertex>, String> {
    if values.is_empty() || !values.len().is_multiple_of(30) {
        return Err("Mesh must contain complete triangles".into());
    }
    let mut result = Vec::with_capacity(values.len() / 10);
    for v in values.chunks_exact(10) {
        if v.iter().any(|x| !x.is_finite()) {
            return Err("Non-finite mesh value".into());
        }
        if v[3..6].iter().any(|x| !(-1. ..=1.).contains(x))
            || v[6..9].iter().any(|x| !(0. ..=1.).contains(x))
        {
            return Err("Mesh normal or color outside packed range".into());
        }
        result.push(GpuVertex {
            position: [v[0], v[1], v[2]],
            normal: [
                (v[3] * 32767.).round() as i16,
                (v[4] * 32767.).round() as i16,
                (v[5] * 32767.).round() as i16,
                0,
            ],
            color: [
                (v[6] * 255.).round() as u8,
                (v[7] * 255.).round() as u8,
                (v[8] * 255.).round() as u8,
                255,
            ],
            feature_id: v[9],
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_and_quantization_preserve_geometry_and_ids() {
        assert_eq!(STRIDE, 28);
        assert_eq!(std::mem::offset_of!(GpuVertex, normal), 12);
        assert_eq!(std::mem::offset_of!(GpuVertex, color), 20);
        assert_eq!(std::mem::offset_of!(GpuVertex, feature_id), 24);
        let v = [
            123456.75, -23.25, -987.125, -1., 0.713, 0.003, 0., 0.431, 1., 1023.,
        ];
        let packed = pack(&v.repeat(3)).unwrap();
        assert_eq!(bytemuck::cast_slice::<_, u8>(&packed).len(), 84);
        for p in packed {
            assert_eq!(p.position, v[..3]);
            assert_eq!(p.feature_id.to_bits(), v[9].to_bits());
            for i in 0..3 {
                assert!((p.normal[i] as f32 / 32767. - v[i + 3]).abs() <= 1. / 65534. + 1e-7);
                assert!((p.color[i] as f32 / 255. - v[i + 6]).abs() <= 1. / 510. + 1e-7);
            }
        }
    }
    #[test]
    fn corrupted_attributes_are_rejected() {
        let mut v = [0., 0., 0., 0., 1., 0., 1., 1., 1., -3.].repeat(3);
        assert!(pack(&v[..29]).is_err());
        for (offset, bad) in [
            (0, f32::NAN),
            (3, -1.01),
            (4, 1.01),
            (6, -0.01),
            (8, 1.01),
            (9, f32::INFINITY),
        ] {
            let before = v[offset];
            v[offset] = bad;
            assert!(pack(&v).is_err());
            v[offset] = before;
        }
        assert!(pack(&v).is_ok());
    }
}

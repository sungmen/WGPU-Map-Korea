//! CPU-side dirty tracking for the shared camera and per-layer settings.
pub const CAMERA_BYTES: u64 = 64;
pub const LAYER_SETTINGS_BYTES: u64 = 16;

/// Compose a normalized-Mercator tile origin before narrowing to Float32.
/// Local geometry axes X/Y/Z map to Mercator X/altitude/Y. The map SDK uses
/// OpenGL clip depth; WebGPU requires [0,W]. All cancellation stays in Float64.
pub fn tile_camera(matrix: &[f64], origin: [f64; 2]) -> Result<[f32; 16], String> {
    if matrix.len() != 16
        || matrix.iter().any(|v| !v.is_finite())
        || origin
            .iter()
            .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
    {
        return Err("Invalid national map camera or tile origin".into());
    }
    let mut values = [0f64; 16];
    for row in 0..4 {
        values[row] = matrix[row];
        values[4 + row] = matrix[8 + row];
        values[8 + row] = matrix[4 + row];
        values[12 + row] = matrix[row] * origin[0] + matrix[4 + row] * origin[1] + matrix[12 + row];
    }
    for col in 0..4 {
        values[col * 4 + 2] = (values[col * 4 + 2] + values[col * 4 + 3]) * 0.5;
    }
    let values = values.map(|v| v as f32);
    if values.iter().any(|v| !v.is_finite()) {
        return Err("National camera exceeds Float32 range".into());
    }
    Ok(values)
}

/// Picking may only use the camera and resource actually submitted/presented.
#[derive(Default)]
pub struct PresentedTransform {
    presented: Option<(u64, u64, [f32; 16])>,
}
impl PresentedTransform {
    pub fn clear(&mut self) {
        self.presented = None;
    }
    pub fn present(&mut self, generation: u64, resource: u64, matrix: [f32; 16]) {
        self.presented = Some((generation, resource, matrix));
    }
    pub fn matrix(&self, generation: u64, resource: u64) -> Option<[f32; 16]> {
        self.presented
            .filter(|(g, r, _)| *g == generation && *r == resource)
            .map(|(_, _, m)| m)
    }
}

/// A new GPU buffer starts unwritten. Equal values do not submit another write.
#[derive(Default)]
pub struct UniformCache<const N: usize> {
    last: Option<[f32; N]>,
}
impl<const N: usize> UniformCache<N> {
    pub fn changed(&mut self, values: [f32; N]) -> Option<[f32; N]> {
        if self.last == Some(values) {
            return None;
        }
        self.last = Some(values);
        Some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn writes(
        camera: &mut UniformCache<16>,
        layers: &mut [UniformCache<4>],
        matrix: [f32; 16],
        settings: &[[f32; 4]],
    ) -> u64 {
        let mut bytes = u64::from(camera.changed(matrix).is_some()) * CAMERA_BYTES;
        for (layer, values) in layers.iter_mut().zip(settings) {
            bytes += u64::from(layer.changed(*values).is_some()) * LAYER_SETTINGS_BYTES;
        }
        bytes
    }
    #[test]
    fn camera_moves_write_once_and_layer_changes_write_only_settings() {
        let mut camera = UniformCache::default();
        let mut layers = [UniformCache::default(), UniformCache::default()];
        let mut matrix = [0.; 16];
        matrix[15] = 1.;
        let mut settings = [[0.18, 0., 0., 0.], [0.92, 0., 1., 0.]];
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 96);
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 0);
        matrix[12] = 0.5;
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 64);
        settings[0][0] = 0.; // Hidden terrain remains a depth occluder.
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 16);
        settings[0][3] = 1.; // Slope palette affects this layer only.
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 16);
        settings[1][0] = 0.5;
        matrix[13] = 0.5;
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 80);
        assert_eq!(writes(&mut camera, &mut layers, matrix, &settings), 0);
    }
    #[test]
    fn new_layer_and_recreated_device_begin_unwritten() {
        let mut camera = UniformCache::default();
        let matrix = [1.; 16];
        let settings = [0.92, 0., 1., 0.];
        assert!(camera.changed(matrix).is_some());
        assert!(camera.changed(matrix).is_none());
        let mut restored_layer = UniformCache::default();
        assert!(restored_layer.changed(settings).is_some());
        assert!(restored_layer.changed(settings).is_none());
        let mut restored_camera = UniformCache::default();
        assert!(restored_camera.changed(matrix).is_some());
    }
    #[test]
    fn national_tile_origin_retains_zoom19_precision_and_axis_depth_mapping() {
        let origin = [0.8527166666666667, 0.3878543210123456];
        let scale = 512. * 2f64.powi(19);
        let mut sdk = [0f64; 16];
        sdk[0] = scale;
        sdk[5] = scale;
        sdk[10] = 2.;
        sdk[15] = 1.;
        sdk[12] = -scale * origin[0] + 0.123456789;
        sdk[13] = -scale * origin[1] - 0.234567891;
        let local = tile_camera(&sdk, origin).unwrap();
        assert!((local[12] as f64 - 0.123456789).abs() < 1e-6);
        assert!((local[13] as f64 + 0.234567891).abs() < 1e-6);
        assert_eq!(local[9], scale as f32);
        assert_eq!(local[6], 1.);
        assert_eq!(local[14], 0.5);
        assert!(tile_camera(&[f64::MAX; 16], origin).is_err());
        assert!(tile_camera(&sdk, [f64::NAN, 0.]).is_err());
    }
    #[test]
    fn upload_before_present_does_not_pick_with_previous_camera() {
        let mut presented = PresentedTransform::default();
        let camera = [1.; 16];
        assert!(presented.matrix(1, 10).is_none());
        presented.present(1, 10, camera);
        assert_eq!(presented.matrix(1, 10), Some(camera));
        assert!(presented.matrix(2, 10).is_none());
        assert!(presented.matrix(1, 11).is_none());
        // Failed/acquired-late frames never call present, preserving old camera.
        assert_eq!(presented.matrix(1, 10), Some(camera));
        presented.present(2, 10, [2.; 16]);
        assert_eq!(presented.matrix(2, 10), Some([2.; 16]));
    }
}

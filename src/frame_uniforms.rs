//! CPU-side dirty tracking for the shared camera and per-layer settings.
pub const CAMERA_BYTES: u64 = 64;
pub const LAYER_SETTINGS_BYTES: u64 = 16;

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
}

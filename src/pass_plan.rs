//! Borrowed depth-group iteration and the attachment policy used by the renderer.
//! Input layers must be sorted by depth group; no per-frame Vec is allocated.

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn submits_layer(visible: bool, opacity: f32, occluder: bool) -> bool {
    occluder || (visible && opacity > 0.0)
}

pub struct ScenePass<'a, T> {
    pub layers: &'a [T],
    pub group: u32,
    pub first: bool,
    pub last: bool,
}

pub struct ScenePasses<'a, T, Group, Drawable> {
    layers: &'a [T],
    group: Group,
    drawable: Drawable,
    start: usize,
    last_drawable: Option<usize>,
    first: bool,
}
pub fn scene_passes<T, Group, Drawable>(
    layers: &[T],
    group: Group,
    drawable: Drawable,
) -> ScenePasses<'_, T, Group, Drawable>
where
    Group: Fn(&T) -> u32,
    Drawable: Fn(&T) -> bool,
{
    ScenePasses {
        layers,
        group,
        last_drawable: layers.iter().rposition(&drawable),
        drawable,
        start: 0,
        first: true,
    }
}
impl<'a, T, Group, Drawable> Iterator for ScenePasses<'a, T, Group, Drawable>
where
    Group: Fn(&T) -> u32,
    Drawable: Fn(&T) -> bool,
{
    type Item = ScenePass<'a, T>;
    fn next(&mut self) -> Option<Self::Item> {
        let last_drawable = self.last_drawable?;
        while self.start <= last_drawable {
            let start = self.start;
            let group = (self.group)(&self.layers[start]);
            let end = start
                + self.layers[start..]
                    .iter()
                    .take_while(|layer| (self.group)(layer) == group)
                    .count();
            self.start = end;
            let layers = &self.layers[start..end];
            if !layers.iter().any(&self.drawable) {
                continue;
            }
            let first = self.first;
            self.first = false;
            return Some(ScenePass {
                layers,
                group,
                first,
                last: end > last_drawable,
            });
        }
        None
    }
}

pub struct PassPolicy {
    pub color: wgpu::Operations<wgpu::Color>,
    pub depth: Option<wgpu::Operations<f32>>,
    pub resolve: bool,
}
impl PassPolicy {
    pub fn scene(sample_count: u32, first: bool, last: bool) -> Self {
        let resolve = sample_count > 1 && last;
        Self {
            color: wgpu::Operations {
                load: if first {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                },
                // The final multisample color is consumed by resolve only.
                store: if resolve {
                    wgpu::StoreOp::Discard
                } else {
                    wgpu::StoreOp::Store
                },
            },
            // Every depth group starts independently; subsequent groups never
            // load this depth and the next frame starts with another clear.
            depth: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.),
                store: wgpu::StoreOp::Discard,
            }),
            resolve,
        }
    }
    pub fn empty(sample_count: u32) -> Self {
        let mut policy = Self::scene(sample_count, true, true);
        policy.depth = None;
        policy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_layers_submit_only_if_they_occlude() {
        assert!(!submits_layer(true, 0.0, false));
        assert!(!submits_layer(false, 1.0, false));
        assert!(submits_layer(true, 0.01, false));
        assert!(submits_layer(true, 0.0, true));
        assert!(submits_layer(false, 0.0, true));
    }

    #[test]
    fn real_groups_skip_inactive_layers_and_keep_original_slices() {
        let layers = [
            (0, false),
            (2, true),
            (2, false),
            (4, false),
            (6, true),
            (8, false),
        ];
        let mut passes = scene_passes(&layers, |l| l.0, |l| l.1);
        let first = passes.next().unwrap();
        assert_eq!((first.group, first.first, first.last), (2, true, false));
        assert_eq!(first.layers.as_ptr(), layers[1..].as_ptr());
        assert_eq!(first.layers.len(), 2);
        let last = passes.next().unwrap();
        assert_eq!((last.group, last.first, last.last), (6, false, true));
        assert_eq!(last.layers, &layers[4..5]);
        assert!(passes.next().is_none());
        assert!(passes.next().is_none());
    }
    #[test]
    fn one_group_is_first_and_last_and_empty_groups_emit_nothing() {
        let layers = [(0, false), (2, true), (2, true), (4, false)];
        let mut passes = scene_passes(&layers, |l| l.0, |l| l.1);
        let pass = passes.next().unwrap();
        assert!(pass.first && pass.last);
        assert_eq!(pass.layers.len(), 2);
        assert!(passes.next().is_none());
        let empty: [(u32, bool); 0] = [];
        assert!(scene_passes(&empty, |l| l.0, |l| l.1).next().is_none());
        let hidden = [(0, false), (20, false)];
        assert!(scene_passes(&hidden, |l| l.0, |l| l.1).next().is_none());
    }
    #[test]
    fn depth_is_discarded_and_only_last_multisample_group_resolves() {
        for samples in [1, 4] {
            let first = PassPolicy::scene(samples, true, false);
            let last = PassPolicy::scene(samples, false, true);
            assert_eq!(
                first.color.load,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            );
            assert_eq!(last.color.load, wgpu::LoadOp::Load);
            assert_eq!(first.color.store, wgpu::StoreOp::Store);
            assert_eq!(
                last.color.store,
                if samples == 4 {
                    wgpu::StoreOp::Discard
                } else {
                    wgpu::StoreOp::Store
                }
            );
            assert!(!first.resolve);
            assert_eq!(last.resolve, samples == 4);
            for policy in [first, last] {
                let depth = policy.depth.unwrap();
                assert_eq!(depth.load, wgpu::LoadOp::Clear(1.));
                assert_eq!(depth.store, wgpu::StoreOp::Discard);
            }
            let empty = PassPolicy::empty(samples);
            assert_eq!(
                empty.color.load,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            );
            assert_eq!(empty.resolve, samples == 4);
            assert!(empty.depth.is_none());
        }
    }
}

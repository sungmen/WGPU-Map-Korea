//! Real Metal readback of the same depth-group iterator and pass policy as the app.
use korea_3d_wgpu_map::gpu_pipeline::pipeline;
use korea_3d_wgpu_map::pass_plan::{PassPolicy, scene_passes};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy)]
struct Spec {
    group: u32,
    depth: f32,
    color: [f32; 3],
    opacity: f32,
    half_width: f32,
    visible: bool,
    occluder: bool,
    in_view: bool,
    count: u32,
}
impl Spec {
    fn plane(group: u32, depth: f32, color: [f32; 3]) -> Self {
        Self {
            group,
            depth,
            color,
            opacity: 1.,
            half_width: 0.9,
            visible: true,
            occluder: false,
            in_view: true,
            count: 6,
        }
    }
}
struct Layer {
    spec: Spec,
    vertices: wgpu::Buffer,
    group: wgpu::BindGroup,
}
fn drawable(layer: &Layer) -> bool {
    (layer.spec.visible || layer.spec.occluder) && layer.spec.in_view && layer.spec.count > 0
}
fn mesh(spec: &Spec) -> Vec<f32> {
    let a = spec.half_width;
    [
        [-a, -a, spec.depth],
        [a, -a, spec.depth],
        [a, a, spec.depth],
        [-a, -a, spec.depth],
        [a, a, spec.depth],
        [-a, a, spec.depth],
    ]
    .into_iter()
    .flat_map(|p| {
        [
            p[0],
            p[1],
            p[2],
            0.,
            1.,
            0.,
            spec.color[0],
            spec.color[1],
            spec.color[2],
            -1.,
        ]
    })
    .collect()
}
fn render_scene(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
    specs: &[Spec],
) -> (Vec<u8>, usize) {
    let pipeline = pipeline(device, wgpu::TextureFormat::Rgba8Unorm, samples);
    let texture = |format, sample_count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let output = texture(
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let output_view = output.create_view(&Default::default());
    let color = texture(
        wgpu::TextureFormat::Rgba8Unorm,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let color_view = color.create_view(&Default::default());
    let color_view = if samples > 1 {
        &color_view
    } else {
        &output_view
    };
    let depth = texture(
        wgpu::TextureFormat::Depth24Plus,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let depth_view = depth.create_view(&Default::default());
    let camera = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[
            1f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let flags = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[0u32; 1024]),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let layers = specs
        .iter()
        .map(|spec| {
            let packed = korea_3d_wgpu_map::vertex::pack(&mesh(spec)).unwrap();
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&packed),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let settings = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&[
                    if spec.visible { spec.opacity } else { 0. },
                    1.,
                    0.,
                    0.,
                ]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: camera.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: flags.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: settings.as_entire_binding(),
                    },
                ],
            });
            Layer {
                spec: *spec,
                vertices,
                group,
            }
        })
        .collect::<Vec<_>>();
    let mut encoder = device.create_command_encoder(&Default::default());
    // Seed the previous color red so missed first/empty clears become observable.
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Previous frame seed"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target: (samples > 1).then_some(&output_view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    let mut count = 0;
    for scene in scene_passes(&layers, |layer| layer.spec.group, drawable) {
        let policy = PassPolicy::scene(samples, scene.first, scene.last);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Production scene policy"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target: policy.resolve.then_some(&output_view),
                ops: policy.color,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: policy.depth,
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        for layer in scene.layers.iter().filter(|layer| drawable(layer)) {
            assert_eq!(layer.spec.group, scene.group);
            pass.set_bind_group(0, &layer.group, &[]);
            pass.set_vertex_buffer(0, layer.vertices.slice(..));
            pass.draw(0..layer.spec.count, 0..1);
        }
        count += 1;
    }
    if count == 0 {
        let policy = PassPolicy::empty(samples);
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Production empty frame policy"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target: policy.resolve.then_some(&output_view),
                ops: policy.color,
            })],
            ..Default::default()
        });
        count += 1;
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 4096,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(16),
            },
        },
        wgpu::Extent3d {
            width: 16,
            height: 16,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            tx.send(result).unwrap();
        });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let pixels = readback.slice(..).get_mapped_range().unwrap().to_vec();
    readback.unmap();
    (pixels, count)
}
fn pixel(bytes: &[u8], x: usize, y: usize) -> &[u8] {
    &bytes[y * 256 + x * 4..y * 256 + x * 4 + 4]
}

#[test]
fn production_passes_preserve_color_and_depth_groups_and_clear_empty_frames() {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("Metal GPU required");
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        for samples in [1, 4] {
            for visible_ground in [true, false] {
                let terrain = Spec {
                    opacity: 0.18,
                    visible: visible_ground,
                    occluder: true,
                    ..Spec::plane(0, 0.2, [0., 1., 0.])
                };
                let building = Spec::plane(0, 0.8, [1., 0., 0.]);
                let no_vertices = Spec {
                    count: 0,
                    ..Spec::plane(10, 0.1, [1., 0., 0.])
                };
                let subway = Spec {
                    half_width: 0.35,
                    ..Spec::plane(20, 0.95, [0., 0., 1.])
                };
                let hidden = Spec {
                    visible: false,
                    ..Spec::plane(30, 0.1, [1., 0., 0.])
                };
                let culled = Spec {
                    in_view: false,
                    ..Spec::plane(40, 0.1, [1., 0., 0.])
                };
                let (bytes, count) = render_scene(
                    &device,
                    &queue,
                    samples,
                    &[terrain, building, no_vertices, subway, hidden, culled],
                );
                assert_eq!(count, 2, "MSAA resolves in the last real group");
                assert_eq!(
                    pixel(&bytes, 8, 8),
                    [0, 0, 255, 255],
                    "subway must have independent depth"
                );
                let edge = pixel(&bytes, 2, 8);
                assert_eq!(edge[0], 0, "building behind terrain leaked");
                if visible_ground {
                    assert!(
                        edge[1] > 40 && edge[3] > 40,
                        "prior group color was lost: {edge:?}"
                    );
                } else {
                    assert_eq!(edge, [0, 0, 0, 0], "hidden terrain must still occlude");
                }
            }
            let hidden = Spec {
                visible: false,
                ..Spec::plane(0, 0.1, [1., 0., 0.])
            };
            let subway = Spec::plane(20, 0.95, [0., 0., 1.]);
            let culled = Spec {
                in_view: false,
                ..Spec::plane(30, 0.1, [1., 0., 0.])
            };
            let (bytes, count) = render_scene(&device, &queue, samples, &[hidden, subway, culled]);
            assert_eq!(count, 1, "inactive first/last groups must not add passes");
            assert_eq!(pixel(&bytes, 8, 8), [0, 0, 255, 255]);
            for specs in [&[][..], &[hidden, culled][..]] {
                let (bytes, count) = render_scene(&device, &queue, samples, specs);
                assert_eq!(count, 1, "empty frame uses one transparent clear/resolve");
                for y in 0..16 {
                    for x in 0..16 {
                        assert_eq!(pixel(&bytes, x, y), [0, 0, 0, 0]);
                    }
                }
            }
        }
        device.destroy();
    });
}

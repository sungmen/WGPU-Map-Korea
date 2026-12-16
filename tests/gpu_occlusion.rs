//! Real Metal GPU regression: production pipeline and WGSL, read back pixels.
use korea_3d_wgpu_map::gpu_pipeline::pipeline;
use korea_3d_wgpu_map::pass_plan::{PassPolicy, scene_passes};
use wgpu::util::DeviceExt;
fn geometry(depth: f32, color: [f32; 3]) -> Vec<f32> {
    [
        [-0.9, -0.9, depth],
        [0.9, -0.9, depth],
        [0.9, 0.9, depth],
        [-0.9, -0.9, depth],
        [0.9, 0.9, depth],
        [-0.9, 0.9, depth],
    ]
    .into_iter()
    .flat_map(|p| {
        [
            p[0], p[1], p[2], 0., 1., 0., color[0], color[1], color[2], -1.,
        ]
    })
    .collect()
}
#[test]
fn mountains_occlude_buildings_and_camera_reverse_reveals_front_objects() {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("Metal GPU required for this regression");
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        for samples in [1, 4] {
            for (reverse, alpha) in [(false, 0.18), (false, 0.0), (true, 0.18), (true, 0.0)] {
                let pipeline = pipeline(&device, wgpu::TextureFormat::Rgba8Unorm, samples);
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
                let view = output.create_view(&Default::default());
                let msaa = texture(
                    wgpu::TextureFormat::Rgba8Unorm,
                    samples,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                );
                let msaa_view = msaa.create_view(&Default::default());
                let depth = texture(
                    wgpu::TextureFormat::Depth24Plus,
                    samples,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                );
                let depth_view = depth.create_view(&Default::default());
                let flags = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&[0u32; 1024]),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let matrix: [f32; 16] = [
                    1.,
                    0.,
                    0.,
                    0.,
                    0.,
                    1.,
                    0.,
                    0.,
                    0.,
                    0.,
                    if reverse { -1. } else { 1. },
                    0.,
                    0.,
                    0.,
                    if reverse { 1. } else { 0. },
                    1.,
                ];
                let camera = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Shared regression camera"),
                    contents: bytemuck::cast_slice(&matrix),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let mut buffers = Vec::new();
                let mut groups = Vec::new();
                for (z, color, opacity) in [(0.2, [0., 1., 0.], alpha), (0.8, [1., 0., 0.], 1.)] {
                    let mesh = korea_3d_wgpu_map::vertex::pack(&geometry(z, color)).unwrap();
                    buffers.push(
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: None,
                            contents: bytemuck::cast_slice(&mesh),
                            usage: wgpu::BufferUsages::VERTEX,
                        }),
                    );
                    let values: [f32; 4] = [opacity, 1., 0., 0.];
                    let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: bytemuck::cast_slice(&values),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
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
                                resource: uniforms.as_entire_binding(),
                            },
                        ],
                    }));
                }
                let mut encoder = device.create_command_encoder(&Default::default());
                for scene in scene_passes(&[0usize, 1], |_| 0, |_| true) {
                    let policy = PassPolicy::scene(samples, scene.first, scene.last);
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: if samples == 4 { &msaa_view } else { &view },
                            depth_slice: None,
                            resolve_target: policy.resolve.then_some(&view),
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
                    for i in scene.layers {
                        pass.set_bind_group(0, &groups[*i], &[]);
                        pass.set_vertex_buffer(0, buffers[*i].slice(..));
                        pass.draw(0..6, 0..1);
                    }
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
                    .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                rx.recv().unwrap().unwrap();
                let bytes = readback.slice(..).get_mapped_range().unwrap();
                let pixel = &bytes[8 * 256 + 8 * 4..8 * 256 + 8 * 4 + 4];
                if reverse {
                    assert!(pixel[0] > 240, "front building must appear: {pixel:?}");
                } else {
                    assert_eq!(pixel[0], 0, "building behind mountain leaked: {pixel:?}");
                    if alpha == 0. {
                        assert_eq!(pixel, [0, 0, 0, 0]);
                    } else {
                        assert!(pixel[1] > 40);
                    }
                }
                drop(bytes);
                readback.unmap();
            }
        }
        device.destroy();
    });
}

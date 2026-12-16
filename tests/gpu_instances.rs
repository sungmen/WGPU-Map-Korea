//! Production instance shader, shared bindings and terrain depth on a real GPU.
use korea_3d_wgpu_map::{
    gpu_pipeline::{layer_layout, pipeline_with_layout},
    instances::{GpuInstance, cube_vertices},
    pass_plan::PassPolicy,
};
use wgpu::util::DeviceExt;

fn terrain(depth: f32) -> Vec<korea_3d_wgpu_map::vertex::GpuVertex> {
    let values: Vec<f32> = [
        [-0.9, -0.9, depth],
        [0.9, -0.9, depth],
        [0.9, 0.9, depth],
        [-0.9, -0.9, depth],
        [0.9, 0.9, depth],
        [-0.9, 0.9, depth],
    ]
    .into_iter()
    .flat_map(|p| [p[0], p[1], p[2], 0., 1., 0., 0., 1., 0., -1.])
    .collect();
    korea_3d_wgpu_map::vertex::pack(&values).unwrap()
}

#[test]
fn overview_masks_and_mesh_instances_share_depth_across_msaa_variants() {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("Metal GPU required for instance regression");
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let layout = layer_layout(&device);
        let buffer = |label, contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let cube = buffer(
            "Shared unit cube",
            bytemuck::cast_slice(&cube_vertices()),
            wgpu::BufferUsages::VERTEX,
        );
        let terrain = buffer(
            "Mountain",
            bytemuck::cast_slice(&terrain(0.2)),
            wgpu::BufferUsages::VERTEX,
        );
        // Binding groups are created once and reused after MSAA pipelines change.
        let camera = buffer(
            "Camera",
            bytemuck::cast_slice(&[0f32; 16]),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let flags = buffer(
            "Tile enablement",
            bytemuck::cast_slice(&[0u32; 1024]),
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let settings = [
            buffer(
                "Terrain opacity",
                bytemuck::cast_slice(&[0f32; 4]),
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            buffer(
                "Instance opacity",
                bytemuck::cast_slice(&[1f32, 1., 1., 0.]),
                wgpu::BufferUsages::UNIFORM,
            ),
        ];
        let groups = settings
            .iter()
            .map(|settings| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &layout,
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
                })
            })
            .collect::<Vec<_>>();
        let building = GpuInstance {
            bounds: [-0.6, 0.7, 0.6, 0.8],
            ground: [-0.4; 4],
            heights: [0., 0.8],
            color: [255, 0, 0, 255],
            source_tile: 1,
        };
        let buildings = buffer(
            "Overview building",
            bytemuck::bytes_of(&building),
            wgpu::BufferUsages::VERTEX,
        );
        let plate_values: Vec<f32> = [
            [-0.9, 0.6, -0.9],
            [0.9, 0.6, -0.9],
            [0.9, 0.6, 0.9],
            [-0.9, 0.6, -0.9],
            [0.9, 0.6, 0.9],
            [-0.9, 0.6, 0.9],
        ]
        .into_iter()
        .flat_map(|p| [p[0], p[1], p[2], 0., 1., 0., 0., 1., 0., -1.])
        .collect();
        let plate = buffer(
            "Elevation reference plane",
            bytemuck::cast_slice(&korea_3d_wgpu_map::vertex::pack(&plate_values).unwrap()),
            wgpu::BufferUsages::VERTEX,
        );
        let slopes = [[0., 0., 0.8, 0.8], [0., 0.8, 0., 0.8]].map(|ground| {
            buffer(
                "Corner elevation building",
                bytemuck::bytes_of(&GpuInstance {
                    bounds: [-0.7, -0.7, 0.7, 0.7],
                    ground,
                    heights: [0., 0.2],
                    ..building
                }),
                wgpu::BufferUsages::VERTEX,
            )
        });
        for samples in [1, 4, 1] {
            let mesh_pipeline = pipeline_with_layout(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                samples,
                &layout,
                false,
            );
            let instances_pipeline = pipeline_with_layout(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                samples,
                &layout,
                true,
            );
            // terrain alpha zero remains a depth occluder; enablement zero clears.
            for (reverse, terrain_alpha, enabled, draw_terrain, slope) in [
                (false, 0.18, true, true, 0),
                (false, 0., true, true, 0),
                (true, 0.18, true, true, 0),
                (true, 0., true, true, 0),
                (false, 0., false, false, 0),
                (false, 0., true, false, 0),
                (false, 1., true, true, 1),
                (false, 1., true, true, 2),
            ] {
                let matrix: [f32; 16] = if slope != 0 {
                    // Top-down: X/Z are screen axes, Y determines camera depth.
                    [
                        1., 0., 0., 0., 0., 0., -0.5, 0., 0., 1., 0., 0., 0., 0., 0.75, 1.,
                    ]
                } else {
                    [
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
                    ]
                };
                queue.write_buffer(&camera, 0, bytemuck::cast_slice(&matrix));
                let mut mask = [0u32; 1024];
                mask[1] = u32::from(enabled);
                queue.write_buffer(&flags, 0, bytemuck::cast_slice(&mask));
                let terrain_settings: [f32; 4] = [terrain_alpha, 1., 0., 0.];
                queue.write_buffer(&settings[0], 0, bytemuck::cast_slice(&terrain_settings));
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
                let mut encoder = device.create_command_encoder(&Default::default());
                let policy = PassPolicy::scene(samples, true, true);
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Shared scene with two geometry formats"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: if samples == 4 {
                                &msaa_view
                            } else {
                                &output_view
                            },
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
                    if draw_terrain {
                        pass.set_pipeline(&mesh_pipeline);
                        pass.set_bind_group(0, &groups[0], &[]);
                        pass.set_vertex_buffer(
                            0,
                            if slope != 0 {
                                plate.slice(..)
                            } else {
                                terrain.slice(..)
                            },
                        );
                        pass.draw(0..6, 0..1);
                    }
                    pass.set_pipeline(&instances_pipeline);
                    pass.set_bind_group(0, &groups[1], &[]);
                    pass.set_vertex_buffer(0, cube.slice(..));
                    pass.set_vertex_buffer(
                        1,
                        if slope != 0 {
                            slopes[slope - 1].slice(..)
                        } else {
                            buildings.slice(..)
                        },
                    );
                    pass.draw(0..36, 0..1);
                    // Returning to the mesh format in the same pass must accept
                    // the same explicit bindings after the instance slot is set.
                    pass.set_pipeline(&mesh_pipeline);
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
                if slope != 0 {
                    let at = |x: usize, y: usize| &bytes[y * 256 + x * 4..y * 256 + x * 4 + 4];
                    let (low, high) = if slope == 1 {
                        (at(4, 8), at(12, 8))
                    } else {
                        (at(8, 12), at(8, 4))
                    };
                    assert_eq!(
                        low,
                        [0, 255, 0, 255],
                        "low roof must be behind the elevation plane"
                    );
                    assert_eq!(
                        high,
                        [255, 0, 0, 255],
                        "high roof must follow the correct ground corner"
                    );
                } else if !enabled {
                    assert_eq!(pixel, [0, 0, 0, 0], "disabled source tile must disappear");
                } else if reverse || !draw_terrain {
                    assert_eq!(
                        pixel,
                        [255, 0, 0, 255],
                        "front instance must preserve color without selection: {pixel:?}"
                    );
                } else {
                    assert_eq!(pixel[0], 0, "overview leaked through mountain: {pixel:?}");
                    if terrain_alpha == 0. {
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

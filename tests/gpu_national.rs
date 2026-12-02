//! V2 production shader and indexed terrain share scene depth at both MSAA sizes.
use korea_3d_wgpu_map::{
    CpuMesh,
    gpu_pipeline::{instance_v2_pipeline_with_layout, layer_layout, pipeline_with_layout},
    instances::{CpuInstancesV2, GpuInstanceV2, cube_vertices},
    pass_plan::PassPolicy,
};
use wgpu::util::DeviceExt;

#[test]
fn indexed_terrain_occludes_compacted_v2_buildings_even_with_zero_opacity() {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("Metal GPU required for national renderer regression");
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let layout = layer_layout(&device);
        let buffer = |label, contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let bytes: Vec<u8> = [
            [-0.9, -0.9, 0.2],
            [0.9, -0.9, 0.2],
            [0.9, 0.9, 0.2],
            [-0.9, 0.9, 0.2],
        ]
        .iter()
        .flat_map(|p| {
            p.iter()
                .copied()
                .chain([0., 1., 0.])
                .flat_map(f32::to_le_bytes)
                .chain(0u32.to_le_bytes())
        })
        .collect();
        let mesh = CpuMesh::from_indexed_packed(bytes, 112, 4, 136, vec![], vec![0, 1, 2, 0, 2, 3])
            .unwrap();
        let terrain = buffer(
            "Indexed surface",
            bytemuck::cast_slice(mesh.vertices()),
            wgpu::BufferUsages::VERTEX,
        );
        // Hold projected coverage/depth fixed while varying the slope passed
        // to the shader so paint and occlusion can be checked independently.
        let with_flat_normal: Vec<_> = mesh
            .vertices()
            .iter()
            .map(|vertex| {
                let mut vertex = *vertex;
                vertex.normal = [0, 32767, 0, 0];
                vertex
            })
            .collect();
        let flat_terrain = buffer(
            "Indexed surface with flat normals",
            bytemuck::cast_slice(&with_flat_normal),
            wgpu::BufferUsages::VERTEX,
        );
        let transparent_surface: Vec<_> = mesh
            .vertices()
            .iter()
            .map(|v| {
                let mut v = *v;
                v.color[3] = 0;
                v
            })
            .collect();
        let zero_paint_terrain = buffer(
            "Valid zero-metre terrain paint stays transparent with depth",
            bytemuck::cast_slice(&transparent_surface),
            wgpu::BufferUsages::VERTEX,
        );
        let indices = buffer(
            "Terrain Uint32 indices",
            bytemuck::cast_slice(mesh.indices()),
            wgpu::BufferUsages::INDEX,
        );
        let skirt_bytes: Vec<u8> = [
            [-0.9, -0.9, 0.2],
            [-0.1, -0.9, 0.2],
            [-0.1, 0.9, 0.2],
            [-0.9, 0.9, 0.2],
            [0.9, -0.9, 0.2],
            [0.9, 0.9, 0.2],
        ]
        .iter()
        .flat_map(|p| {
            p.iter()
                .copied()
                .chain([0., 1., 0.])
                .flat_map(f32::to_le_bytes)
                .chain(0u32.to_le_bytes())
        })
        .collect();
        // The two right-side triangles mix grid and appended skirt vertices.
        // Checking both proves a flat provoking-vertex flag would be wrong.
        let skirt_mesh = CpuMesh::from_indexed_surface(
            skirt_bytes,
            168,
            6,
            216,
            vec![],
            vec![0, 1, 2, 0, 2, 3, 1, 4, 2, 4, 5, 2],
            4,
            0.4,
        )
        .unwrap();
        let skirt_terrain = buffer(
            "Visible surface and depth-only skirts",
            bytemuck::cast_slice(skirt_mesh.vertices()),
            wgpu::BufferUsages::VERTEX,
        );
        let skirt_indices = buffer(
            "Mixed surface/skirt triangles",
            bytemuck::cast_slice(skirt_mesh.indices()),
            wgpu::BufferUsages::INDEX,
        );
        let cube = buffer(
            "Unit building cube",
            bytemuck::cast_slice(&cube_vertices()),
            wgpu::BufferUsages::VERTEX,
        );
        let building = GpuInstanceV2 {
            bounds: [-0.6, 0.7, 0.6, 0.8],
            floor: [-0.4; 4],
            roof: [0.4; 4],
            color: [255, 0, 0, 255],
            source_slot: 1023,
        };
        let owner = CpuInstancesV2::new(bytemuck::cast_slice(&[building; 3]).to_vec(), 168, 3, 168)
            .unwrap();
        let admitted = owner.select_indices(vec![1]).unwrap();
        assert_eq!(admitted.count() * 36, 36);
        let buildings = buffer(
            "Only admitted instances",
            bytemuck::cast_slice(admitted.instances()),
            wgpu::BufferUsages::VERTEX,
        );
        let plate = mesh
            .vertices()
            .iter()
            .map(|vertex| korea_3d_wgpu_map::vertex::GpuVertex {
                position: [vertex.position[0], 0.6, vertex.position[1]],
                ..*vertex
            })
            .collect::<Vec<_>>();
        let plate = buffer(
            "Indexed elevation reference",
            bytemuck::cast_slice(&plate),
            wgpu::BufferUsages::VERTEX,
        );
        let slopes = [[0., 0., 0.8, 0.8], [0., 0.8, 0., 0.8]].map(|floor| {
            buffer(
                "V2 latitude corner roof",
                bytemuck::bytes_of(&GpuInstanceV2 {
                    bounds: [-0.7, -0.7, 0.7, 0.7],
                    floor,
                    roof: floor.map(|v| v + 0.2),
                    ..building
                }),
                wgpu::BufferUsages::VERTEX,
            )
        });
        let camera = buffer(
            "Relative camera",
            bytemuck::cast_slice(&[0f32; 16]),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        // A zero/one-element selection array cannot hide a V2 admitted instance.
        let flags = buffer(
            "Unused legacy mask",
            bytemuck::bytes_of(&0u32),
            wgpu::BufferUsages::STORAGE,
        );
        let terrain_settings = buffer(
            "Terrain settings",
            bytemuck::cast_slice(&[0f32, 1., 0., 0.]),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let instance_settings = buffer(
            "V2 settings",
            bytemuck::cast_slice(&[1f32, 1., 0., 0.]),
            wgpu::BufferUsages::UNIFORM,
        );
        let group = |settings: &wgpu::Buffer| {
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
        };
        let terrain_group = group(&terrain_settings);
        let building_group = group(&instance_settings);
        for samples in [1, 4] {
            let mesh_pipeline = pipeline_with_layout(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                samples,
                &layout,
                false,
            );
            let building_pipeline = instance_v2_pipeline_with_layout(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                samples,
                &layout,
            );
            for (reverse, alpha, slope, skirt, surface_style, flat_normal) in [
                (false, 0f32, 0, 0, 0f32, false),
                (false, 1., 0, 0, 0., false),
                (true, 0., 0, 0, 0., false),
                (true, 1., 0, 0, 0., false),
                (false, 1., 1, 0, 0., false),
                (false, 1., 2, 0, 0., false),
                (false, 1., 0, 1, 0., false),
                (false, 1., 0, 2, 0., false),
                (false, 1., 0, 3, 0., false),
                (false, 1., 0, 0, 1., false),  // steep slope palette
                (false, 1., 0, 0, 1., true),   // flat slope palette
                (false, 1., 0, 0, 2., false),  // steep elevation hillshade
                (false, 0.78, 0, 0, 2., true), // default opacity with flat ground
                (false, 0., 0, 0, 2., true),   // elevation still writes depth at zero alpha
            ] {
                let camera_values: [f32; 16] = if slope != 0 {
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
                queue.write_buffer(&camera, 0, bytemuck::cast_slice(&camera_values));
                queue.write_buffer(
                    &terrain_settings,
                    0,
                    bytemuck::cast_slice(&[alpha, 1., 0., surface_style]),
                );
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
                let depth = texture(
                    wgpu::TextureFormat::Depth24Plus,
                    samples,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                );
                let depth_view = depth.create_view(&Default::default());
                let policy = PassPolicy::scene(samples, true, true);
                let mut encoder = device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("V2 shared terrain depth"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: if samples == 4 {
                                &color_view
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
                    pass.set_pipeline(&mesh_pipeline);
                    pass.set_bind_group(0, &terrain_group, &[]);
                    pass.set_vertex_buffer(
                        0,
                        if skirt == 3 {
                            zero_paint_terrain.slice(..)
                        } else if skirt != 0 {
                            skirt_terrain.slice(..)
                        } else if flat_normal {
                            flat_terrain.slice(..)
                        } else if slope == 0 {
                            terrain.slice(..)
                        } else {
                            plate.slice(..)
                        },
                    );
                    pass.set_index_buffer(
                        if skirt == 0 || skirt == 3 {
                            indices.slice(..)
                        } else {
                            skirt_indices.slice(..)
                        },
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(0..if skirt == 1 { 12 } else { 6 }, 0, 0..1);
                    pass.set_pipeline(&building_pipeline);
                    pass.set_bind_group(0, &building_group, &[]);
                    pass.set_vertex_buffer(0, cube.slice(..));
                    pass.set_vertex_buffer(
                        1,
                        if slope == 0 {
                            buildings.slice(..)
                        } else {
                            slopes[slope - 1].slice(..)
                        },
                    );
                    pass.draw(0..36, 0..admitted.count() as u32);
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
                if skirt == 3 {
                    assert_eq!(
                        pixel,
                        [0, 0, 0, 0],
                        "Transparent zero-metre surface still occludes the building behind it; samples={samples}"
                    );
                } else if skirt != 0 {
                    let pixel_at =
                        |x: usize, y: usize| &bytes[y * 256 + x * 4..y * 256 + x * 4 + 4];
                    let surface = pixel_at(4, 8);
                    assert_eq!(surface[3], 255, "Terrain surface remains opaque");
                    assert!(surface[1] > surface[0] && surface[0] > surface[2]);
                    for (x, y) in [(10, 6), (10, 10)] {
                        assert_eq!(
                            pixel_at(x, y),
                            if skirt == 1 {
                                &[0, 0, 0, 0]
                            } else {
                                &[255, 0, 0, 255]
                            },
                            "Skirt writes depth without a visible wall; samples={samples}, skirt={skirt}, pixel={x}/{y}"
                        );
                    }
                } else if slope != 0 {
                    let pixel_at =
                        |x: usize, y: usize| &bytes[y * 256 + x * 4..y * 256 + x * 4 + 4];
                    let (low, high) = if slope == 1 {
                        (pixel_at(4, 8), pixel_at(12, 8))
                    } else {
                        (pixel_at(8, 12), pixel_at(8, 4))
                    };
                    assert_eq!(
                        low,
                        [0, 255, 0, 255],
                        "V2 lower roof remains behind indexed ground"
                    );
                    assert_eq!(
                        high,
                        [255, 0, 0, 255],
                        "V2 roof ordering must match NW SW NE SE"
                    );
                } else if surface_style == 2. && flat_normal && alpha > 0. {
                    assert_eq!(
                        pixel[0], 0,
                        "A faint flat surface still occludes the building"
                    );
                    assert_eq!(pixel[2], 0);
                    assert!(
                        (99..=103).contains(&pixel[1]),
                        "Unexpected hillshade: {pixel:?}"
                    );
                    assert!(
                        (114..=116).contains(&pixel[3]),
                        "Flat paint should use 58% of the layer opacity: {pixel:?}"
                    );
                } else {
                    assert_eq!(
                        pixel,
                        if reverse {
                            &[255, 0, 0, 255]
                        } else if alpha == 0. {
                            &[0, 0, 0, 0]
                        } else if surface_style == 1. && flat_normal {
                            &[46, 163, 92, 255]
                        } else if surface_style == 1. {
                            &[222, 38, 48, 255]
                        } else if surface_style == 2. {
                            // The test plate faces away from the NW terrain light.
                            &[0, 138, 0, 255]
                        } else {
                            &[0, 255, 0, 255]
                        },
                        "V2 indexed occlusion samples={samples} reverse={reverse} alpha={alpha}"
                    );
                }
                drop(bytes);
                readback.unmap();
            }
        }
        device.destroy();
    });
}

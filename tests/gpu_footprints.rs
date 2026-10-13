//! Production WGSL/Metal readback: indexed concave footprints keep their notch.
use korea_3d_wgpu_map::{CpuMesh, gpu_pipeline::pipeline, pass_plan::PassPolicy};
use wgpu::util::DeviceExt;

#[test]
fn indexed_concave_building_never_fills_its_envelope_when_camera_changes() {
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
        // L-shaped roof. Its upper-right quadrant is empty even though bounds
        // encompass it; a bounding cube would paint the sample at (0.4,0.4).
        let points = [
            [-0.75f32, -0.75, 0.4],
            [0.75, -0.75, 0.4],
            [0.75, -0.1, 0.4],
            [-0.1, -0.1, 0.4],
            [-0.1, 0.75, 0.4],
            [-0.75, 0.75, 0.4],
        ];
        let raw = points
            .iter()
            .flat_map(|p| {
                p.iter()
                    .copied()
                    .chain([1., 0., 0.])
                    .flat_map(f32::to_le_bytes)
                    .chain(7u32.to_le_bytes())
            })
            .collect();
        let mesh = CpuMesh::from_indexed_packed(
            raw,
            168,
            6,
            216,
            vec![7],
            vec![0, 1, 2, 0, 2, 3, 0, 3, 5, 3, 4, 5],
        )
        .unwrap();
        let buffer = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let vertices = buffer(
            bytemuck::cast_slice(mesh.vertices()),
            wgpu::BufferUsages::VERTEX,
        );
        let indices = buffer(
            bytemuck::cast_slice(mesh.indices()),
            wgpu::BufferUsages::INDEX,
        );
        let flags = buffer(
            bytemuck::cast_slice(&[0u32; 1024]),
            wgpu::BufferUsages::STORAGE,
        );
        let settings = buffer(
            bytemuck::cast_slice(&[1f32, 1., 0., 0.]),
            wgpu::BufferUsages::UNIFORM,
        );
        let texture = |format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 64,
                    height: 64,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        for samples in [1, 4] {
            let pipeline = pipeline(&device, wgpu::TextureFormat::Rgba8Unorm, samples);
            for angle in [0f32, 0.12, -0.16] {
                let (sin, cos) = angle.sin_cos();
                let matrix = [
                    cos, sin, 0., 0., -sin, cos, 0., 0., 0.08, -0.05, 1., 0., -0.032, 0.02, 0., 1.,
                ];
                let camera = buffer(bytemuck::cast_slice(&matrix), wgpu::BufferUsages::UNIFORM);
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
                        label: None,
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
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..12, 0, 0..1);
                }
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 64 * 256,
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
                            rows_per_image: Some(64),
                        },
                    },
                    wgpu::Extent3d {
                        width: 64,
                        height: 64,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit([encoder.finish()]);
                let (tx, rx) = std::sync::mpsc::channel();
                readback
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                rx.recv().unwrap().unwrap();
                let bytes = readback.slice(..).get_mapped_range().unwrap();
                for (x, y, visible) in [(-0.4f32, 0.4, true), (0.4, -0.4, true), (0.4, 0.4, false)]
                {
                    let clip = [cos * x - sin * y, sin * x + cos * y];
                    let col = ((clip[0] + 1.) * 32.).floor() as usize;
                    let row = ((1. - clip[1]) * 32.).floor() as usize;
                    let pixel = &bytes[row * 256 + col * 4..row * 256 + col * 4 + 4];
                    if visible {
                        assert!(
                            pixel[0] > 240,
                            "missing L roof angle={angle} samples={samples}: {pixel:?}"
                        );
                    } else {
                        assert_eq!(
                            pixel,
                            [0, 0, 0, 0],
                            "rectangle fallback fills original notch"
                        );
                    }
                }
                drop(bytes);
                readback.unmap();
            }
        }
        device.destroy();
    });
}

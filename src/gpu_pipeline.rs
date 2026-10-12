/// Both geometry formats use the same explicit bindings and scene depth.
pub fn layer_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Shared mesh and instance layer layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(4),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(16),
                },
                count: None,
            },
        ],
    })
}
pub fn pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    pipeline_with_layout(device, format, sample_count, &layer_layout(device), false)
}
pub fn instance_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    pipeline_with_layout(device, format, sample_count, &layer_layout(device), true)
}
pub fn pipeline_with_layout(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    sample_count: u32,
    bindings: &wgpu::BindGroupLayout,
    instances: bool,
) -> wgpu::RenderPipeline {
    pipeline_format(
        device,
        format,
        sample_count,
        bindings,
        if instances { 1 } else { 0 },
    )
}
pub fn instance_v2_pipeline_with_layout(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    sample_count: u32,
    bindings: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    pipeline_format(device, format, sample_count, bindings, 2)
}
fn pipeline_format(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    sample_count: u32,
    bindings: &wgpu::BindGroupLayout,
    kind: u8,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Independent mesh and instance layers"),
        source: wgpu::ShaderSource::Wgsl(include_str!("map.wgsl").into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Shared map pipeline layout"),
        bind_group_layouts: &[Some(bindings)],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0=>Float32x3,1=>Snorm16x4,2=>Unorm8x4,3=>Float32];
    let instance_attributes =
        wgpu::vertex_attr_array![4=>Float32x4,5=>Float32x4,6=>Float32x2,7=>Unorm8x4,8=>Uint32];
    let v2_attributes =
        wgpu::vertex_attr_array![4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Unorm8x4,8=>Uint32];
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: crate::vertex::STRIDE as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attributes,
    };
    let instance_layout = wgpu::VertexBufferLayout {
        array_stride: crate::instances::STRIDE as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &instance_attributes,
    };
    let v2_layout = wgpu::VertexBufferLayout {
        array_stride: crate::instances::V2_STRIDE as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &v2_attributes,
    };
    let buffers = match kind {
        1 => vec![Some(vertex_layout), Some(instance_layout)],
        2 => vec![Some(vertex_layout), Some(v2_layout)],
        _ => vec![Some(vertex_layout)],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if kind != 0 {
            "Map overview instances"
        } else {
            "Map mesh pipeline"
        }),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some(match kind {
                1 => "vs_instance",
                2 => "vs_instance_v2",
                _ => "vs_main",
            }),
            buffers: &buffers,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24Plus,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

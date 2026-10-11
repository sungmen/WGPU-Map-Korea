pub fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, sample_count: u32) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Independent layers"), source: wgpu::ShaderSource::Wgsl(include_str!("map.wgsl").into())
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm16x4, 2 => Unorm8x4, 3 => Float32];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Map pipeline"), layout: None,
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride:crate::vertex::STRIDE as u64, step_mode:wgpu::VertexStepMode::Vertex, attributes:&attributes })],
            compilation_options:Default::default() },
        fragment: Some(wgpu::FragmentState { module:&shader, entry_point:Some("fs_main"),
            targets:&[Some(wgpu::ColorTargetState { format, blend:Some(wgpu::BlendState::ALPHA_BLENDING), write_mask:wgpu::ColorWrites::ALL })],
            compilation_options:Default::default() }),
        primitive: wgpu::PrimitiveState { cull_mode:None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState { format:wgpu::TextureFormat::Depth24Plus,
            depth_write_enabled:Some(true), depth_compare:Some(wgpu::CompareFunction::LessEqual),
            stencil:Default::default(), bias:Default::default() }),
        multisample:wgpu::MultisampleState { count:sample_count, ..Default::default() }, multiview_mask:None, cache:None
    })
}


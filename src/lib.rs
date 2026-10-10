use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;
use wgpu::util::DeviceExt;

#[wasm_bindgen]
pub struct MapRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    flags: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertices: Option<wgpu::Buffer>,
    vertex_count: u32,
    depth: wgpu::TextureView,
    color: wgpu::TextureView,
    flag_count: usize,
}

fn error(message: impl std::fmt::Display) -> JsValue { JsValue::from_str(&message.to_string()) }
fn float_bytes(values: &[f32]) -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() }
fn attachment(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration, depth: bool) -> wgpu::TextureView {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(if depth { "Depth" } else { "Antialiasing" }),
        size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 4, dimension: wgpu::TextureDimension::D2,
        format: if depth { wgpu::TextureFormat::Depth24Plus } else { config.format },
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
    }).create_view(&Default::default())
}

#[wasm_bindgen]
impl MapRenderer {
    pub async fn create(canvas: HtmlCanvasElement, building_count: u32) -> Result<MapRenderer, JsValue> {
        console_error_panic_hook::set_once();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone())).map_err(error)?;
        let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface), power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }).await.map_err(error)?;
        let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Korea height map"), ..Default::default()
        }).await.map_err(error)?;
        let config = surface.get_default_config(&adapter, canvas.width().max(1), canvas.height().max(1))
            .ok_or_else(|| error("지도 화면을 초기화할 수 없습니다."))?;
        surface.configure(&device,&config);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Buildings"), source: wgpu::ShaderSource::Wgsl(include_str!("map.wgsl").into())
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Map pipeline"), layout: None,
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride:40, step_mode:wgpu::VertexStepMode::Vertex, attributes:&attributes })],
                compilation_options:Default::default() },
            fragment: Some(wgpu::FragmentState { module:&shader, entry_point:Some("fs_main"),
                targets:&[Some(wgpu::ColorTargetState { format:config.format, blend:None, write_mask:wgpu::ColorWrites::ALL })],
                compilation_options:Default::default() }),
            primitive: wgpu::PrimitiveState { cull_mode:None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState { format:wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled:Some(true), depth_compare:Some(wgpu::CompareFunction::LessEqual),
                stencil:Default::default(), bias:Default::default() }),
            multisample:wgpu::MultisampleState { count:4, ..Default::default() }, multiview_mask:None, cache:None
        });
        let uniforms=device.create_buffer(&wgpu::BufferDescriptor { label:Some("Camera"), size:80,
            usage:wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false });
        let flag_count=building_count as usize+1;
        let flags=device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label:Some("Selection flags"),
            contents:&vec![0u8;flag_count*4], usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST });
        let bind_group=device.create_bind_group(&wgpu::BindGroupDescriptor { label:Some("Map settings"),
            layout:&pipeline.get_bind_group_layout(0), entries:&[
                wgpu::BindGroupEntry { binding:0,resource:uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding:1,resource:flags.as_entire_binding() }] });
        let depth=attachment(&device,&config,true);
        let color=attachment(&device,&config,false);
        if let Some(issue)=validation.pop().await { return Err(error(issue)); }
        Ok(Self { surface,device,queue,config,pipeline,uniforms,flags,bind_group,vertices:None,vertex_count:0,depth,color,flag_count })
    }

    pub fn upload_mesh(&mut self, values: &[f32]) -> Result<(),JsValue> {
        if values.len()%10!=0 || values.is_empty() { return Err(error("Invalid map mesh")); }
        self.vertices=Some(self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label:Some("Roads and buildings"), contents:&float_bytes(values),usage:wgpu::BufferUsages::VERTEX }));
        self.vertex_count=(values.len()/10) as u32;
        Ok(())
    }

    pub fn select(&self, ids: &[u32]) {
        let mut values=vec![0u32;self.flag_count];
        for &id in ids { if (id as usize)<self.flag_count { values[id as usize]=1; } }
        let bytes:Vec<u8>=values.iter().flat_map(|v|v.to_le_bytes()).collect();
        self.queue.write_buffer(&self.flags,0,&bytes);
    }

    pub fn resize(&mut self,width:u32,height:u32) {
        let limit=self.device.limits().max_texture_dimension_2d;
        self.config.width=width.clamp(1,limit);self.config.height=height.clamp(1,limit);
        self.surface.configure(&self.device,&self.config);
        self.depth=attachment(&self.device,&self.config,true);
        self.color=attachment(&self.device,&self.config,false);
    }

    pub fn render(&self,values:&[f32]) -> Result<bool,JsValue> {
        if values.len()!=20 { return Err(error("Invalid camera settings")); }
        let frame=match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)|wgpu::CurrentSurfaceTexture::Suboptimal(f)=>f,
            wgpu::CurrentSurfaceTexture::Outdated=>{self.surface.configure(&self.device,&self.config);return Ok(false)},
            wgpu::CurrentSurfaceTexture::Timeout|wgpu::CurrentSurfaceTexture::Occluded=>return Ok(false),
            _=>return Err(error("지도 연결이 끊겼습니다. 페이지를 새로고침해 주세요."))
        };
        self.queue.write_buffer(&self.uniforms,0,&float_bytes(values));
        let view=frame.texture.create_view(&Default::default());
        let mut encoder=self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {label:Some("Map frame")});
        {
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label:Some("Map render"),color_attachments:&[Some(wgpu::RenderPassColorAttachment {
                    view:&self.color,depth_slice:None,resolve_target:Some(&view),ops:wgpu::Operations {
                        load:wgpu::LoadOp::Clear(wgpu::Color {r:0.72,g:0.77,b:0.79,a:1.0}),store:wgpu::StoreOp::Store }} )],
                depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment { view:&self.depth,
                    depth_ops:Some(wgpu::Operations {load:wgpu::LoadOp::Clear(1.0),store:wgpu::StoreOp::Store}),stencil_ops:None }),
                ..Default::default()
            });
            if let Some(buffer)=&self.vertices {
                pass.set_pipeline(&self.pipeline);pass.set_bind_group(0,&self.bind_group,&[]);
                pass.set_vertex_buffer(0,buffer.slice(..));pass.draw(0..self.vertex_count,0..1);
            }
        }
        self.queue.submit([encoder.finish()]);self.queue.present(frame);Ok(true)
    }
}

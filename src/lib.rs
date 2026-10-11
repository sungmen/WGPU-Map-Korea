use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;
use wgpu::util::DeviceExt;
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};

const SELECTION_CAPACITY: usize = 1024;

struct RenderLayer {
    id: u32,
    depth_group: u32,
    vertices: wgpu::Buffer,
    vertex_count: u32,
    draw_vertex_count: u32,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    selection_flags: wgpu::Buffer,
    selectable: bool,
    visible: bool,
    opacity: f32,
    emissive: bool,
    slope: bool,
}

#[wasm_bindgen]
pub struct MapRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    layers: Vec<RenderLayer>,
    depth: wgpu::TextureView,
    color: Option<wgpu::TextureView>,
    selected_features: Vec<u32>,
    sample_count: u32,
    device_lost: Arc<AtomicBool>,
    vertex_allocations: u64,
    reused_writes: u64,
}

fn error(message: impl std::fmt::Display) -> JsValue { JsValue::from_str(&message.to_string()) }
fn float_bytes(values: &[f32]) -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() }
fn attachment(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration, depth: bool, sample_count: u32) -> wgpu::TextureView {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(if depth { "Depth" } else { "Antialiasing" }),
        size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count, dimension: wgpu::TextureDimension::D2,
        format: if depth { wgpu::TextureFormat::Depth24Plus } else { config.format },
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
    }).create_view(&Default::default())
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, sample_count: u32) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Independent layers"), source: wgpu::ShaderSource::Wgsl(include_str!("map.wgsl").into())
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Map pipeline"), layout: None,
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride:40, step_mode:wgpu::VertexStepMode::Vertex, attributes:&attributes })],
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

fn layer_bind_group(device: &wgpu::Device, pipeline: &wgpu::RenderPipeline,
    uniforms: &wgpu::Buffer, selection_flags: &wgpu::Buffer) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {label:Some("Layer settings"),
        layout:&pipeline.get_bind_group_layout(0),entries:&[
            wgpu::BindGroupEntry {binding:0,resource:uniforms.as_entire_binding()},
            wgpu::BindGroupEntry {binding:1,resource:selection_flags.as_entire_binding()}]})
}

impl MapRenderer {
    fn ensure_device(&self) -> Result<(),JsValue> {
        if self.is_device_lost() {
            Err(error("3D 지도 연결이 끊겼습니다. 3D 화면을 다시 연결해 주세요."))
        } else {Ok(())}
    }

    fn validate_mesh(&self,values:&[f32],opacity:f32) -> Result<u64,JsValue> {
        if values.is_empty() || !values.len().is_multiple_of(30) {
            return Err(error("Map mesh must contain complete triangles"));
        }
        if !opacity.is_finite() {return Err(error("Invalid layer opacity"));}
        if values.iter().any(|value|!value.is_finite()) {
            return Err(error("Map mesh contains a non-finite value"));
        }
        let bytes=(values.len() as u64).checked_mul(4).ok_or_else(||error("Map mesh is too large"))?;
        if bytes>self.device.limits().max_buffer_size || values.len()/10>u32::MAX as usize {
            return Err(error("Map mesh exceeds the device buffer limit"));
        }
        Ok(bytes)
    }
}

#[wasm_bindgen]
impl MapRenderer {
    pub async fn create(canvas: HtmlCanvasElement) -> Result<MapRenderer, JsValue> {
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
            label: Some("Korea map 3D layers"), ..Default::default()
        }).await.map_err(error)?;
        let device_lost=Arc::new(AtomicBool::new(false));
        let lost_callback=device_lost.clone();
        device.set_device_lost_callback(move |_reason,_message| {
            lost_callback.store(true,Ordering::Release);
        });
        let mut config = surface.get_default_config(&adapter, canvas.width().max(1), canvas.height().max(1))
            .ok_or_else(|| {device.destroy();error("지도 화면을 초기화할 수 없습니다.")})?;
        config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        surface.configure(&device,&config);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let sample_count=4;
        let pipeline=pipeline(&device,config.format,sample_count);
        let depth=attachment(&device,&config,true,sample_count);
        let color=Some(attachment(&device,&config,false,sample_count));
        if let Some(issue)=validation.pop().await {device.destroy();return Err(error(issue));}
        if device_lost.load(Ordering::Acquire) {
            device.destroy();return Err(error("3D 장치를 연결할 수 없습니다. 다시 연결해 주세요."));
        }
        Ok(Self { surface,device,queue,config,pipeline,layers:Vec::new(),depth,color,selected_features:Vec::new(),sample_count,device_lost,
            vertex_allocations:0,reused_writes:0 })
    }

    pub fn upload_layer(&mut self, id:u32, values: &[f32], opacity:f32, emissive:bool) -> Result<(),JsValue> {
        self.ensure_device()?;
        if values.is_empty() {return self.remove_layer(id);}
        self.validate_mesh(values,opacity)?;
        let vertices=self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label:Some("Layer geometry"), contents:&float_bytes(values),usage:wgpu::BufferUsages::VERTEX|wgpu::BufferUsages::COPY_DST });
        let uniforms=self.device.create_buffer(&wgpu::BufferDescriptor {label:Some("Layer camera"),size:80,
            usage:wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let mut flags=vec![0u32;SELECTION_CAPACITY];
        if id==10 {for feature in &self.selected_features {flags[*feature as usize]=1;}}
        let selection_flags=self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label:Some("Layer selected feature IDs"),contents:&flags.iter().flat_map(|value|value.to_le_bytes()).collect::<Vec<_>>(),
            usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST });
        let bind_group=layer_bind_group(&self.device,&self.pipeline,&uniforms,&selection_flags);
        let count=(values.len()/10) as u32;
        let layer=RenderLayer {id,depth_group:id,vertices,vertex_count:count,draw_vertex_count:count,uniforms,bind_group,
            selection_flags,selectable:id==10,
            visible:true,opacity:opacity.clamp(0.0,1.0),emissive,slope:false};
        self.remove_layer(id)?;
        self.layers.push(layer);
        self.layers.sort_by_key(|layer|(layer.depth_group,layer.id));
        self.vertex_allocations=self.vertex_allocations.saturating_add(1);
        Ok(())
    }

    pub fn update_layer(&mut self,id:u32,values:&[f32],opacity:f32,emissive:bool) -> Result<(),JsValue> {
        self.ensure_device()?;
        if values.is_empty() {return self.remove_layer(id);}
        let needed=self.validate_mesh(values,opacity)?;
        let Some(layer)=self.layers.iter_mut().find(|layer|layer.id==id) else {
            return self.upload_layer(id,values,opacity,emissive);
        };
        let bytes=float_bytes(values);
        if needed<=layer.vertices.size() {
            self.queue.write_buffer(&layer.vertices,0,&bytes);
            self.reused_writes=self.reused_writes.saturating_add(1);
        } else {
            // Grow geometrically to avoid allocation on every appended segment,
            // while respecting the device limit and queue's four-byte alignment.
            let limit=self.device.limits().max_buffer_size/4*4;
            let capacity=needed.max(layer.vertices.size().saturating_mul(2)).min(limit);
            let vertices=self.device.create_buffer(&wgpu::BufferDescriptor {
                label:Some("Dynamic layer geometry"),size:capacity,
                usage:wgpu::BufferUsages::VERTEX|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
            self.queue.write_buffer(&vertices,0,&bytes);
            layer.vertices.destroy();
            layer.vertices=vertices;
            self.vertex_allocations=self.vertex_allocations.saturating_add(1);
        }
        let count=(values.len()/10) as u32;
        layer.vertex_count=count;layer.draw_vertex_count=count;
        layer.opacity=opacity.clamp(0.0,1.0);layer.emissive=emissive;
        Ok(())
    }

    pub fn remove_layer(&mut self,id:u32) -> Result<(),JsValue> {
        self.ensure_device()?;
        if let Some(index)=self.layers.iter().position(|layer|layer.id==id) {
            let layer=self.layers.remove(index);
            layer.vertices.destroy();layer.uniforms.destroy();layer.selection_flags.destroy();
        }
        Ok(())
    }

    pub fn set_selected_features(&mut self,ids:&[u32]) -> Result<(),JsValue> {
        self.ensure_device()?;
        if ids.iter().any(|id|*id as usize>=SELECTION_CAPACITY) {
            return Err(error("Selected building ID exceeds capacity"));
        }
        self.selected_features=ids.to_vec();
        if self.layers.iter().any(|layer|layer.id==10) {
            self.set_layer_selected_features(10,ids)?;
        }
        Ok(())
    }

    // IDs are local to this mesh tile. The same feature number in another tile
    // has its own flags, avoiding a city-wide selection array and collisions.
    pub fn set_layer_selected_features(&mut self,id:u32,ids:&[u32]) -> Result<(),JsValue> {
        self.ensure_device()?;
        if ids.iter().any(|feature|*feature as usize>=SELECTION_CAPACITY) {
            return Err(error("Selected tile feature ID exceeds capacity"));
        }
        let layer=self.layers.iter_mut().find(|layer|layer.id==id).ok_or_else(||error("Unknown layer"))?;
        let mut flags=vec![0u32;SELECTION_CAPACITY];
        for feature in ids {flags[*feature as usize]=1;}
        let bytes:Vec<u8>=flags.iter().flat_map(|value|value.to_le_bytes()).collect();
        self.queue.write_buffer(&layer.selection_flags,0,&bytes);
        layer.selectable=true;
        Ok(())
    }

    pub fn set_layer_group(&mut self,id:u32,group:u32) -> Result<(),JsValue> {
        self.ensure_device()?;
        let layer=self.layers.iter_mut().find(|layer|layer.id==id).ok_or_else(||error("Unknown layer"))?;
        layer.depth_group=group;
        self.layers.sort_by_key(|layer|(layer.depth_group,layer.id));
        Ok(())
    }

    pub fn set_layer_visible(&mut self,id:u32,visible:bool) -> Result<(),JsValue> {
        self.ensure_device()?;
        let layer=self.layers.iter_mut().find(|layer|layer.id==id).ok_or_else(||error("Unknown layer"))?;
        layer.visible=visible;Ok(())
    }

    pub fn set_layer_opacity(&mut self,id:u32,opacity:f32) -> Result<(),JsValue> {
        self.ensure_device()?;
        if !opacity.is_finite() {return Err(error("Invalid layer opacity"));}
        let layer=self.layers.iter_mut().find(|layer|layer.id==id).ok_or_else(||error("Unknown layer"))?;
        layer.opacity=opacity.clamp(0.0,1.0);Ok(())
    }

    pub fn set_layer_surface_style(&mut self,id:u32,vertex_limit:u32,slope:bool) -> Result<(),JsValue> {
        self.ensure_device()?;
        let layer=self.layers.iter_mut().find(|layer|layer.id==id).ok_or_else(||error("Unknown layer"))?;
        layer.draw_vertex_count=vertex_limit.min(layer.vertex_count)/3*3;
        layer.slope=slope;Ok(())
    }

    pub fn set_sample_count(&mut self,sample_count:u32) -> Result<(),JsValue> {
        self.ensure_device()?;
        if sample_count!=1 && sample_count!=4 {return Err(error("Map samples must be 1 or 4"));}
        if sample_count==self.sample_count {return Ok(());}
        let pipeline=pipeline(&self.device,self.config.format,sample_count);
        // Automatic layouts belong to their pipeline. Keep the mesh/uniform
        // buffers but bind them to the replacement pipeline's layout.
        for layer in &mut self.layers {
            layer.bind_group=layer_bind_group(&self.device,&pipeline,&layer.uniforms,&layer.selection_flags);
        }
        self.pipeline=pipeline;
        self.depth=attachment(&self.device,&self.config,true,sample_count);
        self.color=if sample_count==4 {Some(attachment(&self.device,&self.config,false,sample_count))} else {None};
        self.sample_count=sample_count;Ok(())
    }

    pub fn max_texture_dimension(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn is_device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Acquire)
    }

    pub fn dispose(&self) {
        // Invalidate immediately; the browser's device.lost promise resolves later.
        self.device_lost.store(true,Ordering::Release);
        self.device.destroy();
    }

    pub fn stats(&self) -> Vec<u32> {
        let bytes=self.layers.iter().fold(0u64,|sum,layer|sum.saturating_add(layer.vertices.size()));
        let total=self.layers.iter().fold(0u64,|sum,layer|sum.saturating_add(layer.vertex_count as u64));
        let visible=self.layers.iter().filter(|layer|layer.visible);
        let drawn=visible.clone().fold(0u64,|sum,layer|sum.saturating_add(layer.draw_vertex_count as u64));
        let clamp=|value:u64|value.min(u32::MAX as u64) as u32;
        vec![clamp(bytes),clamp(total),clamp(drawn),clamp(self.layers.len() as u64),
            clamp(visible.count() as u64),self.sample_count,clamp(self.vertex_allocations),clamp(self.reused_writes)]
    }

    pub fn resize(&mut self,width:u32,height:u32) {
        if self.is_device_lost() {return;}
        let limit=self.device.limits().max_texture_dimension_2d;
        self.config.width=width.clamp(1,limit);self.config.height=height.clamp(1,limit);
        self.surface.configure(&self.device,&self.config);
        self.depth=attachment(&self.device,&self.config,true,self.sample_count);
        self.color=if self.sample_count==4 {Some(attachment(&self.device,&self.config,false,self.sample_count))} else {None};
    }

    pub fn render(&self,values:&[f32]) -> Result<bool,JsValue> {
        self.ensure_device()?;
        if values.len()!=20 { return Err(error("Invalid camera settings")); }
        let frame=match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)|wgpu::CurrentSurfaceTexture::Suboptimal(f)=>f,
            wgpu::CurrentSurfaceTexture::Outdated=>{self.surface.configure(&self.device,&self.config);return Ok(false)},
            wgpu::CurrentSurfaceTexture::Timeout|wgpu::CurrentSurfaceTexture::Occluded=>return Ok(false),
            _=>return Err(error("3D 지도 연결이 끊겼습니다. 3D 화면을 다시 연결해 주세요."))
        };
        for layer in self.layers.iter().filter(|layer|layer.visible) {
            let mut settings=values.to_vec();
            settings[16]=layer.opacity;settings[17]=if layer.emissive {1.0} else {0.0};
            settings[18]=if layer.selectable {1.0} else {0.0};
            settings[19]=if layer.slope {1.0} else {0.0};
            self.queue.write_buffer(&layer.uniforms,0,&float_bytes(&settings));
        }
        let view=frame.texture.create_view(&Default::default());
        let color_view=self.color.as_ref().unwrap_or(&view);
        let resolve_target=if self.sample_count==4 {Some(&view)} else {None};
        let mut encoder=self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {label:Some("Map frame")});
        {
            let _clear=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label:Some("Clear overlay"),color_attachments:&[Some(wgpu::RenderPassColorAttachment {
                    view:color_view,depth_slice:None,resolve_target,ops:wgpu::Operations {
                        load:wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),store:wgpu::StoreOp::Store }} )],
                ..Default::default()
            });
        }
        // Tiles in one category share depth; categories remain independently
        // visible. Legacy layers default to their own group, retaining behavior.
        let mut previous_group=None;
        for layer in self.layers.iter().filter(|layer|layer.visible) {
            let depth_load=if previous_group==Some(layer.depth_group) {wgpu::LoadOp::Load} else {wgpu::LoadOp::Clear(1.0)};
            previous_group=Some(layer.depth_group);
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label:Some("Independent layer"),color_attachments:&[Some(wgpu::RenderPassColorAttachment {
                    view:color_view,depth_slice:None,resolve_target,ops:wgpu::Operations {
                        load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store }} )],
                depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment { view:&self.depth,
                    depth_ops:Some(wgpu::Operations {load:depth_load,store:wgpu::StoreOp::Store}),stencil_ops:None }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);pass.set_bind_group(0,&layer.bind_group,&[]);
            pass.set_vertex_buffer(0,layer.vertices.slice(..));pass.draw(0..layer.draw_vertex_count,0..1);
        }
        self.queue.submit([encoder.finish()]);self.queue.present(frame);Ok(true)
    }
}

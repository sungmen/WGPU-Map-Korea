use crate::frame_uniforms::{
    CAMERA_BYTES, LAYER_SETTINGS_BYTES, PresentedTransform, UniformCache, tile_camera,
};
use crate::instances::{CUBE_VERTEX_COUNT, InstanceVisibility};
use crate::pass_plan::{PassPolicy, scene_passes, submits_layer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;
use wgpu::util::DeviceExt;

const SELECTION_CAPACITY: usize = 1024;

#[derive(Clone, Copy)]
#[repr(u8)]
enum SurfaceStyle {
    Mesh = 0,
    Slope = 1,
    Elevation = 2,
}

struct RenderLayer {
    id: u32,
    depth_group: u32,
    occluder: bool,
    in_view: bool,
    bounds: crate::render_plan::Bounds,
    last_settings: UniformCache<4>,
    vertices: wgpu::Buffer,
    indices: Option<wgpu::Buffer>,
    vertex_count: u32,
    draw_vertex_count: u32,
    instances: Option<InstanceVisibility>,
    v2_instances: Option<u32>,
    camera_uniforms: wgpu::Buffer,
    last_camera: UniformCache<16>,
    frame_camera: [f32; 16],
    origin: Option<[f64; 2]>,
    generation: u64,
    resource: u64,
    presented: PresentedTransform,
    presented_occluder_count: u32,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    selection_flags: wgpu::Buffer,
    selectable: bool,
    visible: bool,
    opacity: f32,
    emissive: bool,
    surface_style: SurfaceStyle,
}
impl RenderLayer {
    fn paints_color(&self) -> bool {
        submits_layer(self.visible, self.opacity, false)
    }

    fn has_draw_content(&self) -> bool {
        submits_layer(self.visible, self.opacity, self.occluder) && self.draw_vertex_count > 0
    }

    fn drawable(&self) -> bool {
        self.has_draw_content() && self.in_view
    }

    fn invalidate_unpainted_pick(&mut self) {
        if !self.paints_color() && self.presented_occluder_count == 0 {
            self.presented.clear();
        }
    }
}

#[wasm_bindgen]
pub struct MapRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    camera_uniforms: wgpu::Buffer,
    camera_cache: UniformCache<16>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    instance_pipeline: wgpu::RenderPipeline,
    instance_v2_pipeline: wgpu::RenderPipeline,
    layer_layout: wgpu::BindGroupLayout,
    cube: Option<wgpu::Buffer>,
    layers: Vec<RenderLayer>,
    depth: wgpu::TextureView,
    color: Option<wgpu::TextureView>,
    selected_features: Vec<u32>,
    sample_count: u32,
    device_lost: Arc<AtomicBool>,
    vertex_allocations: u64,
    reused_writes: u64,
    last_passes: u32,
    last_submitted_work: bool,
    last_culled: u32,
    last_uniform_bytes: u32,
    last_camera: Option<[f32; 20]>,
}

fn error(message: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&message.to_string())
}

fn attachment(
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
    depth: bool,
    sample_count: u32,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(if depth { "Depth" } else { "Antialiasing" }),
            size: wgpu::Extent3d {
                width: config.width,
                height: config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: if depth {
                wgpu::TextureFormat::Depth24Plus
            } else {
                config.format
            },
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

use crate::gpu_pipeline::{instance_v2_pipeline_with_layout, layer_layout, pipeline_with_layout};

fn layer_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    camera: &wgpu::Buffer,
    uniforms: &wgpu::Buffer,
    selection_flags: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Layer settings"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: selection_flags.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniforms.as_entire_binding(),
            },
        ],
    })
}

impl MapRenderer {
    fn ensure_device(&self) -> Result<(), JsValue> {
        if self.is_device_lost() {
            Err(error(
                "3D 지도 연결이 끊겼습니다. 3D 화면을 다시 연결해 주세요.",
            ))
        } else {
            Ok(())
        }
    }

    fn validate_mesh(&self, values: &[f32], opacity: f32) -> Result<u64, JsValue> {
        if values.is_empty() || !values.len().is_multiple_of(30) {
            return Err(error("Map mesh must contain complete triangles"));
        }
        if !opacity.is_finite() {
            return Err(error("Invalid layer opacity"));
        }
        let bytes = (values.len() as u64 / 10)
            .checked_mul(crate::vertex::STRIDE as u64)
            .ok_or_else(|| error("Map mesh is too large"))?;
        if bytes > self.device.limits().max_buffer_size || values.len() / 10 > u32::MAX as usize {
            return Err(error("Map mesh exceeds the device buffer limit"));
        }
        Ok(bytes)
    }
    fn upload_validated(
        &mut self,
        id: u32,
        values: &[crate::vertex::GpuVertex],
        bounds: crate::render_plan::Bounds,
        opacity: f32,
        emissive: bool,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if !opacity.is_finite()
            || values.len() as u64 * crate::vertex::STRIDE as u64
                > self.device.limits().max_buffer_size
            || values.len() > u32::MAX as usize
        {
            return Err(error("Layer exceeds device limits"));
        }
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Layer geometry"),
                contents: bytemuck::cast_slice(values),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
        let uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Layer settings"),
            size: LAYER_SETTINGS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut flags = vec![0u32; SELECTION_CAPACITY];
        if id == 10 {
            for feature in &self.selected_features {
                flags[*feature as usize] = 1;
            }
        }
        let selection_flags = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Layer selected feature IDs"),
                contents: bytemuck::cast_slice(&flags),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            });
        let camera_uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Layer relative camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = layer_bind_group(
            &self.device,
            &self.layer_layout,
            &self.camera_uniforms,
            &uniforms,
            &selection_flags,
        );
        let count = values.len() as u32;
        let layer = RenderLayer {
            id,
            depth_group: id,
            occluder: false,
            in_view: true,
            bounds,
            last_settings: UniformCache::default(),
            vertices,
            indices: None,
            vertex_count: count,
            draw_vertex_count: count,
            instances: None,
            v2_instances: None,
            camera_uniforms,
            last_camera: UniformCache::default(),
            frame_camera: [0.; 16],
            origin: None,
            generation: 1,
            resource: 0,
            presented: PresentedTransform::default(),
            presented_occluder_count: 0,
            uniforms,
            bind_group,
            selection_flags,
            selectable: id == 10,
            visible: true,
            opacity: opacity.clamp(0.0, 1.0),
            emissive,
            surface_style: SurfaceStyle::Mesh,
        };
        self.remove_layer(id)?;
        self.layers.push(layer);
        self.layers
            .sort_by_key(|layer| (layer.depth_group, layer.id));
        self.vertex_allocations = self.vertex_allocations.saturating_add(1);
        Ok(())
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
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(error)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .map_err(error)?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Korea map 3D layers"),
                ..Default::default()
            })
            .await
            .map_err(error)?;
        let device_lost = Arc::new(AtomicBool::new(false));
        let lost_callback = device_lost.clone();
        device.set_device_lost_callback(move |_reason, _message| {
            lost_callback.store(true, Ordering::Release);
        });
        let mut config = surface
            .get_default_config(&adapter, canvas.width().max(1), canvas.height().max(1))
            .ok_or_else(|| {
                device.destroy();
                error("지도 화면을 초기화할 수 없습니다.")
            })?;
        config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        surface.configure(&device, &config);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let camera_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Legacy shared map camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sample_count = 4;
        let layer_layout = layer_layout(&device);
        let pipeline =
            pipeline_with_layout(&device, config.format, sample_count, &layer_layout, false);
        let instance_pipeline =
            pipeline_with_layout(&device, config.format, sample_count, &layer_layout, true);
        let instance_v2_pipeline =
            instance_v2_pipeline_with_layout(&device, config.format, sample_count, &layer_layout);
        let depth = attachment(&device, &config, true, sample_count);
        let color = Some(attachment(&device, &config, false, sample_count));
        if let Some(issue) = validation.pop().await {
            device.destroy();
            return Err(error(issue));
        }
        if device_lost.load(Ordering::Acquire) {
            device.destroy();
            return Err(error("3D 장치를 연결할 수 없습니다. 다시 연결해 주세요."));
        }
        Ok(Self {
            surface,
            device,
            queue,
            camera_uniforms,
            camera_cache: UniformCache::default(),
            config,
            pipeline,
            instance_pipeline,
            instance_v2_pipeline,
            layer_layout,
            cube: None,
            layers: Vec::new(),
            depth,
            color,
            selected_features: Vec::new(),
            sample_count,
            device_lost,
            vertex_allocations: 0,
            reused_writes: 0,
            last_passes: 0,
            last_submitted_work: false,
            last_culled: 0,
            last_uniform_bytes: 0,
            last_camera: None,
        })
    }

    pub fn upload_layer(
        &mut self,
        id: u32,
        values: &[f32],
        opacity: f32,
        emissive: bool,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if values.is_empty() {
            return self.remove_layer(id);
        }
        self.validate_mesh(values, opacity)?;
        let packed = crate::vertex::pack(values).map_err(error)?;
        self.upload_validated(
            id,
            &packed,
            crate::render_plan::Bounds::from_mesh(values),
            opacity,
            emissive,
        )
    }

    pub fn upload_cpu_layer(
        &mut self,
        id: u32,
        mesh: &crate::CpuMesh,
        opacity: f32,
        emissive: bool,
    ) -> Result<(), JsValue> {
        let indices = mesh.indices();
        if indices.len() > u32::MAX as usize
            || indices.len() as u64 * 4 > self.device.limits().max_buffer_size
        {
            return Err(error("Mesh index buffer exceeds device limits"));
        }
        self.upload_validated(id, mesh.vertices(), mesh.bounds(), opacity, emissive)?;
        let layer = self.layers.iter_mut().find(|layer| layer.id == id).unwrap();
        layer.resource = mesh.resource_id();
        if !indices.is_empty() {
            layer.indices = Some(self.device.create_buffer_init(
                &wgpu::util::BufferInitDescriptor {
                    label: Some("Indexed terrain or footprint triangles"),
                    contents: bytemuck::cast_slice(indices),
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                },
            ));
            layer.vertex_count = indices.len() as u32;
            layer.draw_vertex_count = layer.vertex_count;
        }
        Ok(())
    }

    /// Keep one vertex/index allocation per admitted polygon chunk. Capacity
    /// is bounded by its original full mesh reservation, including roof-only LOD.
    pub fn update_cpu_footprints(
        &mut self,
        id: u32,
        mesh: &crate::CpuMesh,
        opacity: f32,
        max_vertex_bytes: usize,
        max_index_bytes: usize,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if mesh.vertex_count() == 0 {
            return self.remove_layer(id);
        }
        let vertex_bytes = bytemuck::cast_slice(mesh.vertices());
        let index_bytes = bytemuck::cast_slice(mesh.indices());
        if !opacity.is_finite()
            || mesh.index_count() == 0
            || vertex_bytes.len() > max_vertex_bytes
            || index_bytes.len() > max_index_bytes
            || max_vertex_bytes.saturating_add(max_index_bytes) > 4 * 1024 * 1024
            || max_vertex_bytes as u64 > self.device.limits().max_buffer_size
            || max_index_bytes as u64 > self.device.limits().max_buffer_size
        {
            return Err(error("Footprint update exceeds reserved source capacity"));
        }
        let Some(layer) = self.layers.iter_mut().find(|l| {
            l.id == id && l.indices.is_some() && l.instances.is_none() && l.v2_instances.is_none()
        }) else {
            return self.upload_cpu_layer(id, mesh, opacity, false);
        };
        if vertex_bytes.len() as u64 <= layer.vertices.size() {
            self.queue.write_buffer(&layer.vertices, 0, vertex_bytes);
            self.reused_writes = self.reused_writes.saturating_add(1);
        } else {
            layer.vertices.destroy();
            layer.vertices = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Admitted footprint vertices"),
                    contents: vertex_bytes,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                });
            self.vertex_allocations = self.vertex_allocations.saturating_add(1);
        }
        let old = layer.indices.as_mut().unwrap();
        if index_bytes.len() as u64 <= old.size() {
            self.queue.write_buffer(old, 0, index_bytes);
            self.reused_writes = self.reused_writes.saturating_add(1);
        } else {
            old.destroy();
            *old = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Admitted footprint indices"),
                    contents: index_bytes,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                });
        }
        layer.vertex_count = mesh.index_count() as u32;
        layer.draw_vertex_count = layer.vertex_count;
        layer.bounds = mesh.bounds();
        layer.resource = mesh.resource_id();
        layer.opacity = opacity.clamp(0., 1.);
        layer.generation = layer.generation.wrapping_add(1);
        Ok(())
    }

    pub fn upload_cpu_instances(
        &mut self,
        id: u32,
        owner: &crate::CpuInstances,
        opacity: f32,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if !opacity.is_finite()
            || owner.byte_length() as u64 > self.device.limits().max_buffer_size
            || owner.count() > u32::MAX as usize / CUBE_VERTEX_COUNT as usize
        {
            return Err(error("Overview instances exceed device limits"));
        }
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("City overview instances"),
                contents: bytemuck::cast_slice(owner.instances()),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Overview layer settings"),
            size: LAYER_SETTINGS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instances = InstanceVisibility::new(owner.tile_counts());
        let selection_flags = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Overview source tile mask"),
                contents: bytemuck::cast_slice(instances.flags()),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            });
        let camera_uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Overview relative camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = layer_bind_group(
            &self.device,
            &self.layer_layout,
            &self.camera_uniforms,
            &uniforms,
            &selection_flags,
        );
        if self.cube.is_none() {
            self.cube = Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Shared overview unit cube"),
                        contents: bytemuck::cast_slice(&crate::instances::cube_vertices()),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            );
        }
        let layer = RenderLayer {
            id,
            depth_group: id,
            occluder: false,
            in_view: true,
            bounds: owner.bounds(),
            last_settings: UniformCache::default(),
            vertices,
            indices: None,
            vertex_count: owner.count() as u32 * CUBE_VERTEX_COUNT,
            draw_vertex_count: 0,
            instances: Some(instances),
            v2_instances: None,
            camera_uniforms,
            last_camera: UniformCache::default(),
            frame_camera: [0.; 16],
            origin: None,
            generation: 1,
            resource: 0,
            presented: PresentedTransform::default(),
            presented_occluder_count: 0,
            uniforms,
            bind_group,
            selection_flags,
            selectable: false,
            visible: true,
            opacity: opacity.clamp(0., 1.),
            emissive: false,
            surface_style: SurfaceStyle::Mesh,
        };
        self.remove_layer(id)?;
        self.layers.push(layer);
        self.layers
            .sort_by_key(|layer| (layer.depth_group, layer.id));
        self.vertex_allocations = self.vertex_allocations.saturating_add(1);
        Ok(())
    }

    pub fn set_instance_tiles(&mut self, id: u32, source_ids: &[u32]) -> Result<u32, JsValue> {
        self.ensure_device()?;
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown overview layer"))?;
        let instances = layer
            .instances
            .as_mut()
            .ok_or_else(|| error("Layer is not an overview instance layer"))?;
        if instances.update(source_ids).map_err(error)? {
            self.queue.write_buffer(
                &layer.selection_flags,
                0,
                bytemuck::cast_slice(instances.flags()),
            );
        }
        let count = instances.visible();
        // Masked boxes still run the vertex shader; statistics report that
        // submitted work separately from the enabled instance count.
        layer.draw_vertex_count = if count == 0 {
            0
        } else {
            instances.total() * CUBE_VERTEX_COUNT
        };
        Ok(count)
    }

    pub fn upload_cpu_instances_v2(
        &mut self,
        id: u32,
        owner: &crate::instances::CpuInstancesV2,
        opacity: f32,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if owner.count() == 0 {
            return self.remove_layer(id);
        }
        if !opacity.is_finite()
            || owner.byte_length() as u64 > self.device.limits().max_buffer_size
            || owner.count() > u32::MAX as usize / CUBE_VERTEX_COUNT as usize
        {
            return Err(error("V2 overview instances exceed device limits"));
        }
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Compacted national building instances"),
                contents: bytemuck::cast_slice(owner.instances()),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
        let uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("V2 overview settings"),
            size: LAYER_SETTINGS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_uniforms = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("V2 tile camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let selection_flags = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Unused V2 selection binding"),
                contents: bytemuck::bytes_of(&0u32),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let bind_group = layer_bind_group(
            &self.device,
            &self.layer_layout,
            &camera_uniforms,
            &uniforms,
            &selection_flags,
        );
        if self.cube.is_none() {
            self.cube = Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Shared overview cube"),
                        contents: bytemuck::cast_slice(&crate::instances::cube_vertices()),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            );
        }
        let count = owner.count() as u32;
        let layer = RenderLayer {
            id,
            depth_group: id,
            occluder: false,
            in_view: true,
            bounds: owner.bounds(),
            last_settings: UniformCache::default(),
            vertices,
            indices: None,
            vertex_count: count * CUBE_VERTEX_COUNT,
            draw_vertex_count: count * CUBE_VERTEX_COUNT,
            instances: None,
            v2_instances: Some(count),
            camera_uniforms,
            last_camera: UniformCache::default(),
            frame_camera: [0.; 16],
            origin: None,
            generation: 1,
            resource: 0,
            presented: PresentedTransform::default(),
            presented_occluder_count: 0,
            uniforms,
            bind_group,
            selection_flags,
            selectable: false,
            visible: true,
            opacity: opacity.clamp(0., 1.),
            emissive: false,
            surface_style: SurfaceStyle::Mesh,
        };
        self.remove_layer(id)?;
        self.layers.push(layer);
        self.layers
            .sort_by_key(|layer| (layer.depth_group, layer.id));
        self.vertex_allocations = self.vertex_allocations.saturating_add(1);
        Ok(())
    }

    /// Admission changes reuse existing GPU storage. The original source chunk
    /// limit constrains geometric growth, matching the runtime's reservation.
    pub fn update_cpu_instances_v2(
        &mut self,
        id: u32,
        owner: &crate::instances::CpuInstancesV2,
        opacity: f32,
        max_capacity_bytes: u32,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if owner.count() == 0 {
            return self.remove_layer(id);
        }
        let needed = owner.byte_length() as u64;
        let maximum = (max_capacity_bytes as u64)
            .min(4 * 1024 * 1024)
            .min(self.device.limits().max_buffer_size)
            / 4
            * 4;
        if !opacity.is_finite()
            || needed > maximum
            || owner.count() > u32::MAX as usize / CUBE_VERTEX_COUNT as usize
        {
            return Err(error(
                "V2 update exceeds the reserved source chunk capacity",
            ));
        }
        let Some(layer) = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id && layer.v2_instances.is_some())
        else {
            return self.upload_cpu_instances_v2(id, owner, opacity);
        };
        let bytes = bytemuck::cast_slice(owner.instances());
        if needed <= layer.vertices.size() {
            self.queue.write_buffer(&layer.vertices, 0, bytes);
            self.reused_writes = self.reused_writes.saturating_add(1);
        } else {
            let capacity = needed
                .max(layer.vertices.size().saturating_mul(2))
                .min(maximum);
            let vertices = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Growing admitted national instances"),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&vertices, 0, bytes);
            layer.vertices.destroy();
            layer.vertices = vertices;
            self.vertex_allocations = self.vertex_allocations.saturating_add(1);
        }
        let count = owner.count() as u32;
        layer.v2_instances = Some(count);
        layer.vertex_count = count * CUBE_VERTEX_COUNT;
        layer.draw_vertex_count = layer.vertex_count;
        layer.bounds = owner.bounds();
        layer.opacity = opacity.clamp(0., 1.);
        layer.in_view = true;
        layer.generation = layer.generation.wrapping_add(1);
        Ok(())
    }

    pub fn set_layer_origin(&mut self, id: u32, x: f64, y: f64) -> Result<(), JsValue> {
        self.ensure_device()?;
        if [x, y]
            .iter()
            .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
        {
            return Err(error("Invalid normalized Mercator tile origin"));
        }
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        if layer.origin != Some([x, y]) {
            layer.origin = Some([x, y]);
            layer.generation = layer.generation.wrapping_add(1);
            layer.bind_group = layer_bind_group(
                &self.device,
                &self.layer_layout,
                &layer.camera_uniforms,
                &layer.uniforms,
                &layer.selection_flags,
            );
        }
        Ok(())
    }

    pub fn update_layer(
        &mut self,
        id: u32,
        values: &[f32],
        opacity: f32,
        emissive: bool,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        if values.is_empty() {
            return self.remove_layer(id);
        }
        let needed = self.validate_mesh(values, opacity)?;
        if self.layers.iter().any(|layer| {
            layer.id == id
                && (layer.instances.is_some()
                    || layer.v2_instances.is_some()
                    || layer.indices.is_some())
        }) {
            return self.upload_layer(id, values, opacity, emissive);
        }
        let Some(layer) = self.layers.iter_mut().find(|layer| layer.id == id) else {
            return self.upload_layer(id, values, opacity, emissive);
        };
        let packed = crate::vertex::pack(values).map_err(error)?;
        let bytes = bytemuck::cast_slice(&packed);
        if needed <= layer.vertices.size() {
            self.queue.write_buffer(&layer.vertices, 0, bytes);
            self.reused_writes = self.reused_writes.saturating_add(1);
        } else {
            // Grow geometrically to avoid allocation on every appended segment,
            // while respecting the device limit and queue's four-byte alignment.
            let limit = self.device.limits().max_buffer_size / 4 * 4;
            let capacity = needed
                .max(layer.vertices.size().saturating_mul(2))
                .min(limit);
            let vertices = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Dynamic layer geometry"),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&vertices, 0, bytes);
            layer.vertices.destroy();
            layer.vertices = vertices;
            self.vertex_allocations = self.vertex_allocations.saturating_add(1);
        }
        let count = (values.len() / 10) as u32;
        layer.vertex_count = count;
        layer.draw_vertex_count = count;
        layer.bounds = crate::render_plan::Bounds::from_mesh(values);
        layer.opacity = opacity.clamp(0.0, 1.0);
        layer.emissive = emissive;
        layer.generation = layer.generation.wrapping_add(1);
        layer.resource = 0;
        Ok(())
    }

    pub fn remove_layer(&mut self, id: u32) -> Result<(), JsValue> {
        self.ensure_device()?;
        if let Some(index) = self.layers.iter().position(|layer| layer.id == id) {
            let layer = self.layers.remove(index);
            layer.vertices.destroy();
            if let Some(indices) = layer.indices {
                indices.destroy();
            }
            layer.camera_uniforms.destroy();
            layer.uniforms.destroy();
            layer.selection_flags.destroy();
        }
        Ok(())
    }

    pub fn set_selected_features(&mut self, ids: &[u32]) -> Result<(), JsValue> {
        self.ensure_device()?;
        if ids.iter().any(|id| *id as usize >= SELECTION_CAPACITY) {
            return Err(error("Selected building ID exceeds capacity"));
        }
        self.selected_features = ids.to_vec();
        if self.layers.iter().any(|layer| layer.id == 10) {
            self.set_layer_selected_features(10, ids)?;
        }
        Ok(())
    }

    // IDs are local to this mesh tile. The same feature number in another tile
    // has its own flags, avoiding a city-wide selection array and collisions.
    pub fn set_layer_selected_features(&mut self, id: u32, ids: &[u32]) -> Result<(), JsValue> {
        self.ensure_device()?;
        if ids
            .iter()
            .any(|feature| *feature as usize >= SELECTION_CAPACITY)
        {
            return Err(error("Selected tile feature ID exceeds capacity"));
        }
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        if layer.instances.is_some() || layer.v2_instances.is_some() {
            return Err(error(
                "Overview layers do not have individual selection flags",
            ));
        }
        // Disable the fragment shader lookup on clear. The next nonempty
        // selection always replaces the entire mask before enabling it.
        if ids.is_empty() {
            layer.selectable = false;
            return Ok(());
        }
        let mut flags = vec![0u32; SELECTION_CAPACITY];
        for feature in ids {
            flags[*feature as usize] = 1;
        }
        let bytes = bytemuck::cast_slice(&flags);
        self.queue.write_buffer(&layer.selection_flags, 0, bytes);
        layer.selectable = true;
        Ok(())
    }

    pub fn set_layer_group(&mut self, id: u32, group: u32) -> Result<(), JsValue> {
        self.ensure_device()?;
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        if layer.depth_group != group {
            layer.depth_group = group;
            self.layers
                .sort_by_key(|layer| (layer.depth_group, layer.id));
        }
        Ok(())
    }

    pub fn set_layer_occluder(&mut self, id: u32, enabled: bool) -> Result<(), JsValue> {
        self.ensure_device()?;
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        layer.occluder = enabled;
        Ok(())
    }

    pub fn set_layer_visible(&mut self, id: u32, visible: bool) -> Result<(), JsValue> {
        self.ensure_device()?;
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        layer.visible = visible;
        layer.invalidate_unpainted_pick();
        Ok(())
    }

    pub fn set_layer_opacity(&mut self, id: u32, opacity: f32) -> Result<(), JsValue> {
        self.ensure_device()?;
        if !opacity.is_finite() {
            return Err(error("Invalid layer opacity"));
        }
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        layer.opacity = opacity.clamp(0.0, 1.0);
        layer.invalidate_unpainted_pick();
        Ok(())
    }

    pub fn set_layer_surface_style(
        &mut self,
        id: u32,
        vertex_limit: u32,
        slope: bool,
    ) -> Result<(), JsValue> {
        self.ensure_device()?;
        let layer = self
            .layers
            .iter_mut()
            .find(|layer| layer.id == id)
            .ok_or_else(|| error("Unknown layer"))?;
        if layer.instances.is_some() || layer.v2_instances.is_some() {
            return Err(error(
                "Overview layers do not support terrain surface styles",
            ));
        }
        layer.draw_vertex_count = vertex_limit.min(layer.vertex_count) / 3 * 3;
        layer.surface_style = if slope {
            SurfaceStyle::Slope
        } else {
            SurfaceStyle::Elevation
        };
        Ok(())
    }

    pub fn set_sample_count(&mut self, sample_count: u32) -> Result<(), JsValue> {
        self.ensure_device()?;
        if sample_count != 1 && sample_count != 4 {
            return Err(error("Map samples must be 1 or 4"));
        }
        if sample_count == self.sample_count {
            return Ok(());
        }
        let pipeline = pipeline_with_layout(
            &self.device,
            self.config.format,
            sample_count,
            &self.layer_layout,
            false,
        );
        let instance_pipeline = pipeline_with_layout(
            &self.device,
            self.config.format,
            sample_count,
            &self.layer_layout,
            true,
        );
        let instance_v2_pipeline = instance_v2_pipeline_with_layout(
            &self.device,
            self.config.format,
            sample_count,
            &self.layer_layout,
        );
        // Explicit bindings are shared by both formats and MSAA variants.
        self.pipeline = pipeline;
        self.instance_pipeline = instance_pipeline;
        self.instance_v2_pipeline = instance_v2_pipeline;
        self.depth = attachment(&self.device, &self.config, true, sample_count);
        self.color = if sample_count == 4 {
            Some(attachment(&self.device, &self.config, false, sample_count))
        } else {
            None
        };
        self.sample_count = sample_count;
        Ok(())
    }

    pub fn max_texture_dimension(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn is_device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Acquire)
    }

    pub fn dispose(&self) {
        // Invalidate immediately; the browser's device.lost promise resolves later.
        self.device_lost.store(true, Ordering::Release);
        self.device.destroy();
    }

    /// True when the last presented frame submitted a drawable layer.
    pub fn has_submitted_work(&self) -> bool {
        self.last_submitted_work
    }

    pub fn stats(&self) -> Vec<u32> {
        let bytes = self.layers.iter().fold(
            self.cube.as_ref().map_or(0, wgpu::Buffer::size),
            |sum, layer| {
                sum.saturating_add(layer.vertices.size())
                    .saturating_add(layer.indices.as_ref().map_or(0, wgpu::Buffer::size))
            },
        );
        let total = self.layers.iter().fold(0u64, |sum, layer| {
            sum.saturating_add(layer.vertex_count as u64)
        });
        let visible = self.layers.iter().filter(|layer| layer.drawable());
        let drawn = visible.clone().fold(0u64, |sum, layer| {
            sum.saturating_add(layer.draw_vertex_count as u64)
        });
        let clamp = |value: u64| value.min(u32::MAX as u64) as u32;
        vec![
            clamp(bytes),
            clamp(total),
            clamp(drawn),
            clamp(self.layers.len() as u64),
            clamp(visible.count() as u64),
            self.sample_count,
            clamp(self.vertex_allocations),
            clamp(self.reused_writes),
            clamp(
                self.layers
                    .iter()
                    .map(|layer| CAMERA_BYTES + LAYER_SETTINGS_BYTES + layer.selection_flags.size())
                    .sum(),
            ),
            clamp(
                self.config.width as u64
                    * self.config.height as u64
                    * 4
                    * (self.sample_count as u64)
                    * (1 + u64::from(self.color.is_some())),
            ),
            self.last_passes,
            self.last_culled,
            self.last_uniform_bytes,
            clamp(
                self.layers
                    .iter()
                    .map(|layer| {
                        layer
                            .instances
                            .as_ref()
                            .map_or(0, |instances| instances.total() as u64)
                            + layer.v2_instances.unwrap_or(0) as u64
                    })
                    .sum(),
            ),
            clamp(
                self.layers
                    .iter()
                    .filter(|layer| layer.drawable())
                    .map(|layer| {
                        layer
                            .instances
                            .as_ref()
                            .map_or(0, |instances| instances.visible() as u64)
                            + layer.v2_instances.unwrap_or(0) as u64
                    })
                    .sum(),
            ),
        ]
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if self.is_device_lost() {
            return;
        }
        let limit = self.device.limits().max_texture_dimension_2d;
        let width = width.clamp(1, limit);
        let height = height.clamp(1, limit);
        if width == self.config.width && height == self.config.height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.last_camera = None;
        for layer in &mut self.layers {
            layer.presented.clear();
            layer.presented_occluder_count = 0;
        }
        self.surface.configure(&self.device, &self.config);
        self.depth = attachment(&self.device, &self.config, true, self.sample_count);
        self.color = if self.sample_count == 4 {
            Some(attachment(
                &self.device,
                &self.config,
                false,
                self.sample_count,
            ))
        } else {
            None
        };
    }

    pub fn render_map(&mut self, matrix: &[f64], lon: f64, lat: f64) -> Result<bool, JsValue> {
        let local = crate::geo_core::camera_matrix(matrix, lon, lat).map_err(error)?;
        let mut values = [0.; 20];
        values[..16].copy_from_slice(&local);
        self.render(&values)
    }
    pub fn pick_cpu(
        &self,
        mesh: &mut crate::CpuMesh,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Vec<f64> {
        self.last_camera
            .map_or_else(Vec::new, |m| mesh.pick(&m[..16], x, y, width, height))
    }
    pub fn pick_layer_cpu(
        &self,
        id: u32,
        mesh: &mut crate::CpuMesh,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Vec<f64> {
        if self.is_device_lost() {
            return Vec::new();
        }
        self.layers
            .iter()
            .find(|layer| layer.id == id && layer.paints_color())
            .and_then(|layer| layer.presented.matrix(layer.generation, mesh.resource_id()))
            .map_or_else(Vec::new, |m| mesh.pick(&m, x, y, width, height))
    }

    /// Whether a CPU pick at this point could hit the layer: its uploaded
    /// bounds, drawn with the last presented transform, cover the point. Lets
    /// the caller skip rebuilding a freed picking mesh for layers elsewhere.
    pub fn layer_may_pick(&self, id: u32, x: f64, y: f64, width: f64, height: f64) -> bool {
        if self.is_device_lost() {
            return false;
        }
        self.layers
            .iter()
            .find(|layer| layer.id == id && layer.paints_color())
            .and_then(|layer| {
                let matrix = layer.presented.matrix(layer.generation, layer.resource)?;
                Some(crate::cpu_mesh::bounds_may_cover(
                    layer.bounds,
                    &matrix,
                    [x, y],
                    [width, height],
                ))
            })
            .unwrap_or(false)
    }

    /// Query the same indexed surface and depth range as the last successful
    /// scene submission. Alpha-zero occluders and skirts still write depth.
    pub fn pick_occluder_depth(
        &self,
        id: u32,
        mesh: &crate::CpuMesh,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Option<f64> {
        if self.is_device_lost() {
            return None;
        }
        let layer = self.layers.iter().find(|layer| {
            layer.id == id
                && layer.presented_occluder_count > 0
                && layer.instances.is_none()
                && layer.v2_instances.is_none()
        })?;
        let matrix = layer
            .presented
            .matrix(layer.generation, mesh.resource_id())?;
        mesh.nearest_depth(
            &matrix,
            [x, y],
            [width, height],
            layer.presented_occluder_count as usize,
        )
    }
    pub fn render_view(&mut self, matrix: &[f64]) -> Result<bool, JsValue> {
        // Validate before touching the surface or any uniform cache.
        tile_camera(matrix, [0., 0.]).map_err(error)?;
        if self.layers.iter().any(|layer| layer.origin.is_none()) {
            return Err(error(
                "National layers require a tile origin before rendering",
            ));
        }
        let values = [0.; 20];
        self.render_internal(&values, Some(matrix))
    }
    pub fn render(&mut self, values: &[f32]) -> Result<bool, JsValue> {
        self.render_internal(values, None)
    }
}
impl MapRenderer {
    fn render_internal(&mut self, values: &[f32], world: Option<&[f64]>) -> Result<bool, JsValue> {
        self.ensure_device()?;
        if values.len() != 20 || values.iter().any(|v| !v.is_finite()) {
            return Err(error("Invalid camera settings"));
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(false);
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(false);
            }
            _ => {
                return Err(error(
                    "3D 지도 연결이 끊겼습니다. 3D 화면을 다시 연결해 주세요.",
                ));
            }
        };
        self.last_uniform_bytes = 0;
        self.last_culled = 0;
        self.last_passes = 0;
        let matrix: [f32; 16] = values[..16].try_into().unwrap();
        if world.is_none()
            && let Some(camera) = self.camera_cache.changed(matrix)
        {
            self.queue
                .write_buffer(&self.camera_uniforms, 0, bytemuck::cast_slice(&camera));
            self.last_uniform_bytes += CAMERA_BYTES as u32;
        }
        for layer in &mut self.layers {
            if !layer.has_draw_content() {
                layer.in_view = false;
                continue;
            }
            layer.frame_camera = if let Some(world) = world {
                tile_camera(world, layer.origin.unwrap_or([0., 0.])).map_err(error)?
            } else {
                matrix
            };
            layer.in_view = layer.bounds.in_frustum(&layer.frame_camera);
            if !layer.in_view {
                self.last_culled += 1;
                continue;
            }
            if let Some(camera) =
                (world.is_some() || layer.origin.is_some() || layer.v2_instances.is_some())
                    .then(|| layer.last_camera.changed(layer.frame_camera))
                    .flatten()
            {
                self.queue
                    .write_buffer(&layer.camera_uniforms, 0, bytemuck::cast_slice(&camera));
                self.last_uniform_bytes += CAMERA_BYTES as u32;
            }
            let settings = [
                if layer.visible { layer.opacity } else { 0.0 },
                f32::from(layer.emissive),
                f32::from(layer.selectable),
                f32::from(layer.surface_style as u8),
            ];
            if let Some(settings) = layer.last_settings.changed(settings) {
                self.queue
                    .write_buffer(&layer.uniforms, 0, bytemuck::cast_slice(&settings));
                self.last_uniform_bytes += LAYER_SETTINGS_BYTES as u32;
            }
        }
        let view = frame.texture.create_view(&Default::default());
        let color_view = self.color.as_ref().unwrap_or(&view);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Map frame"),
            });
        // One pass per depth group, never per tile. Terrain and buildings belong
        // to the same scene; explicit subway overlays retain a separate group.
        for scene in scene_passes(
            &self.layers,
            |layer| layer.depth_group,
            RenderLayer::drawable,
        ) {
            let policy = PassPolicy::scene(self.sample_count, scene.first, scene.last);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Scene depth group"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: policy.resolve.then_some(&view),
                    ops: policy.color,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: policy.depth,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            self.last_passes += 1;
            let mut current_pipeline = None;
            for layer in scene.layers.iter().filter(|layer| layer.drawable()) {
                let pipeline = if layer.instances.is_some() {
                    &self.instance_pipeline
                } else if layer.v2_instances.is_some() {
                    &self.instance_v2_pipeline
                } else {
                    &self.pipeline
                };
                if current_pipeline.is_none_or(|current| !std::ptr::eq(current, pipeline)) {
                    pass.set_pipeline(pipeline);
                    current_pipeline = Some(pipeline);
                }
                pass.set_bind_group(0, &layer.bind_group, &[]);
                if let Some(instances) = &layer.instances {
                    pass.set_vertex_buffer(0, self.cube.as_ref().unwrap().slice(..));
                    pass.set_vertex_buffer(1, layer.vertices.slice(..));
                    pass.draw(0..CUBE_VERTEX_COUNT, 0..instances.total());
                } else if let Some(count) = layer.v2_instances {
                    pass.set_vertex_buffer(0, self.cube.as_ref().unwrap().slice(..));
                    pass.set_vertex_buffer(1, layer.vertices.slice(..));
                    pass.draw(0..CUBE_VERTEX_COUNT, 0..count);
                } else {
                    pass.set_vertex_buffer(0, layer.vertices.slice(..));
                    if let Some(indices) = &layer.indices {
                        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..layer.draw_vertex_count, 0, 0..1);
                    } else {
                        pass.draw(0..layer.draw_vertex_count, 0..1);
                    }
                }
            }
        }
        let has_work = self.last_passes != 0;
        // The last drawable group resolves MSAA. An empty frame still clears
        // the previous overlay, with exactly one pass and no depth attachment.
        if !has_work {
            let policy = PassPolicy::empty(self.sample_count);
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Empty map frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: policy.resolve.then_some(&view),
                    ops: policy.color,
                })],
                ..Default::default()
            });
            self.last_passes += 1;
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        self.last_submitted_work = has_work;
        // Picking follows the overlay actually presented, including when a
        // newer camera frame times out or its surface needs reconfiguration.
        self.last_camera = if world.is_none() {
            Some(values.try_into().unwrap())
        } else {
            None
        };
        for layer in &mut self.layers {
            let drawable = layer.drawable();
            layer.presented_occluder_count = if drawable && layer.occluder {
                layer.draw_vertex_count
            } else {
                0
            };
            if drawable && (layer.paints_color() || layer.presented_occluder_count > 0) {
                layer
                    .presented
                    .present(layer.generation, layer.resource, layer.frame_camera);
            } else {
                layer.presented.clear();
            }
        }
        Ok(true)
    }
}

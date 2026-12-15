pub mod frame_uniforms;
pub mod geo_core;
pub mod pass_plan;
pub use geo_core::{
    GroundField, TileIndex, building_view_policy, compose_camera, coverage_mask, local_coordinates,
};
pub mod cpu_mesh;
mod terrain_geometry;
pub mod vertex;
pub use cpu_mesh::CpuMesh;
pub mod footprint_codec;
pub mod footprints;
pub use footprints::FootprintMesh;
pub mod instances;
pub use instances::{CpuInstances, CpuInstancesV2};
pub mod korea_runtime;
pub use korea_runtime::{KoreaRuntime, lng_lat_from_mercator, mercator_from_lng_lat};
pub mod korea_ground;
pub use korea_ground::GroundAtlas;
pub mod gpu_pipeline;
pub mod render_plan;
#[cfg(target_arch = "wasm32")]
mod renderer;
#[cfg(target_arch = "wasm32")]
pub use renderer::*;
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn wasm_memory_bytes() -> u32 {
    use wasm_bindgen::JsCast;
    wasm_bindgen::memory()
        .unchecked_into::<js_sys::WebAssembly::Memory>()
        .buffer()
        .unchecked_into::<js_sys::ArrayBuffer>()
        .byte_length()
}

pub mod geo_core;
pub mod frame_uniforms;
pub mod pass_plan;
pub use geo_core::{GroundField,TileIndex,local_coordinates,compose_camera,coverage_mask,building_view_policy};
pub mod cpu_mesh;
pub mod vertex;
pub use cpu_mesh::CpuMesh;
pub mod instances;
pub use instances::CpuInstances;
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
    wasm_bindgen::memory().unchecked_into::<js_sys::WebAssembly::Memory>().buffer().unchecked_into::<js_sys::ArrayBuffer>().byte_length()
}

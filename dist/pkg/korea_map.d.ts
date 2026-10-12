/* tslint:disable */
/* eslint-disable */

export class CpuInstances {
    free(): void;
    [Symbol.dispose](): void;
    byte_length(): number;
    count(): number;
    cpu_bytes(): number;
    constructor(bytes: Uint8Array, expected_bytes: number, expected_count: number, max_bytes: number);
}

export class CpuMesh {
    free(): void;
    [Symbol.dispose](): void;
    byte_length(): number;
    cpu_bytes(): number;
    length(): number;
    constructor(values: Float32Array, expected_bytes: number, expected_vertices: number, max_bytes: number, ids: Uint32Array);
    /**
     * Result pairs are [ID, nearest WebGPU depth]. All overlapping IDs remain.
     */
    pick(matrix: Float32Array, x: number, y: number, width: number, height: number): Float64Array;
    pick_stats(): Uint32Array;
}

export class GroundField {
    free(): void;
    [Symbol.dispose](): void;
    cpu_bytes(): number;
    local(x: number, z: number): number | undefined;
    constructor(values: Float32Array, rows: number, step: number, extent: number, lon: number, lat: number);
    sample(lon: number, lat: number): number | undefined;
}

export class MapRenderer {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    static create(canvas: HTMLCanvasElement): Promise<MapRenderer>;
    dispose(): void;
    is_device_lost(): boolean;
    max_texture_dimension(): number;
    pick_cpu(mesh: CpuMesh, x: number, y: number, width: number, height: number): Float64Array;
    remove_layer(id: number): void;
    render(values: Float32Array): boolean;
    render_map(matrix: Float64Array, lon: number, lat: number): boolean;
    resize(width: number, height: number): void;
    set_instance_tiles(id: number, source_ids: Uint32Array): number;
    set_layer_group(id: number, group: number): void;
    set_layer_occluder(id: number, enabled: boolean): void;
    set_layer_opacity(id: number, opacity: number): void;
    set_layer_selected_features(id: number, ids: Uint32Array): void;
    set_layer_surface_style(id: number, vertex_limit: number, slope: boolean): void;
    set_layer_visible(id: number, visible: boolean): void;
    set_sample_count(sample_count: number): void;
    set_selected_features(ids: Uint32Array): void;
    stats(): Uint32Array;
    update_layer(id: number, values: Float32Array, opacity: number, emissive: boolean): void;
    upload_cpu_instances(id: number, owner: CpuInstances, opacity: number): void;
    upload_cpu_layer(id: number, mesh: CpuMesh, opacity: number, emissive: boolean): void;
    upload_layer(id: number, values: Float32Array, opacity: number, emissive: boolean): void;
}

export class TileIndex {
    free(): void;
    [Symbol.dispose](): void;
    cpu_bytes(): number;
    constructor(bounds: Float64Array, keys: string[]);
    visible(view: Float64Array, x: number, z: number): Uint32Array;
}

/**
 * Low two bits select terrain LOD (coarse/medium/fine); bit two enables
 * detailed building tiles. Overview buildings remain independent of this bit.
 */
export function building_view_policy(zoom: number, buildings_enabled: boolean): number;

export function compose_camera(matrix: Float64Array, lon: number, lat: number): Float32Array;

export function coverage_mask(buildings: Float64Array, terrain: Float64Array): Uint8Array;

export function local_coordinates(lon: number, lat: number, origin_lon: number, origin_lat: number): Float64Array;

export function wasm_memory_bytes(): number;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_cpuinstances_free: (a: number, b: number) => void;
    readonly __wbg_cpumesh_free: (a: number, b: number) => void;
    readonly __wbg_groundfield_free: (a: number, b: number) => void;
    readonly __wbg_maprenderer_free: (a: number, b: number) => void;
    readonly __wbg_tileindex_free: (a: number, b: number) => void;
    readonly building_view_policy: (a: number, b: number) => [number, number, number];
    readonly compose_camera: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly coverage_mask: (a: number, b: number, c: number, d: number) => [number, number];
    readonly cpuinstances_byte_length: (a: number) => number;
    readonly cpuinstances_count: (a: number) => number;
    readonly cpuinstances_cpu_bytes: (a: number) => number;
    readonly cpuinstances_new: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly cpumesh_byte_length: (a: number) => number;
    readonly cpumesh_cpu_bytes: (a: number) => number;
    readonly cpumesh_length: (a: number) => number;
    readonly cpumesh_new: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly cpumesh_pick: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly cpumesh_pick_stats: (a: number) => [number, number];
    readonly groundfield_cpu_bytes: (a: number) => number;
    readonly groundfield_local: (a: number, b: number, c: number) => [number, number];
    readonly groundfield_new: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly groundfield_sample: (a: number, b: number, c: number) => [number, number];
    readonly local_coordinates: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly maprenderer_create: (a: any) => any;
    readonly maprenderer_dispose: (a: number) => void;
    readonly maprenderer_is_device_lost: (a: number) => number;
    readonly maprenderer_max_texture_dimension: (a: number) => number;
    readonly maprenderer_pick_cpu: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly maprenderer_remove_layer: (a: number, b: number) => [number, number];
    readonly maprenderer_render: (a: number, b: number, c: number) => [number, number, number];
    readonly maprenderer_render_map: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly maprenderer_resize: (a: number, b: number, c: number) => void;
    readonly maprenderer_set_instance_tiles: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly maprenderer_set_layer_group: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_layer_occluder: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_layer_opacity: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_layer_selected_features: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_set_layer_surface_style: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_set_layer_visible: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_sample_count: (a: number, b: number) => [number, number];
    readonly maprenderer_set_selected_features: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_stats: (a: number) => [number, number];
    readonly maprenderer_update_layer: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly maprenderer_upload_cpu_instances: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_upload_cpu_layer: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly maprenderer_upload_layer: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly tileindex_cpu_bytes: (a: number) => number;
    readonly tileindex_new: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly tileindex_visible: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly wasm_memory_bytes: () => number;
    readonly wasm_bindgen__convert__closures_____invoke__h0c2763978005ce60: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen__convert__closures_____invoke__h42ce7dfe5b11e720: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen__convert__closures_____invoke__h42ce7dfe5b11e720_49: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen__convert__closures_____invoke__h42ce7dfe5b11e720_50: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen__convert__closures_____invoke__hd23dfb0583d52efd: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen__convert__closures_____invoke__h00ade1c8e5931b54: (a: number, b: number, c: any) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_destroy_closure: (a: number, b: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;

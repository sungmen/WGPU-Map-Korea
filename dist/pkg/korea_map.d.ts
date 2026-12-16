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

export class CpuInstancesV2 {
    free(): void;
    [Symbol.dispose](): void;
    byte_length(): number;
    count(): number;
    cpu_bytes(): number;
    constructor(bytes: Uint8Array, expected_bytes: number, expected_count: number, max_bytes: number);
    /**
     * Compaction occurs before upload, so excluded boxes submit no vertices.
     * An empty admitted set is valid and removes its GPU layer.
     */
    select_indices(indices: Uint32Array): CpuInstancesV2;
}

export class CpuMesh {
    free(): void;
    [Symbol.dispose](): void;
    byte_length(): number;
    cpu_bytes(): number;
    feature_ids(): Uint32Array;
    static from_indexed_packed(bytes: Uint8Array, expected_bytes: number, expected_vertices: number, max_bytes: number, ids: Uint32Array, indices: Uint32Array): CpuMesh;
    /**
     * Indexed terrain keeps its first grid vertices visible and its appended
     * edge skirts depth-only. This uses the spare packed normal component,
     * preserving the 28-byte GPU and downloaded vertex contracts. The tile
     * origin converts Mercator height to physical metres for the surface tint.
     */
    static from_indexed_surface(bytes: Uint8Array, expected_bytes: number, expected_vertices: number, max_bytes: number, ids: Uint32Array, indices: Uint32Array, surface_vertex_count: number, origin_z: number): CpuMesh;
    /**
     * V2 download layout: position xyz, color rgb (six Float32), feature Uint32.
     * Normals are derived in Rust, keeping browser adapters out of geometry work.
     */
    static from_packed(bytes: Uint8Array, expected_bytes: number, expected_vertices: number, max_bytes: number, ids: Uint32Array): CpuMesh;
    /**
     * Build the same indexed surface and skirts as the terrain packager.
     */
    static from_terrain_grid(heights: Float32Array, validity: Uint8Array, origin_z: number, side: number, expected_indices: number, expected_bytes: number): CpuMesh;
    index_count(): number;
    /**
     * The identity a renderer layer records on upload. Picking answers only
     * for the mesh with this identity.
     */
    layer_resource(): number;
    length(): number;
    constructor(values: Float32Array, expected_bytes: number, expected_vertices: number, max_bytes: number, ids: Uint32Array);
    /**
     * Result pairs are [ID, nearest WebGPU depth]. All overlapping IDs remain.
     */
    pick(matrix: Float32Array, x: number, y: number, width: number, height: number): Float64Array;
    pick_stats(): Uint32Array;
    /**
     * Uniform unit conversion for legacy Seoul geometry such as subway tubes.
     * Native Rust owns the coordinate update and all picking-bound invalidation.
     */
    scale_mercator(scale: number): void;
    vertex_count(): number;
}

export class FootprintMesh {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    anchored_cpu_limit(): number;
    byte_length(): number;
    count(): number;
    cpu_bytes(): number;
    static from_packed(bytes: Uint8Array, indices: Uint32Array, metadata: string, max_bytes: number): FootprintMesh;
}

export class GroundAtlas {
    free(): void;
    [Symbol.dispose](): void;
    anchor_footprints(owner: FootprintMesh, admitted: Uint32Array, roof_only: Uint8Array, origin_x: number, origin_z: number): CpuMesh;
    /**
     * The ground state anchoring sees: the sampling generation, or -1 while
     * terrain is off and footprints stand on flat ground.
     */
    anchor_generation(): number;
    /**
     * The visible terrain supplies the ground Y for each corner. In flat mode
     * the floor is zero and the roof uses the building's physical thickness.
     */
    anchor_selected(owner: CpuInstancesV2, indices: Uint32Array, min_heights: Float64Array, roof_heights: Float64Array, origin_x: number, origin_z: number): CpuInstancesV2;
    cpu_bytes(): number;
    generation(): number;
    insert(key: string, values: Float32Array, valid: Uint8Array, origin_x: number, origin_z: number, side: number): number;
    constructor();
    /**
     * Rebuild a footprint mesh the browser uploaded and then freed, so a click
     * can pick against it. Anchoring is deterministic: the same owner,
     * admission, roof flags, origin and ground generation give the same
     * geometry. The caller passes those inputs, and the uploaded mesh's
     * `layer_resource`, which the rebuilt mesh takes.
     */
    reanchor_footprints(owner: FootprintMesh, admitted: Uint32Array, roof_only: Uint8Array, origin_x: number, origin_z: number, generation: number, layer_resource: number): CpuMesh;
    remove(key: string): void;
    sample_ground(lon: number, lat: number): number | undefined;
    sample_mercator(x: number, z: number): number | undefined;
    set_active(keys: string[]): boolean;
    set_terrain_enabled(enabled: boolean): void;
}

export class GroundField {
    free(): void;
    [Symbol.dispose](): void;
    cpu_bytes(): number;
    local(x: number, z: number): number | undefined;
    constructor(values: Float32Array, rows: number, step: number, extent: number, lon: number, lat: number);
    sample(lon: number, lat: number): number | undefined;
}

export class KoreaRuntime {
    free(): void;
    [Symbol.dispose](): void;
    admit_overview_json(json: string, other_work: number): string;
    begin_decode(key: string): boolean;
    cancel_resource(key: string): void;
    /**
     * The adapter charges its owners separately from native candidate state.
     * Return the exact accounted bytes so a full-resource reservation is not
     * charged twice when footprint geometry and its compact cache are ready.
     */
    candidate_cpu_bytes(key: string): number;
    clear_selection(): void;
    /**
     * Call only after the adapter has destroyed the GPU layer and CPU owner.
     * Canonical selection is intentionally independent of resource lifetime.
     */
    evict_resource(key: string): void;
    /**
     * The adapter retains CPU owners and reuploads decodeReady entries after
     * acquiring a replacement device. No network request or selection reset.
     */
    gpu_reset(): void;
    mark_downloaded(key: string): void;
    mark_resource_failed(key: string, reason: string): void;
    /**
     * Report measured Rust ownership and uploaded geometry/index bytes. A
     * resource cannot exceed its reservation without another budget check.
     */
    mark_resource_ready(key: string, cpu_bytes: number, gpu_bytes: number): void;
    constructor();
    plan_view_json(json: string): string;
    /**
     * Packed 56-byte records are read here only to retain the small priority
     * metadata and actual displayed floor/roof. The owning CpuInstancesV2 is
     * held by the renderer adapter; admission returns its source indices.
     */
    register_candidates_json(json: string, packed: Uint8Array): number;
    register_ground(key: string, origin: Float64Array, bounds: Float64Array, values: Float32Array, validity: Uint8Array): void;
    register_manifest_json(json: string): void;
    /**
     * Install a verified page. `false` means the planner will retry it with
     * a larger reservation after reclaiming memory.
     */
    register_node_json(json: string): boolean;
    retry_failed(): void;
    /**
     * Lets one failed resource be requested again; the adapter calls this
     * after a delay, so a dropped connection heals without the retry button.
     * Branches that waited on a failed dependency are checked again on the
     * next plan and blocked again if another dependency is still failed.
     */
    retry_resource(key: string): void;
    /**
     * Samples only the surfaces submitted in the current render plan. Invalid
     * DSM cells remain missing; skirts never participate in ground sampling.
     */
    sample_ground_json(lon: number, lat: number): string;
    selection_json(): string;
    toggle_selection(global_id: string): boolean;
    unregister_candidates(key: string): void;
    /**
     * Compacted overview uploads change with the view while their full CPU
     * owners stay cached. The shared GPU cap includes this new allocation.
     */
    update_ready_gpu_bytes(key: string, gpu_bytes: number): void;
    usage_json(): string;
}

export class MapRenderer {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    static create(canvas: HTMLCanvasElement): Promise<MapRenderer>;
    dispose(): void;
    /**
     * True when the last presented frame submitted a drawable layer.
     */
    has_submitted_work(): boolean;
    is_device_lost(): boolean;
    /**
     * Whether a CPU pick at this point could hit the layer: its uploaded
     * bounds, drawn with the last presented transform, cover the point. Lets
     * the caller skip rebuilding a freed picking mesh for layers elsewhere.
     */
    layer_may_pick(id: number, x: number, y: number, width: number, height: number): boolean;
    max_texture_dimension(): number;
    pick_cpu(mesh: CpuMesh, x: number, y: number, width: number, height: number): Float64Array;
    pick_layer_cpu(id: number, mesh: CpuMesh, x: number, y: number, width: number, height: number): Float64Array;
    /**
     * Query the same indexed surface and depth range as the last successful
     * scene submission. Alpha-zero occluders and skirts still write depth.
     */
    pick_occluder_depth(id: number, mesh: CpuMesh, x: number, y: number, width: number, height: number): number | undefined;
    remove_layer(id: number): void;
    render(values: Float32Array): boolean;
    render_map(matrix: Float64Array, lon: number, lat: number): boolean;
    render_view(matrix: Float64Array): boolean;
    resize(width: number, height: number): void;
    set_instance_tiles(id: number, source_ids: Uint32Array): number;
    set_layer_group(id: number, group: number): void;
    set_layer_occluder(id: number, enabled: boolean): void;
    set_layer_opacity(id: number, opacity: number): void;
    set_layer_origin(id: number, x: number, y: number): void;
    set_layer_selected_features(id: number, ids: Uint32Array): void;
    set_layer_surface_style(id: number, vertex_limit: number, slope: boolean): void;
    set_layer_visible(id: number, visible: boolean): void;
    set_sample_count(sample_count: number): void;
    set_selected_features(ids: Uint32Array): void;
    stats(): Uint32Array;
    /**
     * Keep one vertex/index allocation per admitted polygon chunk. Capacity
     * is bounded by its original full mesh reservation, including roof-only LOD.
     */
    update_cpu_footprints(id: number, mesh: CpuMesh, opacity: number, max_vertex_bytes: number, max_index_bytes: number): void;
    /**
     * Admission changes reuse existing GPU storage. The original source chunk
     * limit constrains geometric growth, matching the runtime's reservation.
     */
    update_cpu_instances_v2(id: number, owner: CpuInstancesV2, opacity: number, max_capacity_bytes: number): void;
    update_layer(id: number, values: Float32Array, opacity: number, emissive: boolean): void;
    upload_cpu_instances(id: number, owner: CpuInstances, opacity: number): void;
    upload_cpu_instances_v2(id: number, owner: CpuInstancesV2, opacity: number): void;
    upload_cpu_layer(id: number, mesh: CpuMesh, opacity: number, emissive: boolean): void;
    upload_layer(id: number, values: Float32Array, opacity: number, emissive: boolean): void;
}

/**
 * One outline chunk rebuilt for the browser. Each buffer can be taken once;
 * the browser then decodes it exactly as it decodes a packed chunk.
 */
export class OutlineChunk {
    free(): void;
    [Symbol.dispose](): void;
    constructor(key: string, origin: Float64Array, bytes: Uint8Array);
    take_indices(): Uint32Array;
    take_instances(): Uint8Array;
    take_metadata(): string;
    take_vertices(): Uint8Array;
}

export class TileIndex {
    free(): void;
    [Symbol.dispose](): void;
    cpu_bytes(): number;
    constructor(bounds: Float64Array, keys: string[]);
    visible(view: Float64Array, x: number, z: number): Uint32Array;
    /**
     * Retain installed geometry across camera rotation inside a bounded
     * viewport margin. Browser callers still apply their byte/count caps to
     * this priority order. Ground may pass retained building rectangles as
     * support bounds so terrain coverage survives the same camera movement.
     */
    visible_stable(view: Float64Array, x: number, z: number, retained: Uint32Array, guard: number, support: Float64Array, prefetch_guard: boolean): Uint32Array;
}

/**
 * Low two bits select terrain LOD (coarse/medium/fine); bit two enables
 * detailed building tiles. Overview buildings remain independent of this bit.
 */
export function building_view_policy(zoom: number, buildings_enabled: boolean): number;

/**
 * Camera zoom noise may refine at the usual thresholds, but must move a
 * quarter zoom level back before an already displayed LOD becomes coarser.
 * The stateless legacy policy remains available for existing callers.
 */
export function building_view_policy_stable(zoom: number, buildings_enabled: boolean, previous: number): number;

export function compose_camera(matrix: Float64Array, lon: number, lat: number): Float32Array;

export function coverage_mask(buildings: Float64Array, terrain: Float64Array): Uint8Array;

export function lng_lat_from_mercator(x: number, y: number): Float64Array;

export function local_coordinates(lon: number, lat: number, origin_lon: number, origin_lat: number): Float64Array;

export function mercator_from_lng_lat(lon: number, lat: number): Float64Array;

export function wasm_memory_bytes(): number;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_cpuinstances_free: (a: number, b: number) => void;
    readonly __wbg_cpuinstancesv2_free: (a: number, b: number) => void;
    readonly __wbg_cpumesh_free: (a: number, b: number) => void;
    readonly __wbg_footprintmesh_free: (a: number, b: number) => void;
    readonly __wbg_groundatlas_free: (a: number, b: number) => void;
    readonly __wbg_groundfield_free: (a: number, b: number) => void;
    readonly __wbg_korearuntime_free: (a: number, b: number) => void;
    readonly __wbg_maprenderer_free: (a: number, b: number) => void;
    readonly __wbg_outlinechunk_free: (a: number, b: number) => void;
    readonly __wbg_tileindex_free: (a: number, b: number) => void;
    readonly building_view_policy: (a: number, b: number) => [number, number, number];
    readonly building_view_policy_stable: (a: number, b: number, c: number) => [number, number, number];
    readonly compose_camera: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly coverage_mask: (a: number, b: number, c: number, d: number) => [number, number];
    readonly cpuinstances_byte_length: (a: number) => number;
    readonly cpuinstances_count: (a: number) => number;
    readonly cpuinstances_cpu_bytes: (a: number) => number;
    readonly cpuinstances_new: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly cpuinstancesv2_byte_length: (a: number) => number;
    readonly cpuinstancesv2_count: (a: number) => number;
    readonly cpuinstancesv2_cpu_bytes: (a: number) => number;
    readonly cpuinstancesv2_new: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly cpuinstancesv2_select_indices: (a: number, b: number, c: number) => [number, number, number];
    readonly cpumesh_byte_length: (a: number) => number;
    readonly cpumesh_cpu_bytes: (a: number) => number;
    readonly cpumesh_feature_ids: (a: number) => [number, number];
    readonly cpumesh_from_indexed_packed: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => [number, number, number];
    readonly cpumesh_from_indexed_surface: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number) => [number, number, number];
    readonly cpumesh_from_packed: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly cpumesh_from_terrain_grid: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number, number];
    readonly cpumesh_index_count: (a: number) => number;
    readonly cpumesh_layer_resource: (a: number) => number;
    readonly cpumesh_length: (a: number) => number;
    readonly cpumesh_new: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly cpumesh_pick: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly cpumesh_pick_stats: (a: number) => [number, number];
    readonly cpumesh_scale_mercator: (a: number, b: number) => [number, number];
    readonly cpumesh_vertex_count: (a: number) => number;
    readonly footprintmesh_anchored_cpu_limit: (a: number) => number;
    readonly footprintmesh_byte_length: (a: number) => number;
    readonly footprintmesh_count: (a: number) => number;
    readonly footprintmesh_cpu_bytes: (a: number) => number;
    readonly footprintmesh_from_packed: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly groundatlas_anchor_footprints: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number, number];
    readonly groundatlas_anchor_generation: (a: number) => number;
    readonly groundatlas_anchor_selected: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number) => [number, number, number];
    readonly groundatlas_cpu_bytes: (a: number) => number;
    readonly groundatlas_generation: (a: number) => number;
    readonly groundatlas_insert: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number) => [number, number, number];
    readonly groundatlas_new: () => number;
    readonly groundatlas_reanchor_footprints: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number) => [number, number, number];
    readonly groundatlas_remove: (a: number, b: number, c: number) => void;
    readonly groundatlas_sample_ground: (a: number, b: number, c: number) => [number, number];
    readonly groundatlas_sample_mercator: (a: number, b: number, c: number) => [number, number];
    readonly groundatlas_set_active: (a: number, b: number, c: number) => [number, number, number];
    readonly groundatlas_set_terrain_enabled: (a: number, b: number) => void;
    readonly groundfield_cpu_bytes: (a: number) => number;
    readonly groundfield_local: (a: number, b: number, c: number) => [number, number];
    readonly groundfield_new: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly groundfield_sample: (a: number, b: number, c: number) => [number, number];
    readonly korearuntime_admit_overview_json: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly korearuntime_begin_decode: (a: number, b: number, c: number) => [number, number, number];
    readonly korearuntime_cancel_resource: (a: number, b: number, c: number) => [number, number];
    readonly korearuntime_candidate_cpu_bytes: (a: number, b: number, c: number) => number;
    readonly korearuntime_clear_selection: (a: number) => void;
    readonly korearuntime_evict_resource: (a: number, b: number, c: number) => [number, number];
    readonly korearuntime_gpu_reset: (a: number) => void;
    readonly korearuntime_mark_downloaded: (a: number, b: number, c: number) => [number, number];
    readonly korearuntime_mark_resource_failed: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly korearuntime_mark_resource_ready: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly korearuntime_new: () => number;
    readonly korearuntime_plan_view_json: (a: number, b: number, c: number) => [number, number, number, number];
    readonly korearuntime_register_candidates_json: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly korearuntime_register_ground: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number) => [number, number];
    readonly korearuntime_register_manifest_json: (a: number, b: number, c: number) => [number, number];
    readonly korearuntime_register_node_json: (a: number, b: number, c: number) => [number, number, number];
    readonly korearuntime_retry_failed: (a: number) => void;
    readonly korearuntime_retry_resource: (a: number, b: number, c: number) => void;
    readonly korearuntime_sample_ground_json: (a: number, b: number, c: number) => [number, number, number, number];
    readonly korearuntime_selection_json: (a: number) => [number, number, number, number];
    readonly korearuntime_toggle_selection: (a: number, b: number, c: number) => [number, number, number];
    readonly korearuntime_unregister_candidates: (a: number, b: number, c: number) => void;
    readonly korearuntime_update_ready_gpu_bytes: (a: number, b: number, c: number, d: number) => [number, number];
    readonly korearuntime_usage_json: (a: number) => [number, number, number, number];
    readonly lng_lat_from_mercator: (a: number, b: number) => [number, number, number, number];
    readonly local_coordinates: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly maprenderer_create: (a: any) => any;
    readonly maprenderer_dispose: (a: number) => void;
    readonly maprenderer_has_submitted_work: (a: number) => number;
    readonly maprenderer_is_device_lost: (a: number) => number;
    readonly maprenderer_layer_may_pick: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly maprenderer_max_texture_dimension: (a: number) => number;
    readonly maprenderer_pick_cpu: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly maprenderer_pick_layer_cpu: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly maprenderer_pick_occluder_depth: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly maprenderer_remove_layer: (a: number, b: number) => [number, number];
    readonly maprenderer_render: (a: number, b: number, c: number) => [number, number, number];
    readonly maprenderer_render_map: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly maprenderer_render_view: (a: number, b: number, c: number) => [number, number, number];
    readonly maprenderer_resize: (a: number, b: number, c: number) => void;
    readonly maprenderer_set_instance_tiles: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly maprenderer_set_layer_group: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_layer_occluder: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_layer_opacity: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_layer_origin: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_set_layer_selected_features: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_set_layer_surface_style: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_set_layer_visible: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_set_sample_count: (a: number, b: number) => [number, number];
    readonly maprenderer_set_selected_features: (a: number, b: number, c: number) => [number, number];
    readonly maprenderer_stats: (a: number) => [number, number];
    readonly maprenderer_update_cpu_footprints: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly maprenderer_update_cpu_instances_v2: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly maprenderer_update_layer: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly maprenderer_upload_cpu_instances: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_upload_cpu_instances_v2: (a: number, b: number, c: number, d: number) => [number, number];
    readonly maprenderer_upload_cpu_layer: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly maprenderer_upload_layer: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly mercator_from_lng_lat: (a: number, b: number) => [number, number, number, number];
    readonly outlinechunk_new: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number];
    readonly outlinechunk_take_indices: (a: number) => [number, number];
    readonly outlinechunk_take_instances: (a: number) => [number, number];
    readonly outlinechunk_take_metadata: (a: number) => [number, number];
    readonly outlinechunk_take_vertices: (a: number) => [number, number];
    readonly tileindex_cpu_bytes: (a: number) => number;
    readonly tileindex_new: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly tileindex_visible: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly tileindex_visible_stable: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number) => [number, number, number, number];
    readonly wasm_memory_bytes: () => number;
    readonly wasm_bindgen__convert__closures_____invoke__h0c2763978005ce60: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen__convert__closures_____invoke__h42ce7dfe5b11e720: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen__convert__closures_____invoke__h42ce7dfe5b11e720_123: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen__convert__closures_____invoke__h42ce7dfe5b11e720_124: (a: number, b: number, c: any) => [number, number];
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

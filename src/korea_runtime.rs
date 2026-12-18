//! National quadtree streaming, peak reservations and screen admission.
//!
//! Browser code only fetches the requested payloads and reports lifecycle events.
//! A ready parent is replaced only after all four child pages and resources are
//! ready; failed or over-budget refinements retain that parent without retrying.
use crate::korea_ground::meter_scale;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

const MIB: u64 = 1024 * 1024;
const PAGE_LIMIT: usize = 4 * 1024 * 1024;
const INSTANCE_STRIDE: usize = 56;
const PAGE_RESERVATION: u64 = 64 * 1024;
const TERRAIN_OWNER_OVERHEAD: u64 = 1024;
const DETAIL_ZOOM: f64 = 14.3;
const DETAIL_EXIT_ZOOM: f64 = 14.1;
const VIEW_GUARD_BAND: f64 = 0.2;
const MERCATOR_LATITUDE: f64 = 85.0511287798066;
const EARTH_CIRCUMFERENCE: f64 = 2. * std::f64::consts::PI * 6_371_008.8;
const FOOTPRINT_REPRESENTATION: &str = "footprint-v3";
// The roof-only LOD has the exact original polygon. Its error is the omitted
// vertical wall extent, projected by the current camera rather than map zoom.
// Shapes just beside the screen stay built so a pan does not drop and rebuild
// them. Distances are in screen widths/heights beyond the viewport edge. A
// chunk starts drawing within ADMIT_MARGIN and keeps its shapes until all of
// them are beyond KEEP_MARGIN. Resident chunks stay planned within
// RETAIN_PADDING of the view bounds, but are the last ones evicted.
const ADMIT_MARGIN: f64 = 0.25;
const KEEP_MARGIN: f64 = 0.75;
const RETAIN_PADDING: f64 = 0.5;
/// Shapes of a near chunk are kept up to this far, so a chunk changes as a
/// whole instead of losing one building at a time as each crosses a margin.
const PROJECT_LIMIT: f64 = 3.;
/// Catalog pages within this padding of the planned view survive pruning, so
/// turning the camera back does not fetch and parse them again. A page is a
/// few kilobytes of charged catalog memory; only farther pages are pruned.
const CATALOG_RETAIN_PADDING: f64 = 1.;
const ROOF_EXIT_PIXELS: f64 = 0.75;
/// An on-screen shape smaller than this (the side of the
/// `MIN_PIXELS_PER_BUILDING` area) is a speck. Larger shapes get the equal
/// screen-cell shares first; specks then share what is left the same way.
/// Otherwise the far cells of a pitched camera spend their shares on hundreds
/// of specks while the dense cells where the camera looks run out. When every
/// shape is a speck (a zoomed-out city) this is the plain equal-share order.
const SPECK_PIXELS: f64 = 5.5;
/// The most wall error a speck may show as its roof prefix to fit the budget
/// (`roof_specks_to_fit`): half of the largest speck. Above it a speck keeps its
/// walls, or is left out, as before.
const SPECK_ROOF_ERROR_PIXELS: f64 = SPECK_PIXELS / 2.;
const FULL_ENTER_PIXELS: f64 = 1.25;
const LOD_DIAGNOSTIC_LIMIT: usize = 128;
const FOOTPRINT_COVERAGE_LIMIT: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeLimits {
    pub cpu_bytes: u64,
    pub gpu_bytes: u64,
    pub transient_bytes: u64,
    pub network: usize,
    pub decode: usize,
    pub submitted_work: u64,
}
impl Default for RuntimeLimits {
    fn default() -> Self {
        Self {
            cpu_bytes: 128 * MIB,
            gpu_bytes: 96 * MIB,
            transient_bytes: 32 * MIB,
            // A first view needs about 90 small chunk files plus one node
            // page per level. Eight transfers keep an HTTP/2 connection busy
            // while `transient_bytes` still bounds what is in flight.
            network: 8,
            decode: 1,
            submitted_work: 2_000_000,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Payload {
    pub url: String,
    pub byte_length: u64,
    #[serde(default)]
    pub compressed_byte_length: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub uncompressed_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeStub {
    pub key: String,
    pub origin: [f64; 3],
    pub bounds: [f64; 4],
    pub url: String,
    #[serde(default)]
    pub estimated_cpu_bytes: u64,
    #[serde(default)]
    pub estimated_gpu_bytes: u64,
    #[serde(default)]
    pub work: u64,
    #[serde(default)]
    pub page_bytes: u64,
    #[serde(default)]
    pub page_sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RootManifest {
    format_version: u32,
    dataset_id: String,
    #[serde(default)]
    building_representation: String,
    #[serde(default)]
    footprint_workspace_bytes: u64,
    bounds: [f64; 4],
    roots: Vec<NodeStub>,
    #[serde(default)]
    subway: Vec<SubwayPage>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubwayPage {
    key: String,
    origin: [f64; 3],
    bounds: [f64; 4],
    mesh: Payload,
    #[serde(default)]
    metadata: Option<Payload>,
    cpu_bytes: u64,
    gpu_bytes: u64,
    transient_bytes: u64,
    work: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerrainPage {
    key: String,
    vertices: Option<Payload>,
    indices: Option<Payload>,
    ground: Payload,
    validity: Payload,
    cpu_bytes: u64,
    gpu_bytes: u64,
    transient_bytes: u64,
    work: u64,
    #[serde(default = "default_grid_size")]
    grid_size: u32,
}
fn default_grid_size() -> u32 {
    129
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverviewPage {
    key: String,
    origin: [f64; 3],
    bounds: [f64; 4],
    detail_zoom: Option<u32>,
    /// Packed chunks carry instances and metadata (and mesh/indices for
    /// footprints); compact chunks carry only `outlines`.
    #[serde(default)]
    instances: Option<Payload>,
    #[serde(default)]
    metadata: Option<Payload>,
    #[serde(default)]
    outlines: Option<Payload>,
    #[serde(default)]
    mesh: Option<Payload>,
    #[serde(default)]
    indices: Option<Payload>,
    #[serde(default)]
    vertex_count: u32,
    #[serde(default)]
    index_count: u32,
    cpu_bytes: u64,
    gpu_bytes: u64,
    transient_bytes: u64,
    work: u64,
    instance_count: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetailPage {
    key: String,
    origin: [f64; 3],
    bounds: [f64; 4],
    mesh: Payload,
    metadata: Payload,
    #[serde(default)]
    terrain_keys: Vec<String>,
    cpu_bytes: u64,
    gpu_bytes: u64,
    transient_bytes: u64,
    work: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodePage {
    format_version: u32,
    #[serde(default)]
    dataset_id: String,
    #[serde(default)]
    building_representation: String,
    key: String,
    z: u32,
    x: u32,
    y: u32,
    origin: [f64; 3],
    bounds: [f64; 4],
    #[serde(default)]
    children: Vec<NodeStub>,
    terrain: Option<TerrainPage>,
    #[serde(default)]
    overview: Vec<OverviewPage>,
    #[serde(default)]
    details: Vec<DetailPage>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Page,
    Terrain,
    Overview,
    Detail,
    Subway,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RequestedPayload {
    pub role: String,
    pub payload: Payload,
}

#[derive(Clone, Debug, PartialEq)]
struct ResourceSpec {
    key: String,
    kind: Kind,
    node: String,
    detail_zoom: Option<u32>,
    origin: [f64; 3],
    bounds: [f64; 4],
    payloads: Vec<RequestedPayload>,
    terrain_keys: Vec<String>,
    cpu: u64,
    gpu: u64,
    transient: u64,
    work: u64,
    /// Buildings in an overview chunk; zero for every other resource.
    instances: u32,
    /// Vertex and index counts of a footprint overview chunk's mesh.
    geometry: [u32; 2],
}

impl ResourceSpec {
    fn detail_visible_at(&self, zoom: f64) -> bool {
        self.detail_zoom
            .is_none_or(|detail| zoom >= f64::from(detail))
    }

    fn footprint_zoom(&self) -> u32 {
        self.detail_zoom
            .unwrap_or_else(|| parse_key(&self.node).map_or(0, |node| node.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Dormant,
    Reserved,
    Requested,
    Downloaded,
    Decoding,
    // A device reset keeps the CPU owner without reserving GPU memory until
    // this view reaches the resource's terrain/dependency readiness stage.
    CachedCpu,
    Reupload,
    Ready,
    Failed,
}
impl State {
    fn reserved(self) -> bool {
        matches!(
            self,
            Self::Reserved | Self::Requested | Self::Downloaded | Self::Decoding | Self::Reupload
        )
    }
}
struct Resource {
    spec: ResourceSpec,
    state: State,
    used_at: u64,
}
#[derive(Clone, Copy, Default)]
struct BudgetNeed {
    cpu: u64,
    gpu: u64,
}

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeUsage {
    /// Retained CPU ownership plus metadata/candidates, excluding reservations.
    pub cpu_bytes: u64,
    pub gpu_bytes: u64,
    pub reserved_cpu_bytes: u64,
    pub reserved_gpu_bytes: u64,
    pub transient_bytes: u64,
    pub network: usize,
    pub decode: usize,
    pub catalog_bytes: u64,
    pub candidate_bytes: u64,
    pub ground_bytes: u64,
    pub selection_bytes: u64,
    /// One shared serial footprint anchoring/normal/picker scratch reservation.
    pub workspace_bytes: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    bounds: [f64; 4],
    zoom: f64,
    matrix: [f64; 16],
    width: f64,
    height: f64,
    #[serde(default)]
    other_work: u64,
    #[serde(default = "yes")]
    buildings: bool,
    #[serde(default = "yes")]
    ground: bool,
    #[serde(default)]
    subway: bool,
}
fn yes() -> bool {
    true
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    key: String,
    kind: Kind,
    node_key: String,
    origin: [f64; 3],
    bounds: [f64; 4],
    payloads: Vec<RequestedPayload>,
    cpu_bytes: u64,
    gpu_bytes: u64,
    transient_bytes: u64,
    work: u64,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    render_nodes: Vec<String>,
    render_resources: Vec<String>,
    requests: Vec<Request>,
    evictions: Vec<String>,
    decode_ready: Vec<String>,
    blocked: BTreeMap<String, String>,
    base_work: u64,
    usage: RuntimeUsage,
    limits: RuntimeLimits,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuildingMetadata {
    global_id: String,
    #[serde(default)]
    min_height: f64,
    render_height: f64,
    #[serde(default)]
    area_meters2: f64,
    #[serde(default)]
    detail_piece_keys: Vec<String>,
    #[serde(default)]
    terrain_keys: Vec<String>,
    #[serde(default)]
    vertex_range: Option<[u32; 2]>,
    #[serde(default)]
    index_range: Option<[u32; 2]>,
    #[serde(default)]
    full_work: u32,
    #[serde(default)]
    roof_work: u32,
    #[serde(default)]
    index_count: Option<u32>,
    #[serde(default)]
    roof_index_count: Option<u32>,
    #[serde(default)]
    geometric_error_meters: Option<f64>,
    #[serde(default)]
    source_slot: Option<u32>,
}
#[derive(Debug, Deserialize)]
struct ChunkMetadata {
    key: String,
    origin: [f64; 3],
    buildings: Vec<BuildingMetadata>,
}
struct Candidate {
    meta: BuildingMetadata,
    index: u32,
    bounds: [f32; 4],
    floor: [f32; 4],
    roof: [f32; 4],
    previous_lod: Option<FootprintLod>,
}
struct CandidateChunk {
    catalog_id: u64,
    origin: [f64; 3],
    candidates: Vec<Candidate>,
    cpu_bytes: u64,
    footprint: bool,
    has_lod_history: bool,
}
struct GroundChunk {
    origin: [f64; 3],
    bounds: [f64; 4],
    values: Vec<f32>,
    validity: Vec<u8>,
    cpu_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdmissionChunk<'a> {
    key: &'a str,
    indices: Vec<u32>,
    global_ids: Vec<&'a str>,
    /// Parallel to `indices`: true selects the original polygon roof prefix.
    roof_only: Vec<bool>,
    /// Parallel to `indices`: false for a shape kept just beside the screen.
    on_screen: Vec<bool>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Admission<'a> {
    chunks: Vec<AdmissionChunk<'a>>,
    count: u64,
    submitted_work: u64,
    selected_ids: Vec<&'a str>,
    transitions: Vec<LodDiagnostic>,
    transition_count: u64,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum FootprintLod {
    Full,
    Roof,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LodDiagnostic {
    global_id: String,
    lod: FootprintLod,
    reason: &'static str,
    // A near-plane crossing has no finite error bound; serialize it as null.
    error_pixels: Option<f64>,
}
struct Ranked<'key, 'candidate> {
    chunk: &'key str,
    candidate: &'candidate Candidate,
    size: f64,
    cell: usize,
    selected: bool,
    lod: FootprintLod,
    work: u64,
    error_pixels: Option<f64>,
    reason: &'static str,
    node_z: u32,
    footprint: bool,
    /// Screen sizes beyond the viewport edge; zero when on screen.
    gap: f64,
    /// Shares only what larger shapes leave: a speck, or a shape of a
    /// resident chunk this view would not load (see `SPECK_PIXELS`).
    late: bool,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct KoreaRuntime {
    limits: RuntimeLimits,
    dataset_id: String,
    building_representation: String,
    footprint_workspace_bytes: u64,
    roots: Vec<String>,
    subway_keys: Vec<String>,
    stubs: BTreeMap<String, NodeStub>,
    nodes: BTreeMap<String, NodePage>,
    node_catalog_bytes: BTreeMap<String, u64>,
    resources: BTreeMap<String, Resource>,
    candidates: BTreeMap<String, CandidateChunk>,
    next_candidate_catalog_id: u64,
    covered_footprints: BTreeMap<String, Box<[u64]>>,
    covered_footprint_bytes: u64,
    grounds: BTreeMap<String, GroundChunk>,
    blocked: BTreeMap<String, String>,
    selected: BTreeSet<String>,
    rendering: BTreeSet<String>,
    protected_nodes: BTreeSet<String>,
    /// Bounds whose dormant catalog pages are kept; set by each plan.
    catalog_retain: Option<[f64; 4]>,
    refined_nodes: BTreeSet<String>,
    /// The same record for building-only (terrain off) planning, kept apart so
    /// it never stands in for terrain that has not loaded.
    refined_flat_nodes: BTreeSet<String>,
    budget_needs: BTreeMap<String, BudgetNeed>,
    terrain_enabled: bool,
    lod_target: Option<u32>,
    terrain_window: Option<(u32, [f64; 4])>,
    details_active: bool,
    catalog_bytes: u64,
    tick: u64,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl KoreaRuntime {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new() -> Self {
        Self::with_limits(RuntimeLimits::default())
    }

    pub fn register_manifest_json(&mut self, json: &str) -> Result<(), String> {
        check_json_size(json)?;
        let manifest: RootManifest = serde_json::from_str(json).map_err(json_error)?;
        if manifest.format_version != 2
            || manifest.dataset_id.is_empty()
            || !valid_representation(&manifest.building_representation)
            || manifest.footprint_workspace_bytes > self.limits.cpu_bytes
            || (manifest.building_representation != FOOTPRINT_REPRESENTATION
                && manifest.footprint_workspace_bytes != 0)
            || !valid_bounds(&manifest.bounds)
            || manifest.roots.is_empty()
        {
            return Err("Invalid national root manifest".into());
        }
        if !self.dataset_id.is_empty() {
            return Err("Create a new runtime for a new manifest".into());
        }
        let mut keys = BTreeSet::new();
        for stub in &manifest.roots {
            validate_stub(stub)?;
            if parse_key(&stub.key)?.0 != 7 || !keys.insert(stub.key.clone()) {
                return Err("Root nodes must have unique z7 keys".into());
            }
        }
        let subway_specs = manifest.subway.iter().map(subway_spec).collect::<Vec<_>>();
        let mut resource_keys = BTreeSet::new();
        for spec in &subway_specs {
            validate_spec(spec, &self.limits)?;
            if !resource_keys.insert(spec.key.clone())
                || !valid_origin(&spec.origin)
                || !valid_bounds(&spec.bounds)
                || spec.payloads[0].payload.byte_length > PAGE_LIMIT as u64
                || !spec.payloads[0].payload.byte_length.is_multiple_of(28 * 3)
                || spec.work != spec.payloads[0].payload.byte_length / 28
            {
                return Err("Invalid national subway resource contract".into());
            }
        }
        let bytes = manifest.roots.iter().map(stub_bytes).sum::<u64>()
            + manifest.dataset_id.capacity() as u64
            + manifest.building_representation.capacity() as u64
            + keys.len() as u64 * 96
            + subway_specs.iter().map(spec_bytes).sum::<u64>();
        // The browser anchors one footprint chunk at a time and frees the
        // anchored mesh after upload (or after a click picks against it), so
        // one bounded mesh is charged here instead of one per resident chunk.
        let workspace = if manifest.building_representation == FOOTPRINT_REPRESENTATION {
            manifest
                .footprint_workspace_bytes
                .saturating_add(crate::footprint_codec::MAX_ANCHORED_CPU_BYTES as u64)
        } else {
            0
        };
        self.check_owned_addition(bytes.saturating_add(workspace))?;
        self.catalog_bytes += bytes;
        self.dataset_id = manifest.dataset_id;
        self.building_representation = manifest.building_representation;
        self.footprint_workspace_bytes = workspace;
        self.roots = manifest.roots.iter().map(|s| s.key.clone()).collect();
        for stub in manifest.roots {
            self.stubs.insert(stub.key.clone(), stub);
        }
        for spec in subway_specs {
            self.subway_keys.push(spec.key.clone());
            self.resources.insert(
                spec.key.clone(),
                Resource {
                    spec,
                    state: State::Dormant,
                    used_at: self.tick,
                },
            );
        }
        Ok(())
    }

    /// Install a verified page. `false` means the planner will retry it with
    /// a larger reservation after reclaiming memory.
    pub fn register_node_json(&mut self, json: &str) -> Result<bool, String> {
        check_json_size(json)?;
        let node: NodePage = serde_json::from_str(json).map_err(json_error)?;
        validate_node(&node)?;
        if !node.dataset_id.is_empty() && node.dataset_id != self.dataset_id {
            return Err("National node belongs to a different dataset version".into());
        }
        if node.building_representation != self.building_representation {
            return Err("National node building representation differs from its manifest".into());
        }
        let stub = self
            .stubs
            .get(&node.key)
            .ok_or("Unrequested national node page")?;
        if stub.origin != node.origin || stub.bounds != node.bounds {
            return Err("Node page origin/bounds differ from its declared stub".into());
        }
        if self.nodes.contains_key(&node.key) {
            return Ok(true);
        }
        let specs = node_specs(&node);
        for spec in &specs {
            validate_spec(spec, &self.limits)?;
            if self
                .resources
                .get(&spec.key)
                .is_some_and(|r| r.spec != *spec)
            {
                return Err(format!("Conflicting resource key {}", spec.key));
            }
        }
        for child in &node.children {
            if self.stubs.get(&child.key).is_some_and(|s| {
                s.origin != child.origin || s.bounds != child.bounds || s.url != child.url
            }) {
                return Err("Conflicting child page stub".into());
            }
        }
        // Account retained catalog structures, rather than treating file size as
        // a cap for the process or WASM reserved linear memory.
        let bytes = node_bytes(&node, &specs)
            + specs.iter().map(spec_bytes).sum::<u64>()
            + node
                .children
                .iter()
                .filter(|c| !self.stubs.contains_key(&c.key))
                .map(stub_bytes)
                .sum::<u64>();
        let key = page_key(&node.key);
        let page = self.resources.get(&key);
        let descriptor_bytes = page.map_or(0, |page| spec_bytes(&page.spec));
        let resident_bytes = bytes.saturating_sub(descriptor_bytes);
        let reserved_bytes = page
            .filter(|page| page.state.reserved())
            .map_or(0, |page| page.spec.cpu);
        if let Err(error) = self.check_owned_addition(resident_bytes.saturating_sub(reserved_bytes))
        {
            if let Some(page) = self.resources.get_mut(&key)
                && page.state.reserved()
            {
                // Keep the measured estimate for the next request, without
                // retaining the parsed page or overcommitting while it waits.
                page.spec.cpu = resident_bytes;
                page.state = State::Dormant;
                return Ok(false);
            }
            return Err(error);
        }
        if self.resources.remove(&key).is_some() {
            self.catalog_bytes = self.catalog_bytes.saturating_sub(descriptor_bytes);
        }
        self.catalog_bytes += bytes;
        self.node_catalog_bytes.insert(node.key.clone(), bytes);
        for child in &node.children {
            self.stubs.insert(child.key.clone(), child.clone());
        }
        for spec in specs {
            self.resources.entry(spec.key.clone()).or_insert(Resource {
                spec,
                state: State::Dormant,
                used_at: self.tick,
            });
        }
        self.nodes.insert(node.key.clone(), node);
        Ok(true)
    }

    /// Packed 56-byte records are read here only to retain the small priority
    /// metadata and actual displayed floor/roof. The owning CpuInstancesV2 is
    /// held by the renderer adapter; admission returns its source indices.
    pub fn register_candidates_json(&mut self, json: &str, packed: &[u8]) -> Result<u32, String> {
        check_json_size(json)?;
        if packed.len() > PAGE_LIMIT || !packed.len().is_multiple_of(INSTANCE_STRIDE) {
            return Err("Invalid overview candidate chunk size".into());
        }
        let metadata: ChunkMetadata = serde_json::from_str(json).map_err(json_error)?;
        if metadata.key.is_empty()
            || !valid_origin(&metadata.origin)
            || metadata.buildings.len().checked_mul(INSTANCE_STRIDE) != Some(packed.len())
        {
            return Err("Candidate metadata and packed instance counts differ".into());
        }
        let resource = self
            .resources
            .get(&metadata.key)
            .ok_or("Unknown overview resource")?;
        if resource.spec.kind != Kind::Overview || resource.spec.origin != metadata.origin {
            return Err("Candidate origin differs from overview resource".into());
        }
        let footprint = resource
            .spec
            .payloads
            .iter()
            .any(|p| p.role == "mesh" || p.role == "outlines");
        // Validated page counts; equal to the packed payload lengths.
        let [vertex_count, index_count] = resource.spec.geometry.map(u64::from);
        // Transfer hysteresis by canonical ID when a quadtree chunk replaces
        // another chunk. This temporary index only covers incoming IDs; state
        // remains inline in the budgeted resident Candidate structures.
        let incoming_ids = metadata
            .buildings
            .iter()
            .map(|m| m.global_id.as_str())
            .collect::<BTreeSet<_>>();
        if incoming_ids.len() != metadata.buildings.len() {
            return Err("Invalid overview candidate geometry or canonical identity".into());
        }
        let previous_lods = self
            .candidates
            .values()
            .filter(|chunk| footprint && chunk.has_lod_history)
            .flat_map(|chunk| &chunk.candidates)
            .filter_map(|c| Some((c.meta.global_id.as_str(), c.previous_lod?)))
            .filter(|(id, _)| incoming_ids.contains(id))
            .collect::<BTreeMap<_, _>>();
        drop(incoming_ids);
        let mut slots = [false; 1024];
        let mut next_vertex = 0u64;
        let mut next_index = 0u64;
        let mut candidates = Vec::with_capacity(metadata.buildings.len());
        for (index, (mut meta, raw)) in metadata
            .buildings
            .into_iter()
            .zip(packed.chunks_exact(INSTANCE_STRIDE))
            .enumerate()
        {
            let f = |n: usize| f32::from_le_bytes(raw[n * 4..n * 4 + 4].try_into().unwrap());
            let bounds: [f32; 4] = std::array::from_fn(f);
            let floor: [f32; 4] = std::array::from_fn(|i| f(i + 4));
            let roof: [f32; 4] = std::array::from_fn(|i| f(i + 8));
            let slot = u32::from_le_bytes(raw[52..56].try_into().unwrap());
            if meta.global_id.is_empty()
                || !meta.min_height.is_finite()
                || !meta.render_height.is_finite()
                || meta.min_height < 0.
                || meta.render_height <= meta.min_height
                || !meta.area_meters2.is_finite()
                || meta.area_meters2 < 0.
                || bounds
                    .iter()
                    .chain(&floor)
                    .chain(&roof)
                    .any(|v| !v.is_finite())
                || bounds[0] >= bounds[2]
                || bounds[1] >= bounds[3]
                || (0..4).any(|i| floor[i] >= roof[i])
                || slot == 0
                || slot > 1023
                || meta
                    .detail_piece_keys
                    .iter()
                    .chain(&meta.terrain_keys)
                    .any(|key| key.is_empty())
            {
                return Err("Invalid overview candidate geometry or canonical identity".into());
            }
            if footprint {
                let (Some(v), Some(indices), Some(error)) = (
                    meta.vertex_range,
                    meta.index_range,
                    meta.geometric_error_meters,
                ) else {
                    return Err(
                        "Footprint candidate is missing complete geometry ranges/error".into(),
                    );
                };
                if v[0] as u64 != next_vertex
                    || indices[0] as u64 != next_index
                    || v[1] < 3
                    || meta.full_work != indices[1]
                    || meta.roof_work == 0
                    || meta.roof_work > meta.full_work
                    || !meta.full_work.is_multiple_of(3)
                    || !meta.roof_work.is_multiple_of(3)
                    || meta
                        .index_count
                        .is_some_and(|count| count != meta.full_work)
                    || meta
                        .roof_index_count
                        .is_some_and(|count| count != meta.roof_work)
                    || meta.source_slot.is_some_and(|source| source != slot)
                    || !error.is_finite()
                    || error < 0.
                    || (error - (meta.render_height - meta.min_height)).abs()
                        > 1e-6 * meta.render_height.max(1.)
                    || !meta.detail_piece_keys.is_empty()
                    || !meta.terrain_keys.is_empty()
                    || std::mem::replace(&mut slots[slot as usize], true)
                {
                    return Err("Invalid complete per-building footprint geometry contract".into());
                }
                next_vertex += v[1] as u64;
                next_index += indices[1] as u64;
                if next_vertex > vertex_count || next_index > index_count {
                    return Err("Footprint ranges exceed their declared geometry payload".into());
                }
            }
            if meta.area_meters2 == 0. {
                let y = metadata.origin[2] + (bounds[1] as f64 + bounds[3] as f64) * 0.5;
                let latitude = (std::f64::consts::PI * (1. - 2. * y)).sinh().atan();
                let meter_scale = EARTH_CIRCUMFERENCE * latitude.cos();
                meta.area_meters2 = (bounds[2] - bounds[0]) as f64
                    * (bounds[3] - bounds[1]) as f64
                    * meter_scale
                    * meter_scale;
            }
            candidates.push(Candidate {
                previous_lod: previous_lods.get(meta.global_id.as_str()).copied(),
                meta,
                index: index as u32,
                bounds,
                floor,
                roof,
            });
        }
        if footprint && (next_vertex != vertex_count || next_index != index_count) {
            return Err("Footprint ranges do not cover the complete chunk geometry".into());
        }
        let cpu_bytes = candidates.capacity() as u64 * std::mem::size_of::<Candidate>() as u64
            + candidates.iter().map(candidate_string_bytes).sum::<u64>()
            + 128;
        let previous = self
            .candidates
            .get(&metadata.key)
            .map_or(0, |c| c.cpu_bytes);
        self.check_resource_owned_addition(&metadata.key, cpu_bytes.saturating_sub(previous))?;
        let count = candidates.len() as u32;
        let has_lod_history = !previous_lods.is_empty();
        let catalog_id = self.next_candidate_catalog_id;
        self.next_candidate_catalog_id += 1;
        self.remove_footprint_coverage(&metadata.key);
        self.candidates.insert(
            metadata.key,
            CandidateChunk {
                catalog_id,
                origin: metadata.origin,
                candidates,
                cpu_bytes,
                footprint,
                has_lod_history,
            },
        );
        Ok(count)
    }

    pub fn unregister_candidates(&mut self, key: &str) {
        let Some(chunk) = self.candidates.remove(key) else {
            return;
        };
        // The adapter releases a loaded chunk's candidates before it calls
        // `evict_resource`. Keep their bytes in the reservation the next load
        // makes, as `evict_resource` does for candidates still registered.
        if let Some(r) = self.resources.get_mut(key)
            && matches!(r.state, State::Ready | State::CachedCpu | State::Reupload)
        {
            r.spec.cpu = r.spec.cpu.saturating_add(chunk.cpu_bytes);
        }
    }

    /// The adapter charges its owners separately from native candidate state.
    /// Return the exact accounted bytes so a full-resource reservation is not
    /// charged twice when footprint geometry and its compact cache are ready.
    pub fn candidate_cpu_bytes(&self, key: &str) -> f64 {
        self.candidates.get(key).map_or(0, |chunk| chunk.cpu_bytes) as f64
    }

    pub fn register_ground(
        &mut self,
        key: &str,
        origin: &[f64],
        bounds: &[f64],
        values: Vec<f32>,
        validity: Vec<u8>,
    ) -> Result<(), String> {
        let origin: [f64; 3] = origin.try_into().map_err(|_| "Invalid ground origin")?;
        let bounds: [f64; 4] = bounds.try_into().map_err(|_| "Invalid ground bounds")?;
        let resource = self.resources.get(key).ok_or("Unknown ground resource")?;
        if resource.spec.kind != Kind::Terrain
            || resource.spec.origin != origin
            || resource.spec.bounds != bounds
            || values.len() != 129 * 129
            || validity.len() != values.len()
            || values
                .iter()
                .zip(&validity)
                .any(|(v, valid)| *valid > 1 || (*valid == 1 && !v.is_finite()))
        {
            return Err("Invalid ground validity/grid or resource coordinates".into());
        }
        let bytes = values.capacity() as u64 * 4
            + validity.capacity() as u64
            + std::mem::size_of::<GroundChunk>() as u64
            + key.len() as u64
            + 96;
        let previous = self.grounds.get(key).map_or(0, |g| g.cpu_bytes);
        self.check_resource_owned_addition(key, bytes.saturating_sub(previous))?;
        self.grounds.insert(
            key.to_owned(),
            GroundChunk {
                origin,
                bounds,
                values,
                validity,
                cpu_bytes: bytes,
            },
        );
        Ok(())
    }

    /// Samples only the surfaces submitted in the current render plan. Invalid
    /// DSM cells remain missing; skirts never participate in ground sampling.
    pub fn sample_ground_json(&self, lon: f64, lat: f64) -> Result<String, String> {
        let p = mercator_from_lng_lat(lon, lat)?;
        for (key, ground) in &self.grounds {
            if !self.rendering.contains(key)
                || !self.resource_ready(key)
                || p[0] < ground.bounds[0]
                || p[0] > ground.bounds[2]
                || p[1] < ground.bounds[1]
                || p[1] > ground.bounds[3]
            {
                continue;
            }
            let column = (p[0] - ground.origin[0]) / (ground.bounds[2] - ground.bounds[0]) * 128.;
            let row = (p[1] - ground.origin[2]) / (ground.bounds[3] - ground.bounds[1]) * 128.;
            let x = (column.floor() as usize).min(127);
            let y = (row.floor() as usize).min(127);
            let fx = column - x as f64;
            let fz = row - y as f64;
            let nw = y * 129 + x;
            let sw = nw + 129;
            let ne = nw + 1;
            let se = sw + 1;
            let (indices, weights) = if fx + fz <= 1. {
                ([nw, sw, ne], [1. - fx - fz, fz, fx])
            } else {
                ([ne, sw, se], [1. - fz, 1. - fx, fx + fz - 1.])
            };
            if indices.iter().any(|i| ground.validity[*i] == 0) {
                continue;
            }
            let height = (0..3)
                .map(|i| ground.values[indices[i]] as f64 * weights[i])
                .sum::<f64>();
            return serde_json::to_string(&serde_json::json!({"terrainKey":key,"mercatorHeight":height,
                "heightMeters":height*EARTH_CIRCUMFERENCE*lat.to_radians().cos(),"source":"Copernicus GLO-30 DSM"})).map_err(json_error);
        }
        Ok("null".into())
    }

    pub fn plan_view_json(&mut self, json: &str) -> Result<String, String> {
        let view = parse_view(json)?;
        if view.other_work > self.limits.submitted_work {
            return Err("Other enabled layers exceed submitted work budget".into());
        }
        self.tick = self.tick.wrapping_add(1);
        if self.terrain_enabled != view.ground {
            self.terrain_enabled = view.ground;
            // Tile groups have different prerequisites in the two modes.
            // Keep per-resource failures, but re-evaluate the affected groups.
            self.blocked.retain(|key, _| !self.stubs.contains_key(key));
            self.budget_needs
                .retain(|key, _| !self.stubs.contains_key(key));
        }
        let target = self.update_lod_target(view.zoom);
        if !view.buildings || view.zoom < DETAIL_EXIT_ZOOM {
            self.details_active = false;
        } else if view.zoom >= DETAIL_ZOOM {
            self.details_active = true;
        }
        // Keep nearby dependencies ready. Terrain planning retains its padded
        // window for small camera moves, so crossing the prefetch boundary
        // does not replace already visible terrain.
        let mut hierarchy_view = view.clone();
        hierarchy_view.bounds = self.hierarchy_bounds(&view, target);
        self.discard_inactive_budget_blocks(&hierarchy_view);
        self.catalog_retain = Some(padded_bounds(hierarchy_view.bounds, CATALOG_RETAIN_PADDING));
        let mut roots = Vec::new();
        if view.ground || view.buildings {
            roots.extend(self.roots.iter().filter_map(|key| {
                let bounds = self.stubs.get(key)?.bounds;
                intersects(&bounds, &hierarchy_view.bounds)
                    .then(|| (bounds_screen_distance(bounds, &view), key.clone()))
            }));
        }
        roots.sort_unstable_by(|(a_distance, a), (b_distance, b)| {
            a_distance.total_cmp(b_distance).then_with(|| a.cmp(b))
        });
        let mut render = BTreeSet::new();
        let mut wanted = BTreeSet::new();
        for (_, key) in roots {
            self.collect_node(
                &key,
                target,
                &hierarchy_view,
                &view.bounds,
                &mut render,
                &mut wanted,
            )?;
        }
        let mut subway_work = 0u64;
        let mut subway_resources = BTreeSet::new();
        if view.subway {
            let keys = self
                .subway_keys
                .iter()
                .filter(|key| {
                    self.resources
                        .get(*key)
                        .is_some_and(|r| intersects(&r.spec.bounds, &view.bounds))
                })
                .cloned()
                .collect::<Vec<_>>();
            self.reserve_group(&keys, "subway");
            for key in keys {
                wanted.insert(key.clone());
                if let Some(resource) = self.resources.get(&key)
                    && resource.state == State::Ready
                    && view
                        .other_work
                        .saturating_add(subway_work)
                        .saturating_add(resource.spec.work)
                        <= self.limits.submitted_work
                {
                    subway_work += resource.spec.work;
                    subway_resources.insert(key);
                }
            }
        }
        // The nodes the camera's level of detail chose, before the ground
        // coarsens for continuity or work. Footprints follow these, as they do
        // with the ground off.
        let lod_nodes = render.clone();
        if view.ground {
            self.balance_neighbors(&mut render);
            self.bound_terrain_work(&mut render, view.other_work.saturating_add(subway_work));
        }
        let mut protected_nodes = render.clone();
        for key in &render {
            if let Some(node) = self.nodes.get(key) {
                for parent_z in 7..node.z {
                    protected_nodes.insert(ancestor_key(node.z, node.x, node.y, parent_z));
                }
            }
        }
        let footprint_nodes = footprint_nodes(&lod_nodes, &render);
        for key in &footprint_nodes {
            if let Some(node) = self.nodes.get(key) {
                for parent_z in 7..=node.z {
                    protected_nodes.insert(ancestor_key(node.z, node.x, node.y, parent_z));
                }
            }
        }
        let mut render_resources = subway_resources;
        let mut kept_in_flight = BTreeSet::new();
        if view.buildings && self.building_representation == FOOTPRINT_REPRESENTATION {
            self.collect_footprint_resources(
                &footprint_nodes,
                &protected_nodes,
                &hierarchy_view,
                &mut render_resources,
                &mut wanted,
                &mut kept_in_flight,
            );
            if view.ground {
                let demand = self.building_demand(&render_resources, &wanted, &view);
                self.share_terrain_work(
                    &mut render,
                    &mut wanted,
                    view.other_work.saturating_add(subway_work),
                    demand,
                    &view,
                );
            }
        }
        let mut base_work = view.other_work.saturating_add(subway_work);
        for key in &render {
            if let Some(node) = self.nodes.get(key) {
                if view.ground
                    && let Some(terrain) = &node.terrain
                {
                    render_resources.insert(terrain.key.clone());
                    base_work = base_work.saturating_add(terrain.work);
                }
                if view.buildings && node.building_representation.is_empty() {
                    for overview in &node.overview {
                        if self.resource_ready(&overview.key) {
                            render_resources.insert(overview.key.clone());
                        }
                    }
                }
            }
        }
        // Legacy details have terrain height baked into their vertices.
        if view.ground && self.details_active && self.building_representation.is_empty() {
            let selected_pieces = if self.selected.is_empty() {
                BTreeSet::new()
            } else {
                self.candidates
                    .values()
                    .flat_map(|chunk| &chunk.candidates)
                    .filter(|candidate| self.selected.contains(&candidate.meta.global_id))
                    .flat_map(|candidate| candidate.meta.detail_piece_keys.iter().cloned())
                    .collect::<BTreeSet<_>>()
            };
            let mut details = Vec::new();
            for key in &render {
                if let Some(node) = self.nodes.get(key) {
                    for detail in &node.details {
                        if intersects(&detail.bounds, &hierarchy_view.bounds) {
                            details.push(detail.key.clone());
                        }
                    }
                }
            }
            details.sort_by(|a, b| {
                let a_resource = &self.resources[a];
                let b_resource = &self.resources[b];
                // Preserve a selected building's complete piece group first,
                // then shapes submitted in the preceding frame. A ready but
                // previously hidden chunk must not displace those shapes when
                // an orbit introduces another terrain tile into the budget.
                selected_pieces
                    .contains(b)
                    .cmp(&selected_pieces.contains(a))
                    .then_with(|| self.rendering.contains(b).cmp(&self.rendering.contains(a)))
                    .then_with(|| {
                        (b_resource.state == State::Ready).cmp(&(a_resource.state == State::Ready))
                    })
                    .then_with(|| {
                        bounds_screen_distance(a_resource.spec.bounds, &view)
                            .total_cmp(&bounds_screen_distance(b_resource.spec.bounds, &view))
                    })
                    .then_with(|| a.cmp(b))
            });
            for key in details {
                let Some(resource) = self.resources.get(&key) else {
                    continue;
                };
                let terrain = resource.spec.terrain_keys.clone();
                if !terrain
                    .iter()
                    .all(|t| self.resource_ready(t) && render_resources.contains(t))
                {
                    continue;
                }
                wanted.insert(key.clone());
                if resource.state == State::Ready {
                    let work = resource.spec.work;
                    if base_work.saturating_add(work) <= self.limits.submitted_work {
                        base_work += work;
                        render_resources.insert(key.clone());
                    }
                } else {
                    self.reserve_group(std::slice::from_ref(&key), &format!("detail:{key}"));
                }
            }
        }
        self.rendering = render_resources.clone();
        for key in &wanted {
            if let Some(resource) = self.resources.get(key)
                && !protected_nodes.contains(&resource.spec.node)
                && parse_key(&resource.spec.node).is_ok()
            {
                protected_nodes.insert(resource.spec.node.clone());
            }
        }
        self.protected_nodes = protected_nodes;
        for key in &render_resources {
            if let Some(r) = self.resources.get_mut(key) {
                r.used_at = self.tick;
            }
        }
        // Cancel reservations for branches outside this view before reserving
        // another view on the next call. No active request is silently dropped:
        // return its key so the adapter can abort and release its buffers.
        // Evictions are proposals until the adapter confirms them. Moving
        // Reserved to Requested only changes network and transient usage.
        let mut usage = self.usage();
        let evictions = self.eviction_candidates(
            &wanted,
            &render_resources,
            &kept_in_flight,
            &hierarchy_view,
            &usage,
        );
        // A chunk kept beside the view may be evicted under pressure. It is
        // then no longer drawn, so the adapter can release it.
        for key in &evictions {
            render_resources.remove(key);
            self.rendering.remove(key);
        }
        let requests = self.start_requests(&wanted, &mut usage);
        let decode_ready = self
            .resources
            .iter()
            .filter(|(_, r)| matches!(r.state, State::Downloaded | State::Reupload))
            .map(|(k, _)| k.clone())
            .collect();
        let plan = Plan {
            render_nodes: render.into_iter().collect(),
            render_resources: render_resources.into_iter().collect(),
            requests,
            evictions,
            decode_ready,
            blocked: self.blocked.clone(),
            base_work,
            usage,
            limits: self.limits,
        };
        serde_json::to_string(&plan).map_err(json_error)
    }

    pub fn mark_downloaded(&mut self, key: &str) -> Result<(), String> {
        let r = self.resources.get_mut(key).ok_or("Unknown resource")?;
        if r.state != State::Requested {
            return Err("Resource is not an active request".into());
        }
        r.state = State::Downloaded;
        Ok(())
    }

    pub fn begin_decode(&mut self, key: &str) -> Result<bool, String> {
        if self.usage().decode >= self.limits.decode {
            return Ok(false);
        }
        let r = self.resources.get_mut(key).ok_or("Unknown resource")?;
        if r.state != State::Downloaded {
            return Err("Resource has not finished downloading".into());
        }
        r.state = State::Decoding;
        Ok(true)
    }

    /// Report measured Rust ownership and uploaded geometry/index bytes. A
    /// resource cannot exceed its reservation without another budget check.
    pub fn mark_resource_ready(
        &mut self,
        key: &str,
        cpu_bytes: f64,
        gpu_bytes: f64,
    ) -> Result<(), String> {
        let cpu_bytes = safe_bytes(cpu_bytes)?;
        let gpu_bytes = safe_bytes(gpu_bytes)?;
        let r = self.resources.get(key).ok_or("Unknown resource")?;
        if !r.state.reserved() {
            return Err("Resource is not reserved".into());
        }
        let old_cpu = if r.state == State::Reupload {
            r.spec.cpu
        } else {
            r.spec.cpu.saturating_sub(self.resource_aux_cpu(key))
        };
        let old_gpu = r.spec.gpu;
        let usage = self.usage();
        if usage
            .cpu_bytes
            .saturating_add(usage.reserved_cpu_bytes)
            .saturating_sub(old_cpu)
            .saturating_add(cpu_bytes)
            > self.limits.cpu_bytes
            || usage
                .gpu_bytes
                .saturating_add(usage.reserved_gpu_bytes)
                .saturating_sub(old_gpu)
                .saturating_add(gpu_bytes)
                > self.limits.gpu_bytes
        {
            return Err("Measured resource ownership exceeds reserved memory budget".into());
        }
        let r = self.resources.get_mut(key).unwrap();
        r.spec.cpu = cpu_bytes;
        r.spec.gpu = gpu_bytes;
        r.state = State::Ready;
        r.used_at = self.tick;
        Ok(())
    }

    /// Compacted overview uploads change with the view while their full CPU
    /// owners stay cached. The shared GPU cap includes this new allocation.
    pub fn update_ready_gpu_bytes(&mut self, key: &str, gpu_bytes: f64) -> Result<(), String> {
        let gpu_bytes = safe_bytes(gpu_bytes)?;
        let resource = self.resources.get(key).ok_or("Unknown resource")?;
        if resource.state != State::Ready {
            return Err("Resource has not been uploaded".into());
        }
        let usage = self.usage();
        if usage
            .gpu_bytes
            .saturating_add(usage.reserved_gpu_bytes)
            .saturating_sub(resource.spec.gpu)
            .saturating_add(gpu_bytes)
            > self.limits.gpu_bytes
        {
            return Err("Compacted upload exceeds shared GPU memory budget".into());
        }
        self.resources.get_mut(key).unwrap().spec.gpu = gpu_bytes;
        Ok(())
    }

    pub fn mark_resource_failed(&mut self, key: &str, reason: &str) -> Result<(), String> {
        let r = self.resources.get_mut(key).ok_or("Unknown resource")?;
        r.state = State::Failed;
        self.candidates.remove(key);
        self.grounds.remove(key);
        let branch = if is_footprint_spec(&r.spec) {
            format!("footprint:{key}")
        } else {
            r.spec.node.clone()
        };
        self.blocked.insert(branch, format!("failed:{reason}"));
        Ok(())
    }

    pub fn cancel_resource(&mut self, key: &str) -> Result<(), String> {
        let r = self.resources.get_mut(key).ok_or("Unknown resource")?;
        if r.state == State::Ready {
            return Err("Ready resources must be evicted explicitly".into());
        }
        r.state = State::Failed;
        let branch = if is_footprint_spec(&r.spec) {
            format!("footprint:{key}")
        } else {
            r.spec.node.clone()
        };
        self.blocked.insert(branch, "cancelled".into());
        Ok(())
    }

    /// Call only after the adapter has destroyed the GPU layer and CPU owner.
    /// Canonical selection is intentionally independent of resource lifetime.
    pub fn evict_resource(&mut self, key: &str) -> Result<(), String> {
        if self.rendering.contains(key) {
            return Err("Cannot evict a currently rendered resource".into());
        }
        let auxiliary = self.resource_aux_cpu(key);
        let r = self.resources.get_mut(key).ok_or("Unknown resource")?;
        // A loaded resource's charge is its measured owner alone; its
        // candidates and ground are charged apart. Reserve all of them for the
        // next load, as the original descriptor did, so a tight budget does
        // not accept the request and then reject the decoded resource.
        if matches!(r.state, State::Ready | State::CachedCpu | State::Reupload) {
            r.spec.cpu = r.spec.cpu.saturating_add(auxiliary);
        }
        r.state = State::Dormant;
        self.candidates.remove(key);
        self.grounds.remove(key);
        self.blocked.retain(|_, reason| reason != "budget");
        self.budget_needs.clear();
        self.prune_dormant_catalog();
        Ok(())
    }

    /// Lets one failed resource be requested again; the adapter calls this
    /// after a delay, so a dropped connection heals without the retry button.
    /// Branches that waited on a failed dependency are checked again on the
    /// next plan and blocked again if another dependency is still failed.
    pub fn retry_resource(&mut self, key: &str) {
        let Some(r) = self.resources.get_mut(key) else {
            return;
        };
        if r.state != State::Failed {
            return;
        }
        r.state = State::Dormant;
        let branch = if is_footprint_spec(&r.spec) {
            format!("footprint:{key}")
        } else {
            r.spec.node.clone()
        };
        self.blocked.remove(&branch);
        self.blocked
            .retain(|_, reason| reason != "failed:dependency");
    }

    pub fn retry_failed(&mut self) {
        for r in self.resources.values_mut() {
            if r.state == State::Failed {
                r.state = State::Dormant;
            }
        }
        self.blocked.clear();
        self.budget_needs.clear();
    }

    /// The adapter retains CPU owners and reuploads decodeReady entries after
    /// acquiring a replacement device. No network request or selection reset.
    pub fn gpu_reset(&mut self) {
        for resource in self.resources.values_mut() {
            if resource.state == State::Ready && resource.spec.kind != Kind::Page {
                resource.state = State::CachedCpu;
            }
        }
        self.rendering.clear();
        self.protected_nodes.clear();
        self.blocked.clear();
        self.budget_needs.clear();
    }

    pub fn usage_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.usage()).map_err(json_error)
    }

    pub fn toggle_selection(&mut self, global_id: &str) -> Result<bool, String> {
        if global_id.is_empty() || global_id.len() > 256 {
            return Err("Invalid canonical building identity".into());
        }
        if self.selected.remove(global_id) {
            Ok(false)
        } else {
            self.check_owned_addition(global_id.len() as u64 + 96)?;
            self.selected.insert(global_id.to_owned());
            Ok(true)
        }
    }
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }
    pub fn selection_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.selected).map_err(json_error)
    }

    pub fn admit_overview_json(&mut self, json: &str, other_work: f64) -> Result<String, String> {
        let other_work = safe_bytes(other_work)?;
        if other_work > self.limits.submitted_work {
            return Err("Other enabled layers exceed submitted work budget".into());
        }
        let view = parse_view(json)?;
        let remaining = self.limits.submitted_work.saturating_sub(other_work);
        let active_ground = self
            .grounds
            .iter()
            .filter(|(key, _)| {
                view.ground && self.rendering.contains(*key) && self.resource_ready(key)
            })
            .map(|(_, ground)| ground)
            .collect::<Vec<_>>();
        let mut cells: [Vec<Ranked<'_, '_>>; 64] = std::array::from_fn(|_| Vec::new());
        let mut beside = Vec::new();
        for key in &self.rendering {
            let Some(chunk) = self.candidates.get(key) else {
                continue;
            };
            if !view.buildings || !self.resource_ready(key) {
                continue;
            }
            let node_z = if chunk.footprint {
                self.resources[key].spec.footprint_zoom()
            } else {
                0
            };
            let ground = if chunk.footprint {
                &active_ground[..]
            } else {
                &[]
            };
            // Loaded for a closer camera: drawn while work is left, but it does
            // not take the shares that a cold start gives the coarser chunk.
            let warm_only = chunk.footprint && !dense_enough(&view, &self.resources[key].spec);
            // Decide per chunk whether it is near the screen, so its shapes
            // are not rebuilt each time one of them crosses the edge.
            let mut ranked = Vec::with_capacity(chunk.candidates.len());
            let mut nearest = f64::INFINITY;
            for candidate in &chunk.candidates {
                // A ready but non-submitted detailed piece must not hide its
                // overview. Every required piece and terrain dependency must
                // be part of the actual frame or retained surface.
                if !chunk.footprint
                    && view.ground
                    && self.details_active
                    && self.detail_complete(&candidate.meta)
                {
                    continue;
                }
                let selected = self.selected.contains(&candidate.meta.global_id);
                if let Some(projected) = project_candidate(candidate, chunk.origin, &view, ground) {
                    let (lod, reason) = if chunk.footprint {
                        choose_footprint_lod(
                            candidate.previous_lod,
                            projected.error_pixels,
                            selected,
                        )
                    } else {
                        (FootprintLod::Full, "legacy-cube")
                    };
                    nearest = nearest.min(projected.gap);
                    ranked.push(Ranked {
                        chunk: key,
                        candidate,
                        size: projected.size,
                        cell: projected.cell,
                        selected,
                        lod,
                        work: if !chunk.footprint {
                            36
                        } else if lod == FootprintLod::Roof {
                            candidate.meta.roof_work as u64
                        } else {
                            candidate.meta.full_work as u64
                        },
                        error_pixels: projected.error_pixels,
                        reason,
                        node_z,
                        footprint: chunk.footprint,
                        gap: projected.gap,
                        // The legacy cube dataset keeps its single equal-share order.
                        late: chunk.footprint && (warm_only || projected.size < SPECK_PIXELS),
                    });
                }
            }
            let reach = if chunk.has_lod_history {
                KEEP_MARGIN
            } else {
                ADMIT_MARGIN
            };
            if nearest <= reach {
                for r in ranked {
                    if r.gap > 0. {
                        beside.push(r);
                    } else {
                        cells[r.cell].push(r);
                    }
                }
            }
        }
        roof_specks_to_fit(&mut cells, remaining);
        for cell in &mut cells {
            cell.sort_by(rank_cmp);
        }
        let count = cells.iter().map(Vec::len).sum::<usize>();
        let mut admitted = Vec::with_capacity(count.min((remaining / 3) as usize));
        // Membership only: iteration order never affects the result.
        let mut unique = HashSet::with_capacity(count);
        let mut work = 0u64;
        // A selected canonical object is admitted first at full geometry. It
        // never silently degrades to a roof to make a quota fit.
        let mut selected = cells
            .iter()
            .flat_map(|cell| cell.iter())
            .filter(|ranked| ranked.selected)
            .collect::<Vec<_>>();
        selected.sort_by(|a, b| rank_cmp(a, b));
        for ranked in selected {
            if work.saturating_add(ranked.work) <= remaining
                && unique.insert(ranked.candidate.meta.global_id.as_str())
            {
                work += ranked.work;
                admitted.push(ranked);
            }
        }
        share_cells(&cells, remaining, &mut work, &mut unique, &mut admitted);
        let count = unique.len() as u64;
        // Shapes beside the screen use only the work left after every
        // on-screen shape, nearest first.
        beside.sort_by(|a, b| a.gap.total_cmp(&b.gap).then_with(|| rank_cmp(a, b)));
        for ranked in &beside {
            if work.saturating_add(ranked.work) <= remaining
                && unique.insert(ranked.candidate.meta.global_id.as_str())
            {
                work += ranked.work;
                admitted.push(ranked);
            }
        }
        let mut chunks: BTreeMap<&str, Vec<(u32, &str, FootprintLod, bool)>> = BTreeMap::new();
        let mut transitions = Vec::new();
        let mut transition_count = 0u64;
        for ranked in admitted {
            if ranked.footprint {
                if ranked.candidate.previous_lod != Some(ranked.lod) {
                    transition_count += 1;
                }
                if transitions.len() < LOD_DIAGNOSTIC_LIMIT {
                    transitions.push(LodDiagnostic {
                        global_id: ranked.candidate.meta.global_id.clone(),
                        lod: ranked.lod,
                        reason: ranked.reason,
                        error_pixels: ranked.error_pixels,
                    });
                }
            }
            chunks.entry(ranked.chunk).or_default().push((
                ranked.candidate.index,
                ranked.candidate.meta.global_id.as_str(),
                ranked.lod,
                ranked.gap == 0.,
            ));
        }
        drop(unique);
        // The result borrows the candidates' IDs, so it is serialized before
        // this frame's LOD history is written back below.
        let mut history = Vec::with_capacity(chunks.len());
        let chunks = chunks
            .into_iter()
            .map(|(key, mut entries)| {
                entries.sort_by_key(|e| e.0);
                if self
                    .candidates
                    .get(key)
                    .is_some_and(|chunk| chunk.footprint)
                {
                    history.push((key, entries.iter().map(|e| (e.0, e.2)).collect::<Vec<_>>()));
                }
                AdmissionChunk {
                    key,
                    indices: entries.iter().map(|e| e.0).collect(),
                    roof_only: entries.iter().map(|e| e.2 == FootprintLod::Roof).collect(),
                    on_screen: entries.iter().map(|e| e.3).collect(),
                    global_ids: entries.into_iter().map(|e| e.1).collect(),
                }
            })
            .collect();
        let result = Admission {
            chunks,
            count,
            submitted_work: other_work.saturating_add(work),
            selected_ids: self.selected.iter().map(String::as_str).collect(),
            transitions,
            transition_count,
        };
        let json = serde_json::to_string(&result).map_err(json_error);
        drop(result);
        // The footprint LOD bit is part of the already accounted Candidate
        // allocation. Retain history only for this frame's canonical objects.
        for chunk in self
            .candidates
            .values_mut()
            .filter(|chunk| chunk.has_lod_history)
        {
            for candidate in &mut chunk.candidates {
                candidate.previous_lod = None;
            }
            chunk.has_lod_history = false;
        }
        for (key, entries) in history {
            if let Some(chunk) = self.candidates.get_mut(key) {
                chunk.has_lod_history = true;
                for (index, lod) in entries {
                    chunk.candidates[index as usize].previous_lod = Some(lod);
                }
            }
        }
        json
    }
}

impl Default for KoreaRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl KoreaRuntime {
    pub fn with_limits(limits: RuntimeLimits) -> Self {
        Self {
            limits,
            dataset_id: String::new(),
            building_representation: String::new(),
            footprint_workspace_bytes: 0,
            roots: Vec::new(),
            subway_keys: Vec::new(),
            stubs: BTreeMap::new(),
            nodes: BTreeMap::new(),
            node_catalog_bytes: BTreeMap::new(),
            resources: BTreeMap::new(),
            candidates: BTreeMap::new(),
            next_candidate_catalog_id: 0,
            covered_footprints: BTreeMap::new(),
            covered_footprint_bytes: 0,
            grounds: BTreeMap::new(),
            blocked: BTreeMap::new(),
            selected: BTreeSet::new(),
            rendering: BTreeSet::new(),
            protected_nodes: BTreeSet::new(),
            catalog_retain: None,
            refined_nodes: BTreeSet::new(),
            refined_flat_nodes: BTreeSet::new(),
            budget_needs: BTreeMap::new(),
            terrain_enabled: true,
            lod_target: None,
            terrain_window: None,
            details_active: false,
            catalog_bytes: 0,
            tick: 0,
        }
    }

    fn usage(&self) -> RuntimeUsage {
        let candidate_bytes = self.candidates.values().map(|c| c.cpu_bytes).sum::<u64>();
        let ground_bytes = self.grounds.values().map(|g| g.cpu_bytes).sum::<u64>();
        let selection_bytes = self
            .selected
            .iter()
            .map(|id| id.capacity() as u64 + 96)
            .sum::<u64>();
        let mut usage = RuntimeUsage {
            cpu_bytes: self.catalog_bytes
                + candidate_bytes
                + ground_bytes
                + selection_bytes
                + self.footprint_workspace_bytes,
            catalog_bytes: self.catalog_bytes,
            candidate_bytes,
            ground_bytes,
            selection_bytes,
            workspace_bytes: self.footprint_workspace_bytes,
            ..RuntimeUsage::default()
        };
        for r in self.resources.values() {
            if r.state == State::Ready {
                usage.cpu_bytes = usage.cpu_bytes.saturating_add(r.spec.cpu);
                usage.gpu_bytes = usage.gpu_bytes.saturating_add(r.spec.gpu);
            } else if matches!(r.state, State::CachedCpu | State::Reupload) {
                usage.cpu_bytes = usage.cpu_bytes.saturating_add(r.spec.cpu);
                if r.state == State::Reupload {
                    usage.reserved_gpu_bytes = usage.reserved_gpu_bytes.saturating_add(r.spec.gpu);
                }
            } else if r.state.reserved() {
                // The descriptor reserves the complete decoded resource,
                // including future native candidate/ground ownership. As that
                // ownership is registered, consume its reservation instead of
                // charging the same bytes a second time at the decode peak.
                usage.reserved_cpu_bytes = usage.reserved_cpu_bytes.saturating_add(
                    r.spec
                        .cpu
                        .saturating_sub(self.resource_aux_cpu(&r.spec.key)),
                );
                usage.reserved_gpu_bytes = usage.reserved_gpu_bytes.saturating_add(r.spec.gpu);
                if !matches!(r.state, State::Reserved | State::Reupload) {
                    usage.transient_bytes = usage.transient_bytes.saturating_add(r.spec.transient);
                }
            }
            if r.state == State::Requested {
                usage.network += 1;
            }
            if r.state == State::Decoding {
                usage.decode += 1;
            }
        }
        usage
    }

    fn check_owned_addition(&self, bytes: u64) -> Result<(), String> {
        let usage = self.usage();
        if usage
            .cpu_bytes
            .saturating_add(usage.reserved_cpu_bytes)
            .saturating_add(bytes)
            > self.limits.cpu_bytes
        {
            return Err("Retained national catalog/candidate data exceeds owned CPU budget".into());
        }
        Ok(())
    }

    fn resource_aux_cpu(&self, key: &str) -> u64 {
        self.candidates
            .get(key)
            .map_or(0, |c| c.cpu_bytes)
            .saturating_add(self.grounds.get(key).map_or(0, |g| g.cpu_bytes))
    }

    fn check_resource_owned_addition(&self, key: &str, bytes: u64) -> Result<(), String> {
        let credit = self.resources.get(key).map_or(0, |resource| {
            if matches!(
                resource.state,
                State::Reserved | State::Requested | State::Downloaded | State::Decoding
            ) {
                resource
                    .spec
                    .cpu
                    .saturating_sub(self.resource_aux_cpu(key))
                    .min(bytes)
            } else {
                0
            }
        });
        self.check_owned_addition(bytes.saturating_sub(credit))
    }

    fn resource_ready(&self, key: &str) -> bool {
        self.resources
            .get(key)
            .is_some_and(|r| r.state == State::Ready)
    }

    fn remove_footprint_coverage(&mut self, key: &str) {
        if let Some(catalogs) = self.covered_footprints.remove(key) {
            let bytes = footprint_coverage_bytes(key, &catalogs);
            self.covered_footprint_bytes -= bytes;
            self.catalog_bytes -= bytes;
        }
    }
    fn node_ready(&self, key: &str, terrain: bool) -> bool {
        self.nodes
            .get(key)
            .is_some_and(|node| node_resources(node, terrain).all(|key| self.resource_ready(key)))
    }
    fn node_surface_ready(&self, key: &str) -> bool {
        self.nodes.get(key).is_some_and(|node| {
            node.terrain
                .as_ref()
                .is_none_or(|terrain| self.resource_ready(&terrain.key))
        })
    }
    fn coverage_ready(&self, key: &str, target: u32, terrain: bool) -> bool {
        let Some(node) = self.nodes.get(key) else {
            return false;
        };
        self.node_ready(key, terrain)
            || (node.z < target
                && !node.children.is_empty()
                && node
                    .children
                    .iter()
                    .all(|child| self.coverage_ready(&child.key, target, terrain)))
    }
    fn retain_coverage(
        &self,
        key: &str,
        target: u32,
        terrain: bool,
        wanted: &mut BTreeSet<String>,
    ) {
        let Some(node) = self.nodes.get(key) else {
            return;
        };
        if self.node_ready(key, terrain) {
            wanted.extend(node_resources(node, terrain).cloned());
        } else if node.z < target && !node.children.is_empty() {
            if terrain
                && let Some(surface) = &node.terrain
                && self.resource_ready(&surface.key)
            {
                wanted.insert(surface.key.clone());
            }
            for child in &node.children {
                self.retain_coverage(&child.key, target, terrain, wanted);
            }
        }
    }
    fn update_lod_target(&mut self, zoom: f64) -> u32 {
        let mut target = self
            .lod_target
            .unwrap_or((zoom.floor() as i32).clamp(7, 13) as u32);
        while target < LEAF_ZOOM && zoom >= f64::from(target) + LOD_ENTER_ZOOM {
            target += 1;
        }
        while target > 7 && zoom < target as f64 - 0.15 {
            target -= 1;
        }
        self.lod_target = Some(target);
        target
    }
    fn hierarchy_bounds(&mut self, view: &View, target: u32) -> [f64; 4] {
        let padded = padded_bounds(view.bounds, VIEW_GUARD_BAND);
        if !view.ground {
            self.terrain_window = None;
            return padded;
        }
        if let Some((previous_target, bounds)) = self.terrain_window
            && previous_target == target
            && contains_bounds(&bounds, &view.bounds)
            && contains_bounds(&padded_bounds(padded, VIEW_GUARD_BAND), &bounds)
        {
            return bounds;
        }
        self.terrain_window = Some((target, padded));
        padded
    }
    fn detail_complete(&self, meta: &BuildingMetadata) -> bool {
        !meta.detail_piece_keys.is_empty()
            && meta
                .detail_piece_keys
                .iter()
                .all(|k| self.resource_ready(k) && self.rendering.contains(k))
            && meta
                .terrain_keys
                .iter()
                .all(|k| self.resource_ready(k) && self.rendering.contains(k))
    }

    fn page_spec(&self, key: &str, page: &str) -> Result<ResourceSpec, String> {
        let stub = self.stubs.get(key).ok_or("Missing quadtree node stub")?;
        let page_bytes = if stub.page_bytes == 0 {
            PAGE_RESERVATION
        } else {
            stub.page_bytes
        };
        Ok(ResourceSpec {
            key: page.to_owned(),
            kind: Kind::Page,
            node: key.to_owned(),
            detail_zoom: None,
            origin: stub.origin,
            bounds: stub.bounds,
            payloads: vec![RequestedPayload {
                role: "page".into(),
                payload: Payload {
                    url: stub.url.clone(),
                    byte_length: page_bytes,
                    compressed_byte_length: page_bytes,
                    sha256: stub.page_sha256.clone(),
                    uncompressed_sha256: String::new(),
                },
            }],
            terrain_keys: Vec::new(),
            // Parsed node and cloned resource/child descriptors outlive the
            // transfer. Replace this estimate with measured ownership.
            cpu: page_bytes.saturating_mul(4).saturating_add(4096),
            gpu: 0,
            // JS raw+UTF16 text, WASM UTF8 handoff and parsing temporary.
            transient: page_bytes.saturating_mul(6),
            work: 0,
            instances: 0,
            geometry: [0, 0],
        })
    }

    fn reserve_pages(
        &mut self,
        nodes: &[&str],
        branch: &str,
        wanted: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        let pages = nodes.iter().map(|key| page_key(key)).collect::<Vec<_>>();
        wanted.extend(pages.iter().cloned());
        if self.blocked.contains_key(branch) {
            return Ok(());
        }
        let mut cpu = 0u64;
        let mut additions = Vec::new();
        for (node, page) in nodes.iter().zip(&pages) {
            match self.resources.get(page) {
                Some(resource) if resource.state == State::Failed => {
                    self.blocked
                        .insert(branch.to_owned(), "failed:dependency".into());
                    return Ok(());
                }
                Some(resource) if resource.state == State::Dormant => {
                    cpu = cpu.saturating_add(resource.spec.cpu);
                }
                Some(_) => {}
                None => {
                    let spec = self.page_spec(node, page)?;
                    let bytes = spec_bytes(&spec);
                    cpu = cpu.saturating_add(spec.cpu).saturating_add(bytes);
                    additions.push((spec, bytes));
                }
            }
        }
        // Reserve both the temporary page descriptors and their resulting
        // catalog together, so an unaffordable sibling cannot partially grow it.
        if self.check_owned_addition(cpu).is_err() {
            self.block_budget(branch, cpu, 0);
            return Ok(());
        }
        for (spec, bytes) in additions {
            self.catalog_bytes += bytes;
            self.resources.insert(
                spec.key.clone(),
                Resource {
                    spec,
                    state: State::Dormant,
                    used_at: self.tick,
                },
            );
        }
        self.reserve_group(&pages, branch);
        Ok(())
    }

    fn collect_footprint_resources(
        &mut self,
        render_nodes: &BTreeSet<String>,
        render_ancestry: &BTreeSet<String>,
        view: &View,
        render_resources: &mut BTreeSet<String>,
        wanted: &mut BTreeSet<String>,
        kept_in_flight: &mut BTreeSet<String>,
    ) {
        let mut visible = BTreeMap::new();
        let retain = padded_bounds(view.bounds, RETAIN_PADDING);
        for node_key in render_ancestry {
            let Some(node) = self.nodes.get(node_key) else {
                continue;
            };
            let rendering = render_nodes.contains(node_key);
            for overview in &node.overview {
                let resource = &self.resources[&overview.key];
                // Ready ancestors retain actual polygon fallback during
                // independent child downloads. Do not start loading unused
                // intermediate ancestors anew.
                // Resident chunks stay while their view box overlaps, even hidden
                // beside the camera, so panning back never re-uploads them. Only a
                // chunk that is not loaded yet must be in the camera frustum.
                let resident = matches!(
                    resource.state,
                    State::Ready | State::CachedCpu | State::Reupload
                );
                if resource.spec.detail_visible_at(view.zoom)
                    && ((resident && intersects(&overview.bounds, &retain))
                        || (rendering
                            && intersects(&overview.bounds, &view.bounds)
                            && frustum_sees(view, &overview.bounds)
                            && dense_enough(view, &resource.spec)))
                {
                    visible.insert(resource.spec.key.as_str(), resource);
                }
            }
        }
        // Ground LOD can coarsen under the work budget or a pitched camera.
        // Keep finer polygons whose ground can be reanchored to a rendered node;
        // pending chunks in the same area may also finish normally.
        let terrain_bounds = render_nodes
            .iter()
            .filter_map(|key| self.nodes.get(key).map(|node| &node.bounds))
            .collect::<Vec<_>>();
        let mut pending = 0;
        for resource in self.resources.values() {
            if resource.spec.kind != Kind::Overview {
                continue;
            }
            pending += usize::from(resource.state.reserved());
            if !matches!(resource.state, State::Dormant | State::Failed)
                && resource.spec.detail_visible_at(view.zoom)
                && (if matches!(
                    resource.state,
                    State::Ready | State::CachedCpu | State::Reupload
                ) {
                    intersects(&resource.spec.bounds, &retain)
                } else {
                    intersects(&resource.spec.bounds, &view.bounds)
                        && frustum_sees(view, &resource.spec.bounds)
                        && dense_enough(view, &resource.spec)
                })
                && !visible.contains_key(resource.spec.key.as_str())
                && terrain_bounds
                    .iter()
                    .any(|bounds| intersects(bounds, &resource.spec.bounds))
            {
                visible.insert(resource.spec.key.as_str(), resource);
            }
        }
        // A transfer the camera just turned or zoomed away from may finish
        // within the margin that keeps a loaded chunk drawn beside the view,
        // so turning back does not request it again. It is not wanted:
        // memory a waiting request needs, or a wanted request it keeps from
        // the network, still cancels it (`eviction_candidates`), and leaving
        // the margin cancels it on the next plan. It does not count against
        // the pending limit, so it never holds back new requests.
        for resource in self.resources.values() {
            if resource.spec.kind == Kind::Overview
                && matches!(
                    resource.state,
                    State::Requested | State::Downloaded | State::Decoding
                )
                && !visible.contains_key(resource.spec.key.as_str())
                && resource.spec.detail_visible_at(view.zoom)
                && intersects(&resource.spec.bounds, &retain)
                && dense_enough_to_keep(view, &resource.spec)
            {
                kept_in_flight.insert(resource.spec.key.clone());
                pending -= 1;
            }
        }

        let mut ready_catalogs = BTreeSet::new();
        if !self.covered_footprints.is_empty() {
            for (key, resource) in &visible {
                if resource.state == State::Ready
                    && let Some(chunk) = self.candidates.get(*key)
                {
                    ready_catalogs.insert(chunk.catalog_id);
                }
            }
        }
        let available = |catalogs: &[u64]| catalogs.iter().all(|id| ready_catalogs.contains(id));
        let mut discarded_bytes = 0;
        self.covered_footprints.retain(|key, catalogs| {
            let keep = available(catalogs);
            if !keep {
                discarded_bytes += footprint_coverage_bytes(key, catalogs);
            }
            keep
        });
        self.covered_footprint_bytes -= discarded_bytes;
        self.catalog_bytes -= discarded_bytes;

        struct Chunk<'a> {
            resource: &'a Resource,
            zoom: u32,
            catalog: Option<&'a CandidateChunk>,
        }
        impl<'a> Chunk<'a> {
            fn candidates(&self) -> &'a [Candidate] {
                self.catalog.map_or(&[], |chunk| &chunk.candidates)
            }
        }
        let chunks = visible
            .into_iter()
            .filter(|(key, _)| !self.covered_footprints.contains_key(*key))
            .map(|(key, resource)| Chunk {
                resource,
                zoom: resource.spec.footprint_zoom(),
                catalog: self.candidates.get(key),
            })
            .collect::<Vec<_>>();
        // Only IDs owned by a coarser chunk can affect fallback retention.
        // For a single visible LOD, there is no per-building work here.
        let finest_ready = chunks
            .iter()
            .filter(|chunk| chunk.resource.state == State::Ready && !chunk.candidates().is_empty())
            .map(|chunk| chunk.zoom)
            .max()
            .unwrap_or(0);
        let mut coverage = HashMap::new();
        for chunk in chunks.iter().filter(|chunk| chunk.zoom < finest_ready) {
            for candidate in chunk.candidates() {
                coverage.insert(candidate.meta.global_id.as_str(), None);
            }
        }
        if !coverage.is_empty() {
            for chunk in &chunks {
                let Some(catalog) = chunk.catalog else {
                    continue;
                };
                if chunk.resource.state != State::Ready {
                    continue;
                }
                for candidate in &catalog.candidates {
                    if let Some(witness) = coverage.get_mut(candidate.meta.global_id.as_str())
                        && witness.is_none_or(|(zoom, _)| zoom < chunk.zoom)
                    {
                        *witness = Some((chunk.zoom, catalog.catalog_id));
                    }
                }
            }
        }
        let has_selection = !self.selected.is_empty();
        let mut new_coverage = Vec::new();
        let mut chunks = chunks
            .into_iter()
            .filter(|chunk| {
                if chunk.zoom >= finest_ready || chunk.candidates().is_empty() {
                    return true;
                }
                let witnesses = chunk
                    .candidates()
                    .iter()
                    .map(|candidate| {
                        let (zoom, id) = coverage
                            .get(candidate.meta.global_id.as_str())
                            .copied()
                            .flatten()?;
                        (zoom > chunk.zoom).then_some(id)
                    })
                    .collect::<Option<BTreeSet<_>>>();
                if let Some(witnesses) = witnesses {
                    new_coverage.push((chunk.resource.spec.key.clone(), witnesses));
                    false
                } else {
                    true
                }
            })
            .map(|chunk| {
                let key = &chunk.resource.spec.key;
                let priority = (
                    has_selection
                        && chunk
                            .candidates()
                            .iter()
                            .any(|c| self.selected.contains(&c.meta.global_id)),
                    self.rendering.contains(key),
                    chunk.resource.state == State::Ready,
                );
                (
                    priority,
                    bounds_screen_distance(chunk.resource.spec.bounds, view),
                    key.clone(),
                )
            })
            .collect::<Vec<_>>();
        if !new_coverage.is_empty() {
            let usage = self.usage();
            let mut remaining = self
                .limits
                .cpu_bytes
                .saturating_sub(usage.cpu_bytes.saturating_add(usage.reserved_cpu_bytes))
                .min(FOOTPRINT_COVERAGE_LIMIT.saturating_sub(self.covered_footprint_bytes));
            for (key, witnesses) in new_coverage {
                let catalogs: Box<[_]> = witnesses.into_iter().collect();
                let bytes = footprint_coverage_bytes(&key, &catalogs);
                if bytes <= remaining {
                    remaining -= bytes;
                    self.covered_footprint_bytes += bytes;
                    self.catalog_bytes += bytes;
                    self.covered_footprints.insert(key, catalogs);
                } else {
                    // Retain the decoded catalog if its smaller replacement
                    // cannot fit. Evicting both would repeat this same request.
                    wanted.insert(key);
                }
            }
        }
        chunks.sort_unstable_by(|(a_rank, a_distance, a), (b_rank, b_distance, b)| {
            b_rank
                .cmp(a_rank)
                .then_with(|| a_distance.total_cmp(b_distance))
                .then_with(|| a.cmp(b))
        });

        let max_pending = self
            .limits
            .network
            .saturating_add(self.limits.decode)
            .max(1);
        for (_, _, key) in chunks {
            let resource = &self.resources[&key];
            let state = resource.state;
            if state == State::Ready {
                // A chunk kept only by the padding, out of the frustum or
                // shrunk to a speck by a zoom out stays drawn but is not
                // wanted, so memory pressure may still evict it (last).
                if intersects(&resource.spec.bounds, &view.bounds)
                    && frustum_sees(view, &resource.spec.bounds)
                    && dense_enough_to_keep(view, &resource.spec)
                {
                    wanted.insert(key.clone());
                }
                render_resources.insert(key);
            } else if state.reserved() {
                wanted.insert(key);
            } else if state != State::Failed && pending < max_pending {
                let branch = format!("footprint:{key}");
                if self.reserve_group(std::slice::from_ref(&key), &branch) {
                    pending += 1;
                    wanted.insert(key);
                }
            }
        }
    }

    fn collect_node(
        &mut self,
        key: &str,
        target: u32,
        view: &View,
        visible_bounds: &[f64; 4],
        render: &mut BTreeSet<String>,
        wanted: &mut BTreeSet<String>,
    ) -> Result<bool, String> {
        let terrain_needed = view.ground && intersects(&self.stubs[key].bounds, visible_bounds);
        if !self.nodes.contains_key(key) {
            self.reserve_pages(&[key], key, wanted)?;
            return Ok(!terrain_needed);
        }
        let node = self.nodes.get(key).unwrap();
        let z = node.z;
        // Once all four children have covered a node, it stays refined, so an
        // evicted and pruned off-screen sibling does not bring back the parent
        // overview and every sibling page and chunk.
        let refined = if view.ground {
            &self.refined_nodes
        } else {
            &self.refined_flat_nodes
        };
        let activated = refined.contains(key);
        // A completed child coverage no longer depends on its parent's large
        // overview owner. Check it before parent readiness, otherwise evicting
        // an unused parent restarts the entire refinement/download sequence.
        if z < target
            && !node.children.is_empty()
            && (activated
                || node
                    .children
                    .iter()
                    .all(|child| self.coverage_ready(&child.key, target, view.ground)))
        {
            // Keep the small ancestor terrain for work/neighbor coarsening,
            // while the children replace the ancestor overview allocation.
            let ready_surface = node
                .terrain
                .as_ref()
                .filter(|t| view.ground && self.resource_ready(&t.key));
            if let Some(surface) = ready_surface {
                wanted.insert(surface.key.clone());
            }
            let can_cover = terrain_needed && ready_surface.is_some();
            let mut visible_children = node
                .children
                .iter()
                .filter(|child| intersects(&child.bounds, &view.bounds))
                .map(|child| {
                    (
                        bounds_screen_distance(child.bounds, view),
                        child.key.clone(),
                    )
                })
                .collect::<Vec<_>>();
            if !activated {
                let bytes = key.len() as u64 + 96;
                if self.check_owned_addition(bytes).is_ok() {
                    self.catalog_bytes += bytes;
                    if view.ground {
                        self.refined_nodes.insert(key.to_owned());
                    } else {
                        self.refined_flat_nodes.insert(key.to_owned());
                    }
                }
            }
            visible_children.sort_unstable_by(|(a_distance, a), (b_distance, b)| {
                a_distance.total_cmp(b_distance).then_with(|| a.cmp(b))
            });
            let mut covered = true;
            for (_, child) in visible_children {
                // After the first complete four-child switch, restore an
                // evicted sibling locally when the camera includes it again.
                covered &=
                    self.collect_node(&child, target, view, visible_bounds, render, wanted)?;
            }
            if !covered && can_cover {
                // Draw a complete parent while visible child terrain loads.
                // Keep child requests in flight and leave other branches alone.
                render.retain(|child| !is_descendant(child, key));
                render.insert(key.to_owned());
                covered = true;
            }
            return Ok(covered);
        }
        if !self.node_ready(key, view.ground) {
            let keys = node_resources(node, view.ground)
                .cloned()
                .collect::<Vec<_>>();
            self.reserve_group(&keys, key);
            wanted.extend(keys);
            let surface_ready = self.node_surface_ready(key);
            if !view.ground || surface_ready {
                render.insert(key.to_owned());
            }
            return Ok(!terrain_needed || surface_ready);
        }
        let parent_resources = node_resources(node, view.ground).cloned();
        wanted.extend(parent_resources);
        if z >= target
            || node.children.is_empty()
            || self
                .blocked
                .get(key)
                .is_some_and(|reason| reason != "budget")
        {
            render.insert(key.to_owned());
            return Ok(true);
        }
        let pages = node
            .children
            .iter()
            .filter(|child| !self.nodes.contains_key(&child.key))
            .map(|child| child.key.clone())
            .collect::<Vec<_>>();
        if !pages.is_empty() {
            let pages = pages.iter().map(String::as_str).collect::<Vec<_>>();
            self.reserve_pages(&pages, key, wanted)?;
        } else {
            let mut keys = Vec::new();
            for child in &node.children {
                if self.coverage_ready(&child.key, target, view.ground) {
                    self.retain_coverage(&child.key, target, view.ground, wanted);
                } else {
                    keys.extend(node_resources(&self.nodes[&child.key], view.ground).cloned());
                }
            }
            self.reserve_group(&keys, key);
            wanted.extend(keys);
        }
        render.insert(key.to_owned());
        Ok(true)
    }

    fn reserve_group(&mut self, keys: &[String], branch: &str) -> bool {
        if self.blocked.contains_key(branch) {
            return false;
        }
        let unique: BTreeSet<&String> = keys.iter().collect();
        let mut cpu = 0u64;
        let mut gpu = 0u64;
        for key in &unique {
            let Some(r) = self.resources.get(*key) else {
                self.blocked.insert(branch.to_owned(), "dependency".into());
                return false;
            };
            if r.state == State::Failed {
                self.blocked
                    .insert(branch.to_owned(), "failed:dependency".into());
                return false;
            }
            if r.state == State::Dormant {
                cpu = cpu.saturating_add(r.spec.cpu);
                gpu = gpu.saturating_add(r.spec.gpu);
            } else if r.state == State::CachedCpu {
                gpu = gpu.saturating_add(r.spec.gpu);
            }
        }
        let usage = self.usage();
        if usage
            .cpu_bytes
            .saturating_add(usage.reserved_cpu_bytes)
            .saturating_add(cpu)
            > self.limits.cpu_bytes
            || usage
                .gpu_bytes
                .saturating_add(usage.reserved_gpu_bytes)
                .saturating_add(gpu)
                > self.limits.gpu_bytes
        {
            self.block_budget(branch, cpu, gpu);
            return false;
        }
        self.budget_needs.remove(branch);
        for key in unique {
            if let Some(r) = self.resources.get_mut(key) {
                match r.state {
                    State::Dormant => r.state = State::Reserved,
                    State::CachedCpu => r.state = State::Reupload,
                    _ => {}
                }
            }
        }
        true
    }

    fn block_budget(&mut self, branch: &str, cpu: u64, gpu: u64) {
        self.blocked.insert(branch.to_owned(), "budget".into());
        self.budget_needs
            .insert(branch.to_owned(), BudgetNeed { cpu, gpu });
    }

    fn start_requests(
        &mut self,
        wanted: &BTreeSet<String>,
        usage: &mut RuntimeUsage,
    ) -> Vec<Request> {
        let count = self.limits.network.saturating_sub(usage.network);
        if count == 0 {
            return Vec::new();
        }
        let mut requests = Vec::new();
        // Both collections are ordered by key, so scanning wanted keys
        // preserves request order without walking every dormant descriptor.
        for key in wanted {
            if requests.len() >= count {
                break;
            }
            let Some(r) = self.resources.get_mut(key) else {
                continue;
            };
            if r.state != State::Reserved
                || usage.transient_bytes.saturating_add(r.spec.transient)
                    > self.limits.transient_bytes
            {
                continue;
            }
            usage.transient_bytes += r.spec.transient;
            usage.network += 1;
            r.state = State::Requested;
            requests.push(Request {
                key: r.spec.key.clone(),
                kind: r.spec.kind,
                node_key: r.spec.node.clone(),
                origin: r.spec.origin,
                bounds: r.spec.bounds,
                payloads: r.spec.payloads.clone(),
                cpu_bytes: r.spec.cpu,
                gpu_bytes: r.spec.gpu,
                transient_bytes: r.spec.transient,
                work: r.spec.work,
            });
        }
        requests
    }

    fn eviction_candidates(
        &self,
        wanted: &BTreeSet<String>,
        render: &BTreeSet<String>,
        kept_in_flight: &BTreeSet<String>,
        view: &View,
        usage: &RuntimeUsage,
    ) -> Vec<String> {
        let owned_cpu = usage.cpu_bytes.saturating_add(usage.reserved_cpu_bytes);
        let owned_gpu = usage.gpu_bytes.saturating_add(usage.reserved_gpu_bytes);
        let soft_cpu = owned_cpu.saturating_sub(self.limits.cpu_bytes * 3 / 4);
        let soft_gpu = owned_gpu.saturating_sub(self.limits.gpu_bytes * 3 / 4);
        // Memory a waiting request needs now, as opposed to the soft headroom.
        let hard_cpu = self
            .budget_needs
            .values()
            .map(|need| {
                owned_cpu
                    .saturating_add(need.cpu)
                    .saturating_sub(self.limits.cpu_bytes)
            })
            .max()
            .unwrap_or(0);
        let hard_gpu = self
            .budget_needs
            .values()
            .map(|need| {
                owned_gpu
                    .saturating_add(need.gpu)
                    .saturating_sub(self.limits.gpu_bytes)
            })
            .max()
            .unwrap_or(0);
        let needed_cpu = hard_cpu.max(soft_cpu);
        let needed_gpu = hard_gpu.max(soft_gpu);
        let pressure = needed_cpu > 0 || needed_gpu > 0;
        // Chunks drawn but not wanted (kept beside the view, or footprint
        // chunks too sparse after a zoom out): only a waiting request may
        // take their memory, and only after every other candidate.
        let footprints = self.building_representation == FOOTPRINT_REPRESENTATION;
        let beside = |key: &str, r: &Resource| {
            render.contains(key)
                && r.spec.kind == Kind::Overview
                && r.state == State::Ready
                && (footprints || !intersects(&r.spec.bounds, &view.bounds))
        };
        // A kept transfer's memory is already reserved, so like a chunk kept
        // beside the view it yields only to memory a waiting request needs,
        // never to the soft headroom alone. It yields its network slot only to
        // a wanted request that the next plan could not start otherwise: the
        // transfers cancelled below whatever happens (reserved, not wanted,
        // not drawn, not kept) free their slots and transient room first, and
        // a kept transfer, the least recently used first, is given up only when
        // that lets the waiting request start.
        let mut kept = kept_in_flight
            .iter()
            .filter_map(|key| Some((self.resources.get(key)?, key)))
            .filter(|(r, key)| r.state == State::Requested && !wanted.contains(*key))
            .map(|(r, key)| (r.used_at, key.as_str(), r.spec.transient))
            .collect::<Vec<_>>();
        let mut yielding = BTreeSet::new();
        if !kept.is_empty() {
            kept.sort_unstable();
            let mut free = self.limits.network.saturating_sub(usage.network);
            let mut transient = usage.transient_bytes;
            for (key, r) in &self.resources {
                if r.state.reserved()
                    && !wanted.contains(key)
                    && !render.contains(key)
                    && !kept_in_flight.contains(key)
                {
                    free += usize::from(r.state == State::Requested);
                    if !matches!(r.state, State::Reserved | State::Reupload) {
                        transient = transient.saturating_sub(r.spec.transient);
                    }
                }
            }
            // Kept transfers before `given` are given up for requests that
            // start; a trial that would still not start one gives up none.
            let mut given = 0;
            for r in wanted.iter().filter_map(|key| self.resources.get(key)) {
                if r.state != State::Reserved {
                    continue;
                }
                let fits = |free: usize, transient: u64| {
                    free > 0
                        && transient.saturating_add(r.spec.transient) <= self.limits.transient_bytes
                };
                let (mut trial, mut trial_free, mut trial_transient) = (given, free, transient);
                while !fits(trial_free, trial_transient) && trial < kept.len() {
                    trial_free += 1;
                    trial_transient = trial_transient.saturating_sub(kept[trial].2);
                    trial += 1;
                }
                if fits(trial_free, trial_transient) {
                    given = trial;
                    free = trial_free - 1;
                    transient = trial_transient + r.spec.transient;
                }
            }
            yielding.extend(kept[..given].iter().map(|(_, key, _)| *key));
        }
        let mut candidates = self
            .resources
            .iter()
            .filter(|(key, r)| {
                (r.state.reserved()
                    && (hard_cpu > 0
                        || hard_gpu > 0
                        || !kept_in_flight.contains(*key)
                        || yielding.contains(key.as_str()))
                    || (pressure
                        && (r.state == State::Ready
                            || (r.state == State::CachedCpu && !self.cached_cpu_needed(r, view)))))
                    && !wanted.contains(*key)
                    && (!render.contains(*key)
                        || (beside(key, r) && (hard_cpu > 0 || hard_gpu > 0)))
            })
            .map(|(key, r)| {
                // A kept transfer, unless it yields its network slot, goes
                // with the chunks kept beside the view: only until a waiting
                // request has its memory, and before any of them.
                let kept = beside(key, r)
                    || (kept_in_flight.contains(key) && !yielding.contains(key.as_str()));
                (kept, !r.state.reserved(), r.used_at, key.clone())
            })
            .collect::<Vec<_>>();
        // Canceled transfers already release memory. Count them first so a
        // pan only drops resident GPU tiles needed to meet the budget.
        candidates.sort();
        let mut released_cpu = 0u64;
        let mut released_gpu = 0u64;
        let mut evictions = Vec::new();
        for (kept, resident, _, key) in candidates {
            if resident && released_cpu >= needed_cpu && released_gpu >= needed_gpu {
                break;
            }
            if kept && released_cpu >= hard_cpu && released_gpu >= hard_gpu {
                break;
            }
            let resource = &self.resources[&key];
            let auxiliary_cpu = self.resource_aux_cpu(&key);
            let owned_cpu = if matches!(
                resource.state,
                State::Reserved | State::Requested | State::Downloaded | State::Decoding
            ) {
                // Decoded auxiliary ownership consumes this reservation;
                // evicting it cannot release that same memory twice.
                resource.spec.cpu.max(auxiliary_cpu)
            } else {
                resource.spec.cpu.saturating_add(auxiliary_cpu)
            };
            released_cpu = released_cpu.saturating_add(owned_cpu);
            if resource.state != State::CachedCpu {
                released_gpu = released_gpu.saturating_add(resource.spec.gpu);
            }
            evictions.push(key);
        }
        evictions
    }

    fn discard_inactive_budget_blocks(&mut self, view: &View) {
        if self.budget_needs.is_empty() {
            return;
        }
        let usage = self.usage();
        let discard = self
            .budget_needs
            .iter()
            .filter_map(|(branch, need)| {
                let intersects_view = if branch == "subway" {
                    view.subway
                } else if let Some(spec) = branch
                    .strip_prefix("detail:")
                    .and_then(|key| self.resources.get(key).map(|r| &r.spec))
                {
                    view.ground && self.details_active && intersects(&spec.bounds, &view.bounds)
                } else if let Some(spec) = branch
                    .strip_prefix("footprint:")
                    .and_then(|key| self.resources.get(key).map(|r| &r.spec))
                {
                    view.buildings && intersects(&spec.bounds, &view.bounds)
                } else {
                    self.stubs
                        .get(branch)
                        .is_some_and(|stub| intersects(&stub.bounds, &view.bounds))
                };
                let fits = usage
                    .cpu_bytes
                    .saturating_add(usage.reserved_cpu_bytes)
                    .saturating_add(need.cpu)
                    <= self.limits.cpu_bytes
                    && usage
                        .gpu_bytes
                        .saturating_add(usage.reserved_gpu_bytes)
                        .saturating_add(need.gpu)
                        <= self.limits.gpu_bytes;
                (!intersects_view || fits).then_some(branch.clone())
            })
            .collect::<Vec<_>>();
        for branch in discard {
            self.budget_needs.remove(&branch);
            if self
                .blocked
                .get(&branch)
                .is_some_and(|reason| reason == "budget")
            {
                self.blocked.remove(&branch);
            }
        }
    }

    fn cached_cpu_needed(&self, resource: &Resource, view: &View) -> bool {
        if resource.spec.kind == Kind::Subway {
            return view.subway && intersects(&resource.spec.bounds, &view.bounds);
        }
        if resource.spec.kind == Kind::Terrain && !view.ground {
            return false;
        }
        let Ok((z, x, y)) = parse_key(&resource.spec.node) else {
            return false;
        };
        let target = self
            .lod_target
            .unwrap_or((view.zoom.floor() as i32).clamp(7, 13) as u32);
        if z > target {
            return false;
        }
        if resource.spec.kind == Kind::Detail {
            return view.buildings
                && view.ground
                && self.details_active
                && intersects(&resource.spec.bounds, &view.bounds);
        }
        // Refinement is atomic across four siblings. An out-of-view child's
        // terrain/overview remains a dependency while its parent intersects
        // the view, even before that parent has been reuploaded.
        let bounds = if z > 7 {
            self.stubs
                .get(&ancestor_key(z, x, y, z - 1))
                .map_or(&resource.spec.bounds, |stub| &stub.bounds)
        } else {
            &resource.spec.bounds
        };
        intersects(bounds, &view.bounds)
    }

    fn prune_dormant_catalog(&mut self) {
        loop {
            let candidate = self
                .nodes
                .iter()
                .find(|(key, node)| {
                    !self.protected_nodes.contains(*key)
                        && !self
                            .catalog_retain
                            .is_some_and(|retain| intersects(&node.bounds, &retain))
                        && node.children.iter().all(|c| {
                            !self.nodes.contains_key(&c.key)
                                && self
                                    .resources
                                    .get(&page_key(&c.key))
                                    .is_none_or(|r| !r.state.reserved())
                        })
                        && node_resource_keys(node).all(|key| {
                            self.resources
                                .get(key)
                                .is_none_or(|r| matches!(r.state, State::Dormant | State::Failed))
                        })
                })
                .map(|(key, _)| key.clone());
            let Some(key) = candidate else {
                break;
            };
            let node = self.nodes.remove(&key).unwrap();
            for refined in [&mut self.refined_nodes, &mut self.refined_flat_nodes] {
                if refined.remove(&key) {
                    self.catalog_bytes = self.catalog_bytes.saturating_sub(key.len() as u64 + 96);
                }
            }
            self.budget_needs.remove(&key);
            self.blocked.remove(&key);
            for key in node_resource_keys(&node) {
                self.remove_footprint_coverage(key);
                self.resources.remove(key);
                self.candidates.remove(key);
                self.grounds.remove(key);
            }
            for child in &node.children {
                self.stubs.remove(&child.key);
                if let Some(page) = self.resources.remove(&page_key(&child.key)) {
                    self.catalog_bytes = self.catalog_bytes.saturating_sub(spec_bytes(&page.spec));
                }
            }
            if let Some(bytes) = self.node_catalog_bytes.remove(&key) {
                self.catalog_bytes = self.catalog_bytes.saturating_sub(bytes);
            }
        }
    }

    fn balance_neighbors(&self, render: &mut BTreeSet<String>) {
        loop {
            let keys = render.iter().cloned().collect::<Vec<_>>();
            let mut replace = None;
            let mut omit = None;
            'pairs: for (i, a) in keys.iter().enumerate() {
                let Some(na) = self.nodes.get(a) else {
                    continue;
                };
                for b in keys.iter().skip(i + 1) {
                    let Some(nb) = self.nodes.get(b) else {
                        continue;
                    };
                    if na.z.abs_diff(nb.z) > 1 && adjacent(&na.bounds, &nb.bounds) {
                        let (fine, coarse) = if na.z > nb.z { (na, nb) } else { (nb, na) };
                        for z in (7..=coarse.z + 1).rev() {
                            let ancestor = ancestor_key(fine.z, fine.x, fine.y, z);
                            if self.node_surface_ready(&ancestor) {
                                replace = Some(ancestor);
                                break 'pairs;
                            }
                        }
                        omit = Some(fine.key.clone());
                        break 'pairs;
                    }
                }
            }
            if let Some(ancestor) = replace {
                render.retain(|key| !is_descendant(key, &ancestor));
                render.insert(ancestor);
            } else if let Some(key) = omit {
                render.remove(&key);
            } else {
                break;
            }
        }
    }

    fn bound_terrain_work(&self, render: &mut BTreeSet<String>, other_work: u64) {
        loop {
            let work = render
                .iter()
                .filter_map(|k| self.nodes.get(k))
                .filter_map(|n| n.terrain.as_ref())
                .fold(other_work, |sum, t| sum.saturating_add(t.work));
            if work <= self.limits.submitted_work {
                break;
            }
            let deepest = render
                .iter()
                .filter_map(|k| self.nodes.get(k))
                .filter(|n| n.z > 7)
                .max_by_key(|n| (n.z, n.x, n.y));
            let Some(node) = deepest else {
                if let Some(root) = render.iter().next_back().cloned() {
                    render.remove(&root);
                    continue;
                }
                break;
            };
            let parent = ancestor_key(node.z, node.x, node.y, node.z - 1);
            if !self.node_surface_ready(&parent) {
                // Missing coarser terrain must never permit an over-budget
                // submission. Keep the 2D basemap in that area until a later
                // plan can restore a coarser surface.
                let key = node.key.clone();
                render.remove(&key);
                continue;
            }
            render.retain(|key| !is_descendant(key, &parent));
            render.insert(parent);
            self.balance_neighbors(render);
        }
    }

    /// Full-geometry work of the footprint chunks drawn or loading in the
    /// camera's view: what the buildings on screen could use at most.
    fn building_demand(
        &self,
        rendered: &BTreeSet<String>,
        wanted: &BTreeSet<String>,
        view: &View,
    ) -> u64 {
        rendered
            .iter()
            .chain(wanted.iter().filter(|key| !rendered.contains(*key)))
            .filter_map(|key| self.resources.get(key))
            .filter(|r| {
                r.spec.kind == Kind::Overview
                    && r.state != State::Failed
                    && intersects(&r.spec.bounds, &view.bounds)
                    && frustum_sees(view, &r.spec.bounds)
            })
            .fold(0, |sum, r| sum.saturating_add(r.spec.work))
    }

    /// Terrain and buildings share one submitted-work budget. Ground alone
    /// may use all of it, so with a dense city on screen the buildings near
    /// the camera were left unadmitted while far terrain kept its finest
    /// grid. While the buildings in view could use more, coarsen terrain,
    /// farthest node group first, but never below half of the budget, so
    /// the ground stays continuous and nearby. Only ready parent surfaces are
    /// used: this is a preference, never a reason to drop terrain.
    fn share_terrain_work(
        &mut self,
        render: &mut BTreeSet<String>,
        wanted: &mut BTreeSet<String>,
        other_work: u64,
        demand: u64,
        view: &View,
    ) {
        let budget = self.limits.submitted_work.saturating_sub(other_work);
        let target = budget.saturating_sub(demand).max(budget / 2);
        let terrain_work = |nodes: &BTreeMap<String, NodePage>, render: &BTreeSet<String>| {
            render
                .iter()
                .filter_map(|k| nodes.get(k)?.terrain.as_ref())
                .fold(0u64, |sum, t| sum.saturating_add(t.work))
        };
        while terrain_work(&self.nodes, render) > target {
            // Each parent with the work of its children drawn now and the
            // depth of the nearest one. A parent over a deeper descendant
            // would also swallow that finer ground, so it is not a choice.
            let mut parents: BTreeMap<String, (u64, f64, f64, bool)> = BTreeMap::new();
            for node in render.iter().filter_map(|k| self.nodes.get(k)) {
                for z in 7..node.z {
                    let parent = ancestor_key(node.z, node.x, node.y, z);
                    let entry =
                        parents
                            .entry(parent)
                            .or_insert((0, f64::INFINITY, f64::INFINITY, true));
                    if z + 1 == node.z {
                        entry.0 += node.terrain.as_ref().map_or(0, |t| t.work);
                        entry.1 = entry.1.min(nearest_depth(view, &node.bounds));
                        entry.2 = entry.2.min(bounds_screen_distance(node.bounds, view));
                    } else {
                        entry.3 = false;
                    }
                }
            }
            let mut choices = parents
                .into_iter()
                .filter_map(|(parent, (children, depth, offset, direct))| {
                    let node = self.nodes.get(&parent)?;
                    let work = node.terrain.as_ref().map_or(0, |t| t.work);
                    (direct && children > work).then_some((depth, offset, parent))
                })
                .collect::<Vec<_>>();
            // Farthest first; at the same depth (a row across the screen),
            // the side away from the screen center.
            choices.sort_by(|(a, a_offset, a_key), (b, b_offset, b_key)| {
                b.total_cmp(a)
                    .then_with(|| b_offset.total_cmp(a_offset))
                    .then_with(|| a_key.cmp(b_key))
            });
            let before = terrain_work(&self.nodes, render);
            // A parent surface released while the camera was closer (only
            // ready ancestors are kept wanted) is requested again, so the
            // ground can give way once it arrives instead of starving the
            // buildings for as long as the camera rests.
            let mut missing = Vec::new();
            // Rebalancing may coarsen a neighbor too, or omit one whose
            // parent surface is not ready. Omitting would leave a hole in
            // the ground, so only a result that still covers every area
            // drawn before (by the same node or an ancestor) is taken.
            // The trial's work, and whether rebalancing also coarsened ground
            // outside the replaced parent.
            let coarsen = |parent: &String| {
                let mut trial = render.clone();
                trial.retain(|key| !is_descendant(key, parent));
                trial.insert(parent.clone());
                self.balance_neighbors(&mut trial);
                let work = terrain_work(&self.nodes, &trial);
                let spread = render
                    .iter()
                    .any(|key| !trial.contains(key) && !is_descendant(key, parent));
                (work < before && covers_all(&trial, render)).then_some((work, spread, trial))
            };
            let mut choices = choices.into_iter().map(|(_, _, parent)| parent);
            let mut accepted = None;
            for parent in choices.by_ref() {
                if !self.node_surface_ready(&parent) {
                    missing.push(parent);
                    continue;
                }
                accepted = coarsen(&parent);
                if accepted.is_some() {
                    break;
                }
            }
            // Rebalancing around a coarse far parent can pull every finer
            // neighbor up a level, the nearest ground included, and drop far
            // below the target in one step. When the step that brings the
            // ground under its target spread like that, take the ordinary
            // ready choice (only its own children replaced) that keeps the
            // most ground under target instead, the farthest of equals. An
            // ordinary farthest step is kept as it is.
            if let Some((mut kept, true, _)) = accepted
                && kept <= target
            {
                for parent in choices.filter(|parent| self.node_surface_ready(parent)) {
                    if let Some((work, false, trial)) = coarsen(&parent)
                        && work <= target
                        && work > kept
                    {
                        kept = work;
                        accepted = Some((work, false, trial));
                    }
                }
            }
            let accepted = accepted.map(|(_, _, trial)| trial);
            for parent in missing {
                let Some(surface) = self.nodes.get(&parent).and_then(|n| n.terrain.clone()) else {
                    continue;
                };
                self.reserve_group(std::slice::from_ref(&surface.key), &parent);
                wanted.insert(surface.key);
            }
            let Some(trial) = accepted else {
                break;
            };
            *render = trial;
        }
    }
}

/// Whether every node of `before` is drawn by itself or an ancestor in `after`.
fn covers_all(after: &BTreeSet<String>, before: &BTreeSet<String>) -> bool {
    before
        .iter()
        .all(|key| after.contains(key) || after.iter().any(|a| is_descendant(key, a)))
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn mercator_from_lng_lat(lon: f64, lat: f64) -> Result<Vec<f64>, String> {
    if !lon.is_finite() || !lat.is_finite() || lon.abs() > 180. || lat.abs() > MERCATOR_LATITUDE {
        return Err("Invalid WGS84 coordinate".into());
    }
    Ok(vec![
        (lon + 180.) / 360.,
        (1. - (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.)
            .tan()
            .ln()
            / std::f64::consts::PI)
            / 2.,
    ])
}
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn lng_lat_from_mercator(x: f64, y: f64) -> Result<Vec<f64>, String> {
    if !x.is_finite() || !y.is_finite() || !(0. ..=1.).contains(&x) || !(0. ..=1.).contains(&y) {
        return Err("Invalid normalized Mercator coordinate".into());
    }
    Ok(vec![
        x * 360. - 180.,
        (std::f64::consts::PI * (1. - 2. * y))
            .sinh()
            .atan()
            .to_degrees(),
    ])
}

fn parse_view(json: &str) -> Result<View, String> {
    check_json_size(json)?;
    let view: View = serde_json::from_str(json).map_err(json_error)?;
    if !valid_bounds(&view.bounds)
        || !view.zoom.is_finite()
        || !(0. ..=24.).contains(&view.zoom)
        || view.matrix.iter().any(|v| !v.is_finite())
        || !view.width.is_finite()
        || !view.height.is_finite()
        || view.width <= 0.
        || view.height <= 0.
        || view.width > 32_768.
        || view.height > 32_768.
    {
        return Err("Invalid national map view".into());
    }
    Ok(view)
}
fn padded_bounds(bounds: [f64; 4], fraction: f64) -> [f64; 4] {
    let dx = (bounds[2] - bounds[0]) * fraction;
    let dy = (bounds[3] - bounds[1]) * fraction;
    [
        (bounds[0] - dx).max(0.),
        (bounds[1] - dy).max(0.),
        (bounds[2] + dx).min(1.),
        (bounds[3] + dy).min(1.),
    ]
}
fn contains_bounds(outer: &[f64; 4], inner: &[f64; 4]) -> bool {
    outer[0] <= inner[0] && outer[1] <= inner[1] && outer[2] >= inner[2] && outer[3] >= inner[3]
}
fn bounds_screen_distance(bounds: [f64; 4], view: &View) -> f64 {
    let position = [
        (bounds[0] + bounds[2]) * 0.5,
        (bounds[1] + bounds[3]) * 0.5,
        0.,
        1.,
    ];
    let clip: [f64; 4] = std::array::from_fn(|row| {
        (0..4)
            .map(|column| view.matrix[column * 4 + row] * position[column])
            .sum()
    });
    if clip[3] <= 1e-10 || clip.iter().any(|value| !value.is_finite()) {
        return f64::INFINITY;
    }
    let x = clip[0] / clip[3] * view.width;
    let y = clip[1] / clip[3] * view.height;
    x * x + y * y
}
fn json_error(error: impl std::fmt::Display) -> String {
    format!("Invalid national JSON: {error}")
}
fn check_json_size(json: &str) -> Result<(), String> {
    if json.is_empty() || json.len() > PAGE_LIMIT {
        Err("National JSON page exceeds bounded page limit".into())
    } else {
        Ok(())
    }
}
fn safe_bytes(value: f64) -> Result<u64, String> {
    if !value.is_finite() || value < 0. || value.fract() != 0. || value > 9_007_199_254_740_991. {
        Err("Invalid exact integer byte/work count".into())
    } else {
        Ok(value as u64)
    }
}
fn page_key(key: &str) -> String {
    format!("page:{key}")
}
fn valid_origin(origin: &[f64; 3]) -> bool {
    origin.iter().all(|v| v.is_finite())
        && (0. ..=1.).contains(&origin[0])
        && (0. ..=1.).contains(&origin[2])
}
fn valid_representation(representation: &str) -> bool {
    representation.is_empty() || representation == FOOTPRINT_REPRESENTATION
}
fn valid_bounds(b: &[f64; 4]) -> bool {
    b.iter().all(|v| v.is_finite())
        && b[0] >= 0.
        && b[1] >= 0.
        && b[2] <= 1.
        && b[3] <= 1.
        && b[0] < b[2]
        && b[1] < b[3]
}
fn intersects(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}
/// Highest ground plus building the frustum test must allow for.
const FRUSTUM_MAX_METERS: f64 = 2_500.;
/// `view.bounds` is the axis-aligned box of a pitched camera's ground quad, so
/// it reaches far toward the horizon. This keeps only boxes the camera can see
/// (left/right/top/bottom planes widened by `VIEW_GUARD_BAND`, and in front of
/// the camera). Depth planes are skipped, which only ever keeps extra boxes.
fn frustum_sees(view: &View, bounds: &[f64; 4]) -> bool {
    let latitude = (std::f64::consts::PI * (1. - 2. * (bounds[1] + bounds[3]) * 0.5))
        .sinh()
        .atan();
    let ceiling = FRUSTUM_MAX_METERS / (EARTH_CIRCUMFERENCE * latitude.cos().max(0.05));
    let margin = 1. + VIEW_GUARD_BAND;
    let mut outside = [true; 5];
    for corner in 0..8 {
        let position = [
            if corner & 1 == 0 {
                bounds[0]
            } else {
                bounds[2]
            },
            if corner & 2 == 0 {
                bounds[1]
            } else {
                bounds[3]
            },
            if corner & 4 == 0 { 0. } else { ceiling },
            1.,
        ];
        let clip: [f64; 4] = std::array::from_fn(|row| {
            (0..4)
                .map(|column| view.matrix[column * 4 + row] * position[column])
                .sum()
        });
        if clip.iter().any(|value| !value.is_finite()) {
            return true;
        }
        let w = clip[3];
        let planes = [
            clip[0] + w * margin,
            w * margin - clip[0],
            clip[1] + w * margin,
            w * margin - clip[1],
            w - 1e-10,
        ];
        for (flag, plane) in outside.iter_mut().zip(planes) {
            *flag &= plane < 0.;
        }
    }
    !outside.into_iter().any(|flag| flag)
}
/// Deepest quadtree level; its chunks hold every building of the tile.
const LEAF_ZOOM: u32 = 13;
/// Fewest screen pixels per building worth downloading a leaf chunk for.
/// Below this the chunk is a speck: its buildings are a few pixels each, the 8x8
/// admission grid draws only a handful per cell anyway, and the coarser ancestor
/// chunks keep covering the area. Measured on the Seoul GIS site at pitch 54-70
/// this roughly halves what a cold start requests with the picture unchanged;
/// 60 and above visibly thins the mid-field.
const MIN_PIXELS_PER_BUILDING: f64 = 30.;
/// A loaded leaf chunk stays needed until it shrinks below this. After a zoom
/// out, sparser loaded chunks are still drawn, but their memory may go to the
/// coarser chunks that cover the rest of the wider view. The gap to
/// `MIN_PIXELS_PER_BUILDING` keeps a small zoom back and forth from
/// reloading the same chunk.
const KEEP_PIXELS_PER_BUILDING: f64 = MIN_PIXELS_PER_BUILDING / 2.;
/// A level becomes the LOD target this far above its own zoom (and stays down
/// to 0.15 below it).
const LOD_ENTER_ZOOM: f64 = 1.15;
/// The speck test is for the far side of a pitched camera. Once the camera is
/// zoomed in to the leaf level, a chunk reaching the screen-center ground
/// point's depth is where it looks, and a dense block (hanok, villas) there is
/// small per building but never a speck. The required density ramps from zero
/// at that depth to the full value at this much farther, so a chunk just
/// behind the center does not pop in or out. While zooming back out through
/// the LOD hysteresis the full test applies everywhere, so a straight-down
/// view still lets dense chunks go to the coarser ones.
const FOCUS_DEPTH_RAMP: f64 = 0.25;
/// Clip-space depth (w) of the ground point under the screen center, if the
/// camera has one in front of it.
fn focus_depth(view: &View) -> Option<f64> {
    let m = &view.matrix;
    // clip x = clip y = 0 at ground height 0, solved for mercator x and y.
    let det = m[0] * m[5] - m[4] * m[1];
    if !det.is_finite() || det.abs() < 1e-300 {
        return None;
    }
    let x = (m[4] * m[13] - m[12] * m[5]) / det;
    let y = (m[12] * m[1] - m[0] * m[13]) / det;
    let w = m[3] * x + m[7] * y + m[15];
    (w.is_finite() && w > 1e-10).then_some(w)
}
/// Whether a leaf chunk covers enough screen to be worth loading.
/// A horizon-side chunk of a pitched camera shrinks to a few pixels while still
/// holding hundreds of buildings. Coarser chunks always pass, and so does a
/// chunk at the screen center's depth or nearer (see `FOCUS_DEPTH_RAMP`).
fn dense_enough(view: &View, spec: &ResourceSpec) -> bool {
    covers_pixels(view, spec, MIN_PIXELS_PER_BUILDING)
}
/// Whether a loaded leaf chunk is still dense enough to keep as needed.
fn dense_enough_to_keep(view: &View, spec: &ResourceSpec) -> bool {
    covers_pixels(view, spec, KEEP_PIXELS_PER_BUILDING)
}
fn covers_pixels(view: &View, spec: &ResourceSpec, pixels_per_building: f64) -> bool {
    if spec.footprint_zoom() < LEAF_ZOOM || spec.instances == 0 {
        return true;
    }
    // A corner at or behind the camera plane has no finite size to judge.
    let Some((area, nearest)) = ground_footprint(view, &spec.bounds) else {
        return true;
    };
    // Without a ground point under the center, keep the full threshold.
    let ramp = focus_depth(view)
        .filter(|_| view.zoom >= f64::from(LEAF_ZOOM) + LOD_ENTER_ZOOM)
        .map_or(1., |focus| {
            ((nearest / focus - 1.) / FOCUS_DEPTH_RAMP).clamp(0., 1.)
        });
    area >= f64::from(spec.instances) * pixels_per_building * ramp
}
/// Clip depth (w) of a ground box's nearest corner; larger is farther away.
fn nearest_depth(view: &View, b: &[f64; 4]) -> f64 {
    [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])]
        .into_iter()
        .map(|(x, y)| view.matrix[3] * x + view.matrix[7] * y + view.matrix[15])
        .fold(f64::INFINITY, f64::min)
}
/// Screen pixels of a ground box and the clip depth of its nearest corner, or
/// `None` when a corner is at or behind the camera plane.
fn ground_footprint(view: &View, b: &[f64; 4]) -> Option<(f64, f64)> {
    let mut corners = [[0.; 2]; 4];
    let mut nearest = f64::INFINITY;
    for (corner, (x, y)) in
        corners
            .iter_mut()
            .zip([(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])])
    {
        let position = [x, y, 0., 1.];
        let clip: [f64; 4] = std::array::from_fn(|row| {
            (0..4)
                .map(|column| view.matrix[column * 4 + row] * position[column])
                .sum()
        });
        if clip[3] <= 1e-10 || clip.iter().any(|value| !value.is_finite()) {
            return None;
        }
        nearest = nearest.min(clip[3]);
        *corner = [
            clip[0] / clip[3] * view.width * 0.5,
            clip[1] / clip[3] * view.height * 0.5,
        ];
    }
    let area = (0..4)
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        .abs()
        * 0.5;
    Some((area, nearest))
}
fn parse_key(key: &str) -> Result<(u32, u32, u32), String> {
    let mut parts = key.split('/');
    let mut coordinate = || parts.next().and_then(|part| part.parse::<u32>().ok());
    let (Some(z), Some(x), Some(y)) = (coordinate(), coordinate(), coordinate()) else {
        return Err("Invalid quadtree node key".into());
    };
    if parts.next().is_some() || !(7..=13).contains(&z) || x >= 1 << z || y >= 1 << z {
        return Err("Invalid quadtree node key".into());
    }
    Ok((z, x, y))
}
fn validate_stub(stub: &NodeStub) -> Result<(), String> {
    let (z, x, y) = parse_key(&stub.key)?;
    let scale = 2f64.powi(-(z as i32));
    let expected = [
        x as f64 * scale,
        y as f64 * scale,
        (x + 1) as f64 * scale,
        (y + 1) as f64 * scale,
    ];
    if !valid_origin(&stub.origin)
        || !valid_bounds(&stub.bounds)
        || stub.bounds != expected
        || stub.origin != [expected[0], 0., expected[1]]
        || stub.url.is_empty()
        || stub.page_bytes > PAGE_LIMIT as u64
    {
        return Err("Invalid quadtree page bounds/origin/url".into());
    }
    Ok(())
}
fn validate_node(node: &NodePage) -> Result<(), String> {
    if node.format_version != 2
        || !valid_representation(&node.building_representation)
        || parse_key(&node.key)? != (node.z, node.x, node.y)
        || !valid_bounds(&node.bounds)
        || !valid_origin(&node.origin)
        || !(node.children.is_empty() || (node.z < 13 && node.children.len() == 4))
    {
        return Err("Invalid national node page".into());
    }
    let mut keys = BTreeSet::new();
    for child in &node.children {
        validate_stub(child)?;
        let (z, x, y) = parse_key(&child.key)?;
        if z != node.z + 1 || x / 2 != node.x || y / 2 != node.y || !keys.insert(child.key.clone())
        {
            return Err("Children do not cover the four quadtree quadrants".into());
        }
    }
    if let Some(t) = &node.terrain {
        let grid_bytes = (crate::terrain_geometry::GRID as u64).pow(2);
        let valid_mesh = match (&t.vertices, &t.indices) {
            (Some(vertices), Some(indices)) => {
                indices.byte_length.is_multiple_of(4)
                    && vertices.byte_length.is_multiple_of(28)
                    && t.work == indices.byte_length / 4
            }
            (None, None) => {
                let max_vertices = grid_bytes + 4 * 128 * 2;
                let index_bytes = t.work.saturating_mul(4);
                let vertex_bytes = t.gpu_bytes.saturating_sub(index_bytes);
                t.work > 0
                    && t.work.is_multiple_of(3)
                    && t.work <= (128 * 128 + 4 * 128) * 6
                    && (grid_bytes * 28..=max_vertices * 28).contains(&vertex_bytes)
                    && vertex_bytes.is_multiple_of(28)
                    && t.ground.byte_length == grid_bytes * 4
                    && t.validity.byte_length == grid_bytes
                    && t.transient_bytes
                        >= (t.gpu_bytes + 5 * grid_bytes) * 4
                            + 2 * t
                                .ground
                                .compressed_byte_length
                                .saturating_add(t.validity.compressed_byte_length)
                                .min(u64::MAX / 4)
            }
            _ => false,
        };
        if t.grid_size != crate::terrain_geometry::GRID as u32 || !valid_mesh {
            return Err("Invalid indexed terrain payload contract".into());
        }
    }
    for o in &node.overview {
        if !valid_origin(&o.origin)
            || !valid_bounds(&o.bounds)
            || o.detail_zoom.is_some_and(|z| !(node.z..=13).contains(&z))
        {
            return Err("Invalid bounded overview payload contract".into());
        }
        let instance_bytes = o.instance_count as u64 * INSTANCE_STRIDE as u64;
        if let Some(outlines) = &o.outlines {
            // One compact file; the browser rebuilds the packed buffers whose
            // sizes the page declares, and the runtime checks them on arrival.
            let geometry = o.vertex_count as u64 * 28 + o.index_count as u64 * 4;
            if o.instances.is_some()
                || o.metadata.is_some()
                || o.mesh.is_some()
                || o.indices.is_some()
                || node.building_representation != FOOTPRINT_REPRESENTATION
                || outlines.byte_length > PAGE_LIMIT as u64
                || o.instance_count == 0
                || instance_bytes > PAGE_LIMIT as u64
                || o.vertex_count < 3
                || o.index_count == 0
                || !o.index_count.is_multiple_of(3)
                || o.work != o.index_count as u64
                || o.gpu_bytes < geometry
                // At least the source mesh and per-building records it keeps.
                || o.cpu_bytes
                    < crate::footprint_codec::resident_cpu_bytes(
                        o.vertex_count as usize,
                        o.index_count as usize,
                        o.instance_count as usize,
                        0,
                    ) as u64
            {
                return Err("Invalid compact outline payload contract".into());
            }
            continue;
        }
        let (Some(instances), Some(_)) = (&o.instances, &o.metadata) else {
            return Err("Invalid bounded overview payload contract".into());
        };
        if instances.byte_length > PAGE_LIMIT as u64 || instances.byte_length != instance_bytes {
            return Err("Invalid bounded overview payload contract".into());
        }
        match (&o.mesh, &o.indices) {
            (None, None)
                if node.building_representation.is_empty()
                    && o.detail_zoom.is_none()
                    && o.work == o.instance_count as u64 * 36 => {}
            (Some(mesh), Some(indices))
                if node.building_representation == FOOTPRINT_REPRESENTATION
                    && mesh.byte_length <= PAGE_LIMIT as u64
                    && indices.byte_length <= PAGE_LIMIT as u64
                    && o.vertex_count >= 3
                    && o.index_count > 0
                    && o.index_count.is_multiple_of(3)
                    && mesh.byte_length == o.vertex_count as u64 * 28
                    && indices.byte_length == o.index_count as u64 * 4
                    && o.work == o.index_count as u64
                    && o.gpu_bytes >= mesh.byte_length + indices.byte_length
                    && o.cpu_bytes
                        >= mesh.byte_length + indices.byte_length + instances.byte_length => {}
            _ => return Err("Invalid complete indexed footprint payload contract".into()),
        }
    }
    if node.building_representation == FOOTPRINT_REPRESENTATION && !node.details.is_empty() {
        return Err("Footprint pages cannot use terrain-dependent legacy detail pieces".into());
    }
    for d in &node.details {
        if !valid_origin(&d.origin)
            || !valid_bounds(&d.bounds)
            || d.mesh.byte_length > PAGE_LIMIT as u64
            || !d.mesh.byte_length.is_multiple_of(28 * 3)
            || d.work != d.mesh.byte_length / 28
        {
            return Err("Invalid detailed triangle payload contract".into());
        }
    }
    Ok(())
}
fn payload(role: &str, p: &Payload) -> RequestedPayload {
    RequestedPayload {
        role: role.into(),
        payload: p.clone(),
    }
}
fn subway_spec(subway: &SubwayPage) -> ResourceSpec {
    let mut payloads = vec![payload("mesh", &subway.mesh)];
    if let Some(metadata) = &subway.metadata {
        payloads.push(payload("metadata", metadata));
    }
    ResourceSpec {
        key: subway.key.clone(),
        kind: Kind::Subway,
        node: "subway".into(),
        detail_zoom: None,
        origin: subway.origin,
        bounds: subway.bounds,
        payloads,
        terrain_keys: Vec::new(),
        cpu: subway.cpu_bytes,
        gpu: subway.gpu_bytes,
        transient: subway.transient_bytes,
        work: subway.work,
        instances: 0,
        geometry: [0, 0],
    }
}
fn node_specs(node: &NodePage) -> Vec<ResourceSpec> {
    let mut result = Vec::new();
    if let Some(t) = &node.terrain {
        let grid_bytes = t.ground.byte_length.saturating_add(t.validity.byte_length);
        let grids = if node.building_representation == FOOTPRINT_REPRESENTATION {
            3
        } else {
            2
        };
        // Old manifests already account for the atlas and, for footprints,
        // the native admission grid. The browser now retains one grid as well.
        let mut payloads = Vec::with_capacity(4);
        let mesh_bytes = if let (Some(vertices), Some(indices)) = (&t.vertices, &t.indices) {
            payloads.extend([payload("vertices", vertices), payload("indices", indices)]);
            vertices.byte_length.saturating_add(indices.byte_length)
        } else {
            t.gpu_bytes
        };
        payloads.extend([
            payload("ground", &t.ground),
            payload("validity", &t.validity),
        ]);
        let terrain_cpu = t.cpu_bytes.saturating_add(grid_bytes).max(
            mesh_bytes
                .saturating_add(grid_bytes.saturating_mul(grids))
                .saturating_add(TERRAIN_OWNER_OVERHEAD),
        );
        result.push(ResourceSpec {
            key: t.key.clone(),
            kind: Kind::Terrain,
            node: node.key.clone(),
            detail_zoom: None,
            origin: node.origin,
            bounds: node.bounds,
            payloads,
            terrain_keys: Vec::new(),
            cpu: terrain_cpu,
            gpu: t.gpu_bytes,
            transient: t.transient_bytes,
            work: t.work,
            instances: 0,
            geometry: [0, 0],
        });
    }
    for o in &node.overview {
        let mut payloads = Vec::with_capacity(4);
        if let Some(outlines) = &o.outlines {
            payloads.push(payload("outlines", outlines));
        }
        if let (Some(instances), Some(metadata)) = (&o.instances, &o.metadata) {
            payloads.extend([
                payload("instances", instances),
                payload("metadata", metadata),
            ]);
        }
        if let Some(mesh) = &o.mesh {
            payloads.push(payload("mesh", mesh));
        }
        if let Some(indices) = &o.indices {
            payloads.push(payload("indices", indices));
        }
        result.push(ResourceSpec {
            key: o.key.clone(),
            kind: Kind::Overview,
            node: node.key.clone(),
            detail_zoom: o.detail_zoom,
            origin: o.origin,
            bounds: o.bounds,
            payloads,
            terrain_keys: Vec::new(),
            cpu: o.cpu_bytes,
            gpu: o.gpu_bytes,
            transient: o.transient_bytes,
            work: o.work,
            instances: o.instance_count,
            geometry: [o.vertex_count, o.index_count],
        });
    }
    for d in &node.details {
        result.push(ResourceSpec {
            key: d.key.clone(),
            kind: Kind::Detail,
            node: node.key.clone(),
            detail_zoom: None,
            origin: d.origin,
            bounds: d.bounds,
            payloads: vec![payload("mesh", &d.mesh), payload("metadata", &d.metadata)],
            terrain_keys: d.terrain_keys.clone(),
            cpu: d.cpu_bytes,
            gpu: d.gpu_bytes,
            transient: d.transient_bytes,
            work: d.work,
            instances: 0,
            geometry: [0, 0],
        });
    }
    result
}
fn validate_spec(spec: &ResourceSpec, limits: &RuntimeLimits) -> Result<(), String> {
    let uncompressed = spec
        .payloads
        .iter()
        .try_fold(0u64, |sum, p| sum.checked_add(p.payload.byte_length))
        .ok_or("Payload byte count overflow")?;
    let compressed = spec
        .payloads
        .iter()
        .try_fold(0u64, |sum, p| {
            sum.checked_add(p.payload.compressed_byte_length)
        })
        .ok_or("Payload byte count overflow")?;
    if spec.key.is_empty()
        || spec.cpu > limits.cpu_bytes
        || spec.gpu > limits.gpu_bytes
        || spec.transient > limits.transient_bytes
        || spec.transient
            < uncompressed
                .saturating_mul(4)
                .saturating_add(compressed.saturating_mul(2))
        || spec.payloads.iter().any(|p| p.payload.url.is_empty())
    {
        return Err("Invalid resource sizes or peak transient reservation".into());
    }
    Ok(())
}
fn node_resource_keys(node: &NodePage) -> impl Iterator<Item = &String> {
    node.terrain
        .iter()
        .map(|terrain| &terrain.key)
        .chain(node.overview.iter().map(|overview| &overview.key))
        .chain(node.details.iter().map(|detail| &detail.key))
}
fn node_resources(node: &NodePage, terrain: bool) -> impl Iterator<Item = &String> {
    node.terrain
        .iter()
        .filter(move |_| terrain)
        .map(|t| &t.key)
        .chain(
            node.overview
                .iter()
                .filter(|_| node.building_representation.is_empty())
                .map(|o| &o.key),
        )
}
fn is_footprint_spec(spec: &ResourceSpec) -> bool {
    spec.kind == Kind::Overview && spec.payloads.iter().any(|p| p.role == "mesh")
}
fn ancestor_key(z: u32, x: u32, y: u32, target: u32) -> String {
    format!("{}/{}/{}", target, x >> (z - target), y >> (z - target))
}
/// The nodes whose footprints a plan collects: the rendered ground, plus each
/// node the level of detail chose that a coarser rendered node still covers
/// (`balance_neighbors` or `bound_terrain_work` raised its ground). Their
/// buildings reanchor to that ground. A node whose ground was dropped has no
/// surface to stand on and is left out.
fn footprint_nodes(lod: &BTreeSet<String>, render: &BTreeSet<String>) -> BTreeSet<String> {
    let mut nodes = render.clone();
    for key in lod {
        let Ok((z, x, y)) = parse_key(key) else {
            continue;
        };
        if (7..z).any(|parent_z| render.contains(&ancestor_key(z, x, y, parent_z))) {
            nodes.insert(key.clone());
        }
    }
    nodes
}
fn is_descendant(key: &str, ancestor: &str) -> bool {
    let (Ok((z, x, y)), Ok((az, ax, ay))) = (parse_key(key), parse_key(ancestor)) else {
        return false;
    };
    z >= az && x >> (z - az) == ax && y >> (z - az) == ay
}
fn adjacent(a: &[f64; 4], b: &[f64; 4]) -> bool {
    let eps = 1e-12;
    (((a[2] - b[0]).abs() < eps || (b[2] - a[0]).abs() < eps)
        && a[1].max(b[1]) < a[3].min(b[3]) - eps)
        || (((a[3] - b[1]).abs() < eps || (b[3] - a[1]).abs() < eps)
            && a[0].max(b[0]) < a[2].min(b[2]) - eps)
}
fn string_vec_bytes(values: &Vec<String>) -> u64 {
    values.capacity() as u64 * std::mem::size_of::<String>() as u64
        + values.iter().map(|v| v.capacity() as u64).sum::<u64>()
}
fn stub_bytes(stub: &NodeStub) -> u64 {
    std::mem::size_of::<NodeStub>() as u64
        + stub.key.capacity() as u64
        + stub.url.capacity() as u64
        + stub.page_sha256.capacity() as u64
        + 64
}
fn spec_bytes(spec: &ResourceSpec) -> u64 {
    std::mem::size_of::<ResourceSpec>() as u64
        + spec.key.capacity() as u64
        + spec.node.capacity() as u64
        + string_vec_bytes(&spec.terrain_keys)
        + 128
        + spec.payloads.capacity() as u64 * std::mem::size_of::<RequestedPayload>() as u64
        + spec
            .payloads
            .iter()
            .map(|p| {
                (p.role.capacity()
                    + p.payload.url.capacity()
                    + p.payload.sha256.capacity()
                    + p.payload.uncompressed_sha256.capacity()) as u64
            })
            .sum::<u64>()
}

fn footprint_coverage_bytes(key: &str, catalogs: &[u64]) -> u64 {
    128 + key.len() as u64 + std::mem::size_of_val(catalogs) as u64
}
fn node_bytes(node: &NodePage, specs: &[ResourceSpec]) -> u64 {
    std::mem::size_of::<NodePage>() as u64
        + node.key.capacity() as u64
        + node.dataset_id.capacity() as u64
        + node.building_representation.capacity() as u64
        + 128
        + node.children.capacity() as u64 * std::mem::size_of::<NodeStub>() as u64
        + node.children.iter().map(stub_bytes).sum::<u64>()
        + specs.iter().map(spec_bytes).sum::<u64>()
}
fn candidate_string_bytes(candidate: &Candidate) -> u64 {
    candidate.meta.global_id.capacity() as u64
        + string_vec_bytes(&candidate.meta.detail_piece_keys)
        + string_vec_bytes(&candidate.meta.terrain_keys)
}
struct ProjectedCandidate {
    size: f64,
    gap: f64,
    cell: usize,
    error_pixels: Option<f64>,
}
fn project_candidate(
    candidate: &Candidate,
    origin: [f64; 3],
    view: &View,
    ground: &[&GroundChunk],
) -> Option<ProjectedCandidate> {
    let b = candidate.bounds;
    let corners = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]];
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    let mut visible = false;
    let mut error_pixels = 0f64;
    let mut uncertain_error =
        view.ground && candidate.meta.geometric_error_meters.is_some() && ground.is_empty();
    // West/east corners share the same north and south latitudes.
    let flat_roofs = (!view.ground).then(|| {
        [b[1], b[3]].map(|z| {
            (candidate.meta.render_height - candidate.meta.min_height)
                * meter_scale(origin[2] + f64::from(z))
        })
    });
    for (i, corner) in corners.iter().enumerate() {
        let ground_height = if ground.is_empty() {
            0.
        } else {
            match ground_height_at(
                [origin[0] + corner[0] as f64, origin[2] + corner[1] as f64],
                ground,
            ) {
                Some(height) => height,
                None => {
                    uncertain_error = true;
                    0.
                }
            }
        };
        let mut floor_screen = None;
        let heights = if let Some(roofs) = flat_roofs {
            [0., roofs[i % 2]]
        } else {
            [f64::from(candidate.floor[i]), f64::from(candidate.roof[i])]
        };
        let x = origin[0] + corner[0] as f64;
        let y = origin[2] + corner[1] as f64;
        // Floor and roof share x and y. Their terms are added once, first, as
        // in the full row product, so each clip coordinate is the same sum.
        let flat = clip_xy(&view.matrix, x, y);
        for h in heights {
            let clip = clip_with_height(
                &view.matrix,
                flat,
                h + ground_height + if view.ground { origin[1] } else { 0. },
            );
            if clip[3] <= 1e-10 || clip.iter().any(|v| !v.is_finite()) {
                uncertain_error = true;
                continue;
            }
            if clip[2] <= -clip[3] + 1e-10 {
                uncertain_error = true;
                continue;
            }
            visible = true;
            let p = [
                (clip[0] / clip[3] + 1.) * view.width * 0.5,
                (1. - clip[1] / clip[3]) * view.height * 0.5,
            ];
            for j in 0..2 {
                min[j] = min[j].min(p[j]);
                max[j] = max[j].max(p[j]);
            }
            if let Some(floor) = floor_screen {
                let floor: [f64; 2] = floor;
                error_pixels = error_pixels.max((p[0] - floor[0]).hypot(p[1] - floor[1]));
            } else {
                floor_screen = Some(p);
            }
        }
    }
    let gap = f64::max(
        (-max[0]).max(min[0] - view.width) / view.width,
        (-max[1]).max(min[1] - view.height) / view.height,
    )
    .max(0.);
    // A NaN gap (degenerate projection) is never kept.
    if !visible || gap.is_nan() || gap > PROJECT_LIMIT {
        return None;
    }
    let size = (max[0] - min[0]).max(max[1] - min[1]);
    if !size.is_finite() || size < 0.05 {
        return None;
    }
    let center = [
        ((min[0] + max[0]) * 0.5 / view.width).clamp(0., 1. - f64::EPSILON),
        ((min[1] + max[1]) * 0.5 / view.height).clamp(0., 1. - f64::EPSILON),
    ];
    Some(ProjectedCandidate {
        size,
        gap,
        cell: ((center[1] * 8.).floor() as usize) * 8 + (center[0] * 8.).floor() as usize,
        error_pixels: (!uncertain_error).then_some(error_pixels),
    })
}
/// The x and y terms of each clip row, `m[row]·x + m[4+row]·y`.
fn clip_xy(matrix: &[f64; 16], x: f64, y: f64) -> [f64; 4] {
    std::array::from_fn(|row| matrix[row] * x + matrix[4 + row] * y)
}
/// Completes `clip_xy` for the point (x, y, z, 1) in row-product order.
fn clip_with_height(matrix: &[f64; 16], xy: [f64; 4], z: f64) -> [f64; 4] {
    std::array::from_fn(|row| xy[row] + matrix[8 + row] * z + matrix[12 + row])
}
fn ground_height_at(p: [f64; 2], grounds: &[&GroundChunk]) -> Option<f64> {
    for ground in grounds {
        if p[0] < ground.bounds[0]
            || p[0] > ground.bounds[2]
            || p[1] < ground.bounds[1]
            || p[1] > ground.bounds[3]
        {
            continue;
        }
        let column = (p[0] - ground.origin[0]) / (ground.bounds[2] - ground.bounds[0]) * 128.;
        let row = (p[1] - ground.origin[2]) / (ground.bounds[3] - ground.bounds[1]) * 128.;
        let x = (column.floor() as usize).min(127);
        let y = (row.floor() as usize).min(127);
        let fx = column - x as f64;
        let fz = row - y as f64;
        let nw = y * 129 + x;
        let sw = nw + 129;
        let ne = nw + 1;
        let se = sw + 1;
        let (indices, weights) = if fx + fz <= 1. {
            ([nw, sw, ne], [1. - fx - fz, fz, fx])
        } else {
            ([ne, sw, se], [1. - fz, 1. - fx, fx + fz - 1.])
        };
        if indices.iter().any(|i| ground.validity[*i] == 0) {
            continue;
        }
        return Some(
            (0..3)
                .map(|i| ground.values[indices[i]] as f64 * weights[i])
                .sum(),
        );
    }
    None
}
fn choose_footprint_lod(
    previous: Option<FootprintLod>,
    error_pixels: Option<f64>,
    selected: bool,
) -> (FootprintLod, &'static str) {
    if selected {
        return (FootprintLod::Full, "selected");
    }
    let Some(error) = error_pixels else {
        return (FootprintLod::Full, "near-plane-or-missing-ground");
    };
    if error < ROOF_EXIT_PIXELS {
        (FootprintLod::Roof, "subpixel-wall-error")
    } else if error > FULL_ENTER_PIXELS {
        (FootprintLod::Full, "wall-error-above-threshold")
    } else {
        (previous.unwrap_or(FootprintLod::Full), "hysteresis")
    }
}
/// Specks share only the work larger on-screen shapes leave (`share_cells`).
/// When all larger shapes fit but the late shapes at full geometry do not, a
/// speck (its own projected size under `SPECK_PIXELS`) whose wall error is at
/// most `SPECK_ROOF_ERROR_PIXELS` draws its existing roof prefix, lowest
/// error first, until the late shapes fit. Leaving a speck out loses its
/// whole screen size; its roof prefix loses only the wall strip, at most
/// `error_pixels` tall (the largest on-screen floor-to-roof distance at a
/// footprint corner). Larger warm-only shapes, selected shapes, shapes whose
/// error is unknown and the legacy dataset keep full geometry.
fn roof_specks_to_fit(cells: &mut [Vec<Ranked<'_, '_>>], remaining: u64) {
    let eligible = |ranked: &Ranked<'_, '_>| {
        ranked.footprint
            && ranked.late
            && !ranked.selected
            && ranked.lod == FootprintLod::Full
            && ranked.size < SPECK_PIXELS
            && ranked
                .error_pixels
                .is_some_and(|error| error <= SPECK_ROOF_ERROR_PIXELS)
    };
    // One representative per canonical object, an estimate of the copy
    // admission takes: selected shapes first, then `share_cells` admits every
    // larger shape before any late one. Within a tier it is exact only when
    // the copies share a cell and a cost, as copies of one outline do (the
    // cell and the work both come from the copy's own geometry): each cell's
    // quota pass meets them in `rank_cmp` order. Copies that differed would
    // only change how many specks get a roof; `share_cells` still holds the
    // budget, and each roofed copy passes the size and error gate itself.
    let admission_order = |a: &Ranked<'_, '_>, b: &Ranked<'_, '_>| {
        b.selected
            .cmp(&a.selected)
            .then_with(|| a.late.cmp(&b.late))
            .then_with(|| rank_cmp(a, b))
    };
    let mut first: HashMap<&str, &Ranked<'_, '_>> = HashMap::new();
    for ranked in cells.iter().flat_map(|cell| cell.iter()) {
        first
            .entry(ranked.candidate.meta.global_id.as_str())
            .and_modify(|kept| {
                if admission_order(ranked, kept).is_lt() {
                    *kept = ranked;
                }
            })
            .or_insert(ranked);
    }
    let (mut larger, mut late) = (0u64, 0u64);
    // The error, ID and work a roof prefix would save, per eligible speck.
    let mut walls = Vec::new();
    for (id, ranked) in first {
        if !ranked.late || ranked.selected {
            larger = larger.saturating_add(ranked.work);
            continue;
        }
        late = late.saturating_add(ranked.work);
        if eligible(ranked)
            && let Some(error) = ranked.error_pixels
        {
            let roof = u64::from(ranked.candidate.meta.roof_work);
            walls.push((error, id, ranked.work.saturating_sub(roof)));
        }
    }
    // When larger shapes do not all fit, late shapes are left no work at all.
    let Some(room) = remaining.checked_sub(larger) else {
        return;
    };
    let Some(mut over) = late.checked_sub(room).filter(|over| *over > 0) else {
        return;
    };
    walls.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let mut roofs = HashSet::new();
    for (_, id, saving) in walls {
        if over == 0 {
            break;
        }
        roofs.insert(id);
        over = over.saturating_sub(saving);
    }
    for ranked in cells.iter_mut().flat_map(|cell| cell.iter_mut()) {
        if roofs.contains(ranked.candidate.meta.global_id.as_str()) && eligible(ranked) {
            ranked.lod = FootprintLod::Roof;
            ranked.work = u64::from(ranked.candidate.meta.roof_work);
            ranked.reason = "speck-roof-within-budget";
        }
    }
}
/// Admits on-screen shapes in two rounds, larger (`late == false`) first:
/// each round gives the 64 screen cells equal shares of the work left, then
/// lets the shapes over a share take what empty cells left, by rank.
fn share_cells<'a, 'k, 'c>(
    cells: &'a [Vec<Ranked<'k, 'c>>],
    remaining: u64,
    work: &mut u64,
    unique: &mut HashSet<&'c str>,
    admitted: &mut Vec<&'a Ranked<'k, 'c>>,
) {
    let mut remainder = Vec::new();
    for speck in [false, true] {
        let quota = remaining.saturating_sub(*work) / 64;
        for cell in cells {
            let mut cell_work = 0u64;
            for ranked in cell {
                if ranked.selected
                    || ranked.late != speck
                    || unique.contains(ranked.candidate.meta.global_id.as_str())
                {
                    continue;
                }
                if cell_work.saturating_add(ranked.work) <= quota
                    && (*work).saturating_add(ranked.work) <= remaining
                {
                    unique.insert(ranked.candidate.meta.global_id.as_str());
                    cell_work += ranked.work;
                    *work += ranked.work;
                    admitted.push(ranked);
                } else {
                    remainder.push(ranked);
                }
            }
        }
        // Empty cells give their unused quota to occupied cells. The global ID
        // tie-breaker makes repeated pans/frames and hash iteration stable.
        remainder.sort_by(|a, b| rank_cmp(a, b));
        for ranked in remainder.drain(..) {
            if (*work).saturating_add(ranked.work) <= remaining
                && unique.insert(ranked.candidate.meta.global_id.as_str())
            {
                *work += ranked.work;
                admitted.push(ranked);
            }
        }
    }
}
fn candidate_area(candidate: &Candidate) -> f64 {
    if candidate.meta.area_meters2 > 0. {
        return candidate.meta.area_meters2;
    }
    let b = candidate.bounds;
    (b[2] - b[0]) as f64 * (b[3] - b[1]) as f64 * EARTH_CIRCUMFERENCE * EARTH_CIRCUMFERENCE
}
fn rank_cmp(a: &Ranked<'_, '_>, b: &Ranked<'_, '_>) -> std::cmp::Ordering {
    b.selected
        .cmp(&a.selected)
        .then_with(|| b.node_z.cmp(&a.node_z))
        .then_with(|| {
            b.size
                .total_cmp(&a.size)
                .then_with(|| {
                    b.candidate
                        .meta
                        .render_height
                        .total_cmp(&a.candidate.meta.render_height)
                })
                .then_with(|| candidate_area(b.candidate).total_cmp(&candidate_area(a.candidate)))
                .then_with(|| a.candidate.meta.global_id.cmp(&b.candidate.meta.global_id))
                .then_with(|| a.cell.cmp(&b.cell))
                .then_with(|| a.chunk.cmp(b.chunk))
                .then_with(|| a.candidate.index.cmp(&b.candidate.index))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn stub(z: u32, x: u32, y: u32) -> Value {
        let scale = 2f64.powi(-(z as i32));
        let west = x as f64 * scale;
        let north = y as f64 * scale;
        json!({"key":format!("{z}/{x}/{y}"),"origin":[west,0.,north],"bounds":[west,north,west+scale,north+scale],
            "url":format!("/data/{z}/{x}/{y}.json"),"pageBytes":4096})
    }
    fn payload_value(url: &str, bytes: u64) -> Value {
        json!({"url":url,"byteLength":bytes,"compressedByteLength":0})
    }
    fn node(z: u32, x: u32, y: u32, children: bool, count: u32) -> Value {
        let s = stub(z, x, y);
        let key = s["key"].as_str().unwrap();
        let children = if children {
            (0..4)
                .map(|n| stub(z + 1, x * 2 + n % 2, y * 2 + n / 2))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let overview = if count == 0 {
            Vec::new()
        } else {
            vec![
                json!({"key":format!("overview:{key}:0"),"origin":s["origin"],"bounds":s["bounds"],
            "instances":payload_value("/instances",count as u64*56),"metadata":payload_value("/metadata",0),"instanceCount":count,
            "cpuBytes":count as u64*56,"gpuBytes":count as u64*56,"transientBytes":count as u64*224,"work":count as u64*36}),
            ]
        };
        json!({"formatVersion":2,"key":key,"z":z,"x":x,"y":y,"origin":s["origin"],"bounds":s["bounds"],"children":children,
            "terrain":{"key":format!("terrain:{key}"),"vertices":payload_value("/vertices",84),"indices":payload_value("/indices",24),
                "ground":payload_value("/ground",4),"validity":payload_value("/validity",1),"gridSize":129,"cpuBytes":128,"gpuBytes":108,
                "transientBytes":452,"work":6},"overview":overview,"details":[]})
    }
    fn manifest(roots: Vec<Value>) -> String {
        json!({"formatVersion":2,"datasetId":"test-v2","bounds":[0.,0.,1.,1.],"roots":roots})
            .to_string()
    }
    /// A camera over (0.5, 0.5) that sees |x-0.5|,|y-0.5| <= 1/40 before the guard band.
    fn flat_view(w: f64) -> View {
        let mut matrix = [0.; 16];
        matrix[0] = 40.;
        matrix[5] = 40.;
        matrix[10] = 1.;
        matrix[12] = -20.;
        matrix[13] = -20.;
        matrix[15] = w;
        View {
            bounds: [0.4, 0.4, 0.6, 0.6],
            zoom: 16.,
            matrix,
            width: 800.,
            height: 600.,
            other_work: 0,
            buildings: true,
            ground: true,
            subway: false,
        }
    }

    #[test]
    fn frustum_keeps_visible_chunks_and_drops_ones_beside_or_behind_the_camera() {
        let view = flat_view(1.);
        assert!(frustum_sees(&view, &[0.49, 0.49, 0.51, 0.51]));
        // Straddling the edge, or inside the 20% guard band, stays loaded.
        assert!(frustum_sees(&view, &[0.52, 0.49, 0.53, 0.51]));
        assert!(frustum_sees(&view, &[0.529, 0.49, 0.54, 0.51]));
        // Inside the view's bounding box but outside the camera's planes.
        assert!(!frustum_sees(&view, &[0.56, 0.49, 0.58, 0.51]));
        assert!(!frustum_sees(&view, &[0.49, 0.42, 0.51, 0.44]));
        // Every corner behind the camera is never requested.
        assert!(!frustum_sees(&flat_view(-1.), &[0.49, 0.49, 0.51, 0.51]));
        // A non-finite matrix cannot prove anything, so nothing is culled.
        let mut broken = flat_view(1.);
        broken.matrix[0] = f64::NAN;
        assert!(frustum_sees(&broken, &[0.7, 0.7, 0.8, 0.8]));
    }

    #[test]
    fn horizon_leaf_chunks_are_too_small_to_load_but_coarse_ones_always_are() {
        let spec =
            |detail_zoom: Option<u32>, node: &str, bounds: [f64; 4], instances| ResourceSpec {
                key: "overview:x".into(),
                kind: Kind::Overview,
                node: node.into(),
                detail_zoom,
                origin: [0.; 3],
                bounds,
                payloads: Vec::new(),
                terrain_keys: Vec::new(),
                cpu: 0,
                gpu: 0,
                transient: 0,
                work: 0,
                instances,
                geometry: [0, 0],
            };
        // Leaning toward the top of the screen: w = 21 - 40y, so the screen
        // center (0.5, 0.5) is at depth 1 and smaller y is farther away.
        let view = pitched_view();
        assert_eq!(focus_depth(&view), Some(1.));
        // Every corner of `far` is at least 1.7 times the center's depth.
        let far = [0.49, 0.47, 0.5025, 0.4825];
        let (pixels, nearest) = ground_footprint(&view, &far).unwrap();
        assert!((nearest - 1.7).abs() < 1e-9);
        let roomy = (pixels / (MIN_PIXELS_PER_BUILDING * 1.5)) as u32;
        let crowded = (pixels / (MIN_PIXELS_PER_BUILDING * 0.5)) as u32;
        assert!(dense_enough(&view, &spec(None, "13/0/0", far, roomy)));
        assert!(!dense_enough(&view, &spec(None, "13/0/0", far, crowded)));
        assert!(!dense_enough(
            &view,
            &spec(Some(13), "12/0/0", far, crowded)
        ));
        // A loaded chunk stays needed down to half the loading density.
        let between = (pixels / (MIN_PIXELS_PER_BUILDING * 0.75)) as u32;
        let speck = (pixels / (KEEP_PIXELS_PER_BUILDING * 0.5)) as u32;
        assert!(!dense_enough(&view, &spec(None, "13/0/0", far, between)));
        assert!(dense_enough_to_keep(
            &view,
            &spec(None, "13/0/0", far, between)
        ));
        assert!(!dense_enough_to_keep(
            &view,
            &spec(None, "13/0/0", far, speck)
        ));
        assert!(dense_enough_to_keep(
            &view,
            &spec(None, "12/0/0", far, speck)
        ));
        // Coarser ancestors and empty descriptors are never skipped.
        assert!(dense_enough(&view, &spec(None, "12/0/0", far, crowded)));
        assert!(dense_enough(&view, &spec(None, "13/0/0", far, 0)));
        // A corner behind the camera has no finite size to judge.
        assert!(dense_enough(
            &flat_view(-1.),
            &spec(None, "13/0/0", far, crowded)
        ));
    }

    /// `flat_view` leaning back: w = 21 - 40y, depth 1 at the screen center.
    fn pitched_view() -> View {
        let mut view = flat_view(21.);
        view.matrix[7] = -40.;
        view
    }

    #[test]
    fn a_dense_leaf_chunk_where_the_camera_looks_is_never_a_speck() {
        // Bukchon at 14.65/pitch 58: a hanok block of 384 buildings at the
        // screen center had 28.3 px per building and was never requested,
        // although its tile was drawn and no ancestor held those buildings.
        let spec = |bounds: [f64; 4], instances| ResourceSpec {
            key: "overview:13/0/0:6".into(),
            kind: Kind::Overview,
            node: "13/0/0".into(),
            detail_zoom: None,
            origin: [0.; 3],
            bounds,
            payloads: Vec::new(),
            terrain_keys: Vec::new(),
            cpu: 0,
            gpu: 0,
            transient: 0,
            work: 0,
            instances,
            geometry: [0, 0],
        };
        let view = pitched_view();
        let speck = |bounds: [f64; 4], per_building: f64| {
            let (pixels, _) = ground_footprint(&view, &bounds).unwrap();
            (pixels / per_building) as u32
        };
        // Straddling the screen center: loads at any density, and stays.
        let center = [0.49, 0.49, 0.5025, 0.5025];
        let crowded = spec(center, speck(center, 1.));
        assert!(dense_enough(&view, &crowded));
        assert!(dense_enough_to_keep(&view, &crowded));
        // Just behind it (nearest corner at 1.125x the center depth) half
        // the threshold applies, so the picture has no edge to pop across.
        let behind = [0.49, 0.485, 0.5025, 0.496875];
        let (_, nearest) = ground_footprint(&view, &behind).unwrap();
        assert!((nearest - 1.125).abs() < 1e-9);
        assert!(dense_enough(
            &view,
            &spec(behind, speck(behind, MIN_PIXELS_PER_BUILDING * 0.6))
        ));
        assert!(!dense_enough(
            &view,
            &spec(behind, speck(behind, MIN_PIXELS_PER_BUILDING * 0.4))
        ));
        // Straight down the whole screen is at the focus depth.
        let flat = flat_view(1.);
        assert!(dense_enough(&flat, &spec(center, speck(center, 1.))));
        // Zooming back out through the LOD hysteresis judges it as before.
        let mut leaving = pitched_view();
        leaving.zoom = f64::from(LEAF_ZOOM) + LOD_ENTER_ZOOM - 0.01;
        let sparse = speck(center, MIN_PIXELS_PER_BUILDING * 0.9);
        assert!(!dense_enough(&leaving, &spec(center, sparse)));
        leaving.zoom += 0.01;
        assert!(dense_enough(&leaving, &spec(center, sparse)));
        // No ground point under the center: the full threshold as before.
        let mut sideways = pitched_view();
        sideways.matrix[0] = 0.;
        sideways.matrix[4] = 0.;
        assert_eq!(focus_depth(&sideways), None);
    }

    fn view(bounds: Value, zoom: f64) -> String {
        let b: [f64; 4] = serde_json::from_value(bounds.clone()).unwrap();
        let dx = b[2] - b[0];
        let dy = b[3] - b[1];
        let matrix = [
            2. / dx,
            0.,
            0.,
            0.,
            0.,
            -2. / dy,
            0.,
            0.,
            0.,
            0.,
            1.,
            0.,
            -1. - 2. * b[0] / dx,
            1. + 2. * b[1] / dy,
            0.,
            1.,
        ];
        json!({"bounds":bounds,"zoom":zoom,"matrix":matrix,"width":800,"height":800}).to_string()
    }
    fn setup(parent_children: bool, count: u32) -> (KoreaRuntime, Value, String) {
        let mut runtime = KoreaRuntime::new();
        let s = stub(7, 112, 50);
        let n = node(7, 112, 50, parent_children, count);
        runtime
            .register_manifest_json(&manifest(vec![s.clone()]))
            .unwrap();
        runtime.register_node_json(&n.to_string()).unwrap();
        let v = view(s["bounds"].clone(), 8.);
        (runtime, n, v)
    }
    fn plan(runtime: &mut KoreaRuntime, view: &str) -> Value {
        let plan: Value = serde_json::from_str(&runtime.plan_view_json(view).unwrap()).unwrap();
        assert_eq!(
            plan["usage"],
            serde_json::to_value(runtime.usage()).unwrap()
        );
        plan
    }
    fn ready_node(runtime: &mut KoreaRuntime, key: &str) {
        let keys = node_resources(&runtime.nodes[key], true)
            .cloned()
            .collect::<Vec<_>>();
        assert!(runtime.reserve_group(&keys, key));
        for key in keys {
            let r = &runtime.resources[&key];
            let (cpu, gpu) = (r.spec.cpu, r.spec.gpu);
            runtime
                .mark_resource_ready(&key, cpu as f64, gpu as f64)
                .unwrap();
        }
    }
    fn register_children(runtime: &mut KoreaRuntime, parent: &Value, count: u32) {
        for child in parent["children"].as_array().unwrap() {
            let (z, x, y) = parse_key(child["key"].as_str().unwrap()).unwrap();
            runtime
                .register_node_json(&node(z, x, y, false, count).to_string())
                .unwrap();
        }
    }
    fn add_details(node: &mut Value) {
        let key = node["key"].as_str().unwrap();
        node["details"] = json!(["a", "b"].map(|part| json!({
            "key":format!("detail:{key}:{part}"),"origin":node["origin"],"bounds":node["bounds"],
            "mesh":payload_value("/mesh",84),"metadata":payload_value("/metadata",0),
            "terrainKeys":[format!("terrain:{key}")],"cpuBytes":256,"gpuBytes":84,"transientBytes":336,"work":3
        })));
    }
    fn fulfill(runtime: &mut KoreaRuntime, p: &Value, pages: &BTreeMap<String, Value>) -> usize {
        for key in p["evictions"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            if runtime.resources.contains_key(key) {
                runtime.evict_resource(key).unwrap();
            }
        }
        let requests = p["requests"].as_array().unwrap();
        for request in requests {
            let key = request["key"].as_str().unwrap();
            if request["kind"] == "page" {
                let node = &pages[request["nodeKey"].as_str().unwrap()];
                runtime.register_node_json(&node.to_string()).unwrap();
            } else {
                runtime.mark_downloaded(key).unwrap();
                assert!(runtime.begin_decode(key).unwrap());
                let spec = runtime.resources[key].spec.clone();
                runtime
                    .mark_resource_ready(key, spec.cpu as f64, spec.gpu as f64)
                    .unwrap();
            }
        }
        requests.len()
    }

    #[test]
    fn all_four_children_and_overview_switch_atomically() {
        let (mut runtime, parent, v) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        for child in parent["children"].as_array().unwrap().iter().take(3) {
            ready_node(&mut runtime, child["key"].as_str().unwrap());
        }
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        let child = parent["children"][3]["key"].as_str().unwrap();
        runtime
            .mark_resource_ready(&format!("terrain:{child}"), 128., 108.)
            .unwrap();
        assert_eq!(plan(&mut runtime, &v)["renderNodes"], json!(["7/112/50"]));
        runtime
            .mark_resource_ready(&format!("overview:{child}:0"), 56., 56.)
            .unwrap();
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"].as_array().unwrap().len(), 4);
        assert!(
            !p["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("terrain:7/112/50"))
        );
    }

    #[test]
    fn child_failure_and_explicit_retry_keep_parent() {
        let (mut runtime, parent, v) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        let p = plan(&mut runtime, &v);
        let failed = p["requests"][0]["key"].as_str().unwrap().to_owned();
        runtime.mark_resource_failed(&failed, "404").unwrap();
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert!(
            p["requests"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["key"] != failed)
        );
        assert!(
            plan(&mut runtime, &v)["blocked"]["7/112/50"]
                .as_str()
                .unwrap()
                .starts_with("failed")
        );
        runtime.retry_failed();
        for child in parent["children"].as_array().unwrap() {
            ready_node(&mut runtime, child["key"].as_str().unwrap());
        }
        assert_eq!(
            plan(&mut runtime, &v)["renderNodes"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn one_failed_resource_is_requested_again_after_retry_resource() {
        let (mut runtime, parent, v) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        let p = plan(&mut runtime, &v);
        let failed = p["requests"][0]["key"].as_str().unwrap().to_owned();
        runtime.mark_resource_failed(&failed, "network").unwrap();
        let requested = |p: &Value| {
            p["requests"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["key"] == failed)
        };
        let p = plan(&mut runtime, &v);
        assert!(!requested(&p));
        assert!(
            p["blocked"]["7/112/50"]
                .as_str()
                .unwrap()
                .starts_with("failed")
        );
        // Resources that did not fail, and unknown keys, are left alone.
        let ready = runtime
            .resources
            .iter()
            .find(|(_, r)| r.state == State::Ready)
            .map(|(key, _)| key.clone())
            .unwrap();
        runtime.retry_resource(&ready);
        runtime.retry_resource("missing");
        assert_eq!(runtime.resources[&ready].state, State::Ready);
        runtime.retry_resource(&failed);
        assert_eq!(runtime.resources[&failed].state, State::Dormant);
        let p = plan(&mut runtime, &v);
        assert!(requested(&p), "{p}");
        assert!(p["blocked"].get("7/112/50").is_none());
    }

    #[test]
    fn cancelled_children_need_retry_and_keep_parent() {
        let (mut runtime, parent, v) = setup(true, 0);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 0);
        let p = plan(&mut runtime, &v);
        let key = p["requests"][0]["key"].as_str().unwrap();
        runtime.cancel_resource(key).unwrap();
        assert_eq!(plan(&mut runtime, &v)["renderNodes"], json!(["7/112/50"]));
        assert_eq!(runtime.resources[key].state, State::Failed);
        runtime.retry_failed();
        assert_eq!(runtime.resources[key].state, State::Dormant);
    }

    #[test]
    fn peak_budget_reserves_all_siblings_or_none_without_thrashing() {
        let (mut runtime, parent, v) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        runtime.limits.gpu_bytes = 300;
        let before = runtime.usage();
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert_eq!(p["blocked"]["7/112/50"], "budget");
        assert_eq!(
            runtime.usage().reserved_gpu_bytes,
            before.reserved_gpu_bytes
        );
        assert!(p["requests"].as_array().unwrap().is_empty());
        assert!(
            plan(&mut runtime, &v)["requests"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        runtime.limits.gpu_bytes = 10_000;
        assert!(
            !plan(&mut runtime, &v)["requests"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn network_four_decode_one_and_transient_are_shared() {
        let (mut runtime, parent, v) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        runtime.limits.transient_bytes = 500;
        let p = plan(&mut runtime, &v);
        assert!(p["requests"].as_array().unwrap().len() <= 4);
        assert!(runtime.usage().transient_bytes <= 500);
        let keys = p["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["key"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(keys.len() >= 2);
        for key in &keys {
            runtime.mark_downloaded(key).unwrap();
        }
        assert_eq!(runtime.usage().network, 0);
        assert!(runtime.begin_decode(&keys[0]).unwrap());
        assert!(!runtime.begin_decode(&keys[1]).unwrap());
        assert_eq!(runtime.usage().decode, 1);
        assert!(runtime.usage().reserved_cpu_bytes > 0);
        assert!(runtime.usage().transient_bytes <= 500);
    }

    #[test]
    fn lazily_requested_pages_do_not_load_national_catalog() {
        let mut runtime = KoreaRuntime::new();
        let roots = (0..70).map(|n| stub(7, n, 50)).collect::<Vec<_>>();
        runtime
            .register_manifest_json(&manifest(roots.clone()))
            .unwrap();
        let v = view(roots[33]["bounds"].clone(), 7.);
        let p = plan(&mut runtime, &v);
        // Closed bounds touch immediate neighbors; still no global load.
        assert!(p["requests"].as_array().unwrap().len() <= 3);
        assert!(runtime.nodes.is_empty());
        assert_eq!(runtime.stubs.len(), 70);
        assert!(runtime.usage().catalog_bytes < 100_000);
    }

    #[test]
    fn child_page_group_reserves_catalog_space_without_partially_allocating() {
        let (mut runtime, parent, v) = setup(true, 0);
        ready_node(&mut runtime, "7/112/50");
        let child = parent["children"][0]["key"].as_str().unwrap();
        let descriptor = runtime.page_spec(child, &page_key(child)).unwrap();
        let one_page_bytes = descriptor.cpu + spec_bytes(&descriptor);
        let before = runtime.usage();
        runtime.limits.cpu_bytes = before.cpu_bytes + one_page_bytes * 2;

        let blocked = plan(&mut runtime, &v);
        assert_eq!(blocked["blocked"]["7/112/50"], "budget");
        assert_eq!(blocked["renderNodes"], json!(["7/112/50"]));
        assert!(blocked["requests"].as_array().unwrap().is_empty());
        assert_eq!(runtime.usage().catalog_bytes, before.catalog_bytes);
        assert_eq!(runtime.usage().reserved_cpu_bytes, 0);

        runtime.limits.cpu_bytes = before.cpu_bytes + one_page_bytes * 4;
        let funded = plan(&mut runtime, &v);
        assert_eq!(funded["requests"].as_array().unwrap().len(), 4);
        assert_eq!(runtime.usage().reserved_cpu_bytes, descriptor.cpu * 4);
        assert_eq!(
            runtime.usage().catalog_bytes,
            before.catalog_bytes + spec_bytes(&descriptor) * 4
        );
    }

    #[test]
    fn page_that_exceeds_its_estimate_retries_after_cache_eviction() {
        let old_stub = stub(7, 112, 50);
        let next_stub = stub(7, 90, 50);
        let old_node = node(7, 112, 50, false, 0);
        let next_node = node(7, 90, 50, true, 1);
        let mut runtime = KoreaRuntime::new();
        runtime
            .register_manifest_json(&manifest(vec![old_stub.clone(), next_stub.clone()]))
            .unwrap();
        assert!(runtime.register_node_json(&old_node.to_string()).unwrap());
        let old_terrain = "terrain:7/112/50";
        assert!(runtime.reserve_group(&[old_terrain.to_owned()], "7/112/50"));
        runtime
            .mark_resource_ready(old_terrain, 64_000., 108.)
            .unwrap();
        plan(&mut runtime, &view(old_stub["bounds"].clone(), 7.));

        let next_view = view(next_stub["bounds"].clone(), 7.);
        let requested = plan(&mut runtime, &next_view);
        assert_eq!(requested["requests"][0]["key"], "page:7/90/50");
        let page_key = "page:7/90/50";
        // Deliberately underestimate the first reservation to exercise a
        // measured retry, without using a mismatched page size or checksum.
        runtime.resources.get_mut(page_key).unwrap().spec.cpu = 32;
        runtime.mark_downloaded(page_key).unwrap();
        assert!(runtime.begin_decode(page_key).unwrap());
        let usage = runtime.usage();
        runtime.limits.cpu_bytes = usage.cpu_bytes + usage.reserved_cpu_bytes;

        assert!(!runtime.register_node_json(&next_node.to_string()).unwrap());
        assert_eq!(runtime.resources[page_key].state, State::Dormant);
        assert!(runtime.resources[page_key].spec.cpu > 32);
        assert!(!runtime.nodes.contains_key("7/90/50"));
        assert_eq!(runtime.usage().reserved_cpu_bytes, 0);

        let reclaim = plan(&mut runtime, &next_view);
        assert_eq!(reclaim["blocked"]["7/90/50"], "budget");
        assert_eq!(reclaim["evictions"], json!([old_terrain]));
        assert!(reclaim["requests"].as_array().unwrap().is_empty());
        runtime.evict_resource(old_terrain).unwrap();

        let retried = plan(&mut runtime, &next_view);
        assert_eq!(retried["requests"][0]["key"], page_key);
        runtime.mark_downloaded(page_key).unwrap();
        assert!(runtime.begin_decode(page_key).unwrap());
        assert!(runtime.register_node_json(&next_node.to_string()).unwrap());
        assert!(runtime.nodes.contains_key("7/90/50"));
        assert_eq!(runtime.usage().reserved_cpu_bytes, 0);
        assert!(runtime.usage().cpu_bytes <= runtime.limits.cpu_bytes);
    }

    #[test]
    fn more_than_64_chunks_1023_global_sources_and_8mib_are_supported() {
        let (mut runtime, mut n, v) = setup(false, 0);
        runtime.nodes.clear();
        runtime.resources.clear();
        let mut chunks = Vec::new();
        for i in 0..80 {
            chunks.push(json!({"key":format!("overview:7/112/50:{i}"),"origin":n["origin"],"bounds":n["bounds"],
                "instances":payload_value("/instances",56*2048),"metadata":payload_value("/metadata",0),"instanceCount":2048,
                "cpuBytes":56*2048,"gpuBytes":56*2048,"transientBytes":224*2048,"work":36*2048}));
        }
        n["overview"] = json!(chunks);
        runtime.register_node_json(&n.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderResources"].as_array().unwrap().len(), 81);
        assert!(runtime.usage().cpu_bytes > 8 * MIB);
        assert!(runtime.usage().gpu_bytes < 96 * MIB);
    }

    fn candidates(runtime: &mut KoreaRuntime, count: usize, detail: bool) -> (String, Vec<u8>) {
        let origin = runtime.resources["overview:7/112/50:0"].spec.origin;
        let scale = 1. / 128.;
        let mut records = Vec::new();
        let mut bytes = Vec::new();
        for i in 0..count {
            let cell = i / 2;
            let x = (cell % 8) as f64;
            let z = (cell / 8) as f64;
            let center = [(x + 0.5) * scale / 8., (z + 0.5) * scale / 8.];
            let half = scale / 800.;
            let bounds = [
                (center[0] - half) as f32,
                (center[1] - half) as f32,
                (center[0] + half) as f32,
                (center[1] + half) as f32,
            ];
            let height = 10. + (i % 2) as f64;
            for value in bounds
                .into_iter()
                .chain([0f32; 4])
                .chain([height as f32 * 1e-8; 4])
            {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(&[180, 200, 220, 255]);
            bytes.extend_from_slice(&((i % 1023 + 1) as u32).to_le_bytes());
            records.push(json!({"globalId":format!("way/{i:05}"),"minHeight":0.,"renderHeight":height,
                "detailPieceKeys":if detail {vec!["detail:7/112/50:a","detail:7/112/50:b"]}else{Vec::new()},"terrainKeys":["terrain:7/112/50"]}));
        }
        (
            json!({"key":"overview:7/112/50:0","origin":origin,"buildings":records}).to_string(),
            bytes,
        )
    }

    fn footprint_page(z: u32, x: u32, y: u32, children: bool, costs: &[u32]) -> Value {
        let mut n = node(z, x, y, children, costs.len() as u32);
        n["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        if !costs.is_empty() {
            let mesh = costs.len() as u64 * 20 * 28;
            let indices = costs.iter().map(|cost| *cost as u64).sum::<u64>() * 4;
            let overview = &mut n["overview"][0];
            overview["mesh"] = payload_value("/footprint", mesh);
            overview["indices"] = payload_value("/footprint-indices", indices);
            overview["vertexCount"] = json!(costs.len() * 20);
            overview["indexCount"] = json!(indices / 4);
            overview["work"] = json!(indices / 4);
            overview["gpuBytes"] = json!(mesh + indices);
            overview["cpuBytes"] = json!(mesh * 4 + indices * 3 + costs.len() as u64 * 1024);
            overview["transientBytes"] = json!((mesh + indices + costs.len() as u64 * 56) * 4);
        }
        n
    }

    #[test]
    fn outline_chunks_request_one_file_and_reject_mixed_payloads() {
        let s = stub(7, 112, 50);
        let mut root: Value = serde_json::from_str(&manifest(vec![s])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        let page_with = |keep_mesh: bool, cpu: Option<u64>| {
            let mut n = footprint_page(7, 112, 50, false, &[30, 60]);
            let overview = n["overview"][0].as_object_mut().unwrap();
            for role in ["mesh", "indices", "instances", "metadata"] {
                if !(keep_mesh && role == "mesh") {
                    overview.remove(role);
                }
            }
            overview.insert("outlines".into(), payload_value("/outlines", 512));
            if let Some(cpu) = cpu {
                overview.insert("cpuBytes".into(), json!(cpu));
            }
            n.to_string()
        };
        let page = |keep_mesh: bool| page_with(keep_mesh, None);
        let mut runtime = KoreaRuntime::new();
        runtime.register_manifest_json(&root.to_string()).unwrap();
        runtime.register_node_json(&page(false)).unwrap();
        let spec = &runtime.resources["overview:7/112/50:0"].spec;
        let roles: Vec<_> = spec.payloads.iter().map(|p| p.role.as_str()).collect();
        assert_eq!(roles, ["outlines"]);
        assert_eq!(spec.geometry, [40, 90]);

        let mut runtime = KoreaRuntime::new();
        runtime.register_manifest_json(&root.to_string()).unwrap();
        assert!(runtime.register_node_json(&page(true)).is_err());

        // A reservation must at least cover the source mesh and the records
        // each building keeps.
        let floor = crate::footprint_codec::resident_cpu_bytes(40, 90, 2, 0) as u64;
        for (cpu, accepted) in [(floor, true), (floor - 1, false)] {
            let mut runtime = KoreaRuntime::new();
            runtime.register_manifest_json(&root.to_string()).unwrap();
            let registered = runtime.register_node_json(&page_with(false, Some(cpu)));
            assert_eq!(registered.is_ok(), accepted, "{cpu}");
        }
    }

    /// The view of tile 7/112/50 moved east by `shift` tile widths.
    fn shifted_view(shift: f64) -> String {
        let tile = 1. / 128.;
        let west = (112. + shift) * tile;
        view(json!([west, 50. * tile, west + tile, 51. * tile]), 7.)
    }

    #[test]
    fn shapes_beside_the_screen_are_kept_and_new_ones_start_near_it() {
        // Both buildings sit 1/16 tile from the west edge of the tile.
        let (mut runtime, _, _) = footprint_setup(&[30, 60]);
        let mut admit = |shift: f64| -> Value {
            serde_json::from_str(
                &runtime
                    .admit_overview_json(&shifted_view(shift), 0.)
                    .unwrap(),
            )
            .unwrap()
        };
        let on_screen = admit(0.);
        assert_eq!(on_screen["count"], 2);
        assert_eq!(on_screen["chunks"][0]["onScreen"], json!([true, true]));
        // Panned off screen by less than KEEP_MARGIN: still built, not counted.
        let beside = admit(0.5);
        assert_eq!(beside["count"], 0);
        assert_eq!(
            beside["chunks"][0]["indices"],
            on_screen["chunks"][0]["indices"]
        );
        assert_eq!(beside["chunks"][0]["onScreen"], json!([false, false]));
        assert!(
            admit(1.).as_object().unwrap()["chunks"] == json!([]),
            "beyond KEEP_MARGIN"
        );
        // Coming back, a chunk with no shapes starts only within ADMIT_MARGIN.
        assert_eq!(admit(0.5)["chunks"], json!([]));
        assert_eq!(admit(0.3)["chunks"][0]["onScreen"], json!([false, false]));
        assert_eq!(admit(0.)["count"], 2);
    }

    #[test]
    fn a_resident_chunk_beside_the_view_stays_drawn_until_memory_is_needed() {
        let mut runtime = KoreaRuntime::new();
        let mut root: Value =
            serde_json::from_str(&manifest(vec![stub(7, 112, 50), stub(7, 113, 50)])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime.register_manifest_json(&root.to_string()).unwrap();
        for page in [
            footprint_page(7, 112, 50, false, &[30]),
            footprint_page(7, 113, 50, false, &[]),
        ] {
            runtime.register_node_json(&page.to_string()).unwrap();
        }
        ready_node(&mut runtime, "7/112/50");
        ready_node(&mut runtime, "7/113/50");
        const KEY: &str = "overview:7/112/50:0";
        ready_footprint(&mut runtime, KEY, &[30]);
        let has = |list: &Value| list.as_array().unwrap().contains(&json!(KEY));
        assert!(has(
            &plan(&mut runtime, &shifted_view(0.))["renderResources"]
        ));
        // Past the guard band but within RETAIN_PADDING: drawn, not evicted.
        let beside = plan(&mut runtime, &shifted_view(1.3));
        assert!(has(&beside["renderResources"]) && !has(&beside["evictions"]));
        // Beyond the padding the chunk is no longer drawn.
        assert!(!has(
            &plan(&mut runtime, &shifted_view(2.))["renderResources"]
        ));
        assert!(has(
            &plan(&mut runtime, &shifted_view(1.3))["renderResources"]
        ));
        // Soft headroom alone never drops a kept chunk.
        let used = runtime.usage().cpu_bytes;
        runtime.limits.cpu_bytes = used;
        let soft = plan(&mut runtime, &shifted_view(1.3));
        assert!(!has(&soft["evictions"]) && has(&soft["renderResources"]));
        // A waiting request may take its memory; it is then no longer drawn.
        runtime
            .budget_needs
            .insert("7/113/50".into(), BudgetNeed { cpu: used, gpu: 0 });
        let pressure = plan(&mut runtime, &shifted_view(1.3));
        assert!(has(&pressure["evictions"]) && !has(&pressure["renderResources"]));
        runtime.evict_resource(KEY).unwrap();
    }

    #[test]
    fn a_transfer_turned_away_from_finishes_within_the_margin_unless_it_blocks_others() {
        const KEY: &str = "overview:7/112/50:0";
        const NEIGHBOR: &str = "overview:7/113/50:0";
        // KEY is downloading. The east neighbor may hold another footprint
        // chunk, wanted from the start and waiting when there is one slot.
        let setup = |neighbor: &[u32], network: usize, chunks: usize| {
            let mut runtime = KoreaRuntime::with_limits(RuntimeLimits {
                network,
                ..RuntimeLimits::default()
            });
            let mut root: Value =
                serde_json::from_str(&manifest(vec![stub(7, 112, 50), stub(7, 113, 50)])).unwrap();
            root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
            runtime.register_manifest_json(&root.to_string()).unwrap();
            let mut own = footprint_page(7, 112, 50, false, &[30]);
            for i in 1..chunks {
                let mut more = own["overview"][0].clone();
                more["key"] = json!(format!("overview:7/112/50:{i}"));
                own["overview"].as_array_mut().unwrap().push(more);
            }
            for page in [own, footprint_page(7, 113, 50, false, neighbor)] {
                runtime.register_node_json(&page.to_string()).unwrap();
            }
            ready_node(&mut runtime, "7/112/50");
            ready_node(&mut runtime, "7/113/50");
            let p = plan(&mut runtime, &shifted_view(0.));
            assert!(
                p["requests"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["key"] == KEY)
            );
            assert_eq!(runtime.resources[KEY].state, State::Requested);
            runtime
        };
        let has = |list: &Value, key: &str| list.as_array().unwrap().contains(&json!(key));

        // Out of the frustum but within RETAIN_PADDING: it finishes, is then
        // drawn beside the view, and turning back requests nothing.
        let mut runtime = setup(&[], 6, 1);
        let beside = plan(&mut runtime, &shifted_view(1.3));
        assert!(!has(&beside["evictions"], KEY));
        assert_eq!(runtime.resources[KEY].state, State::Requested);
        let spec = runtime.resources[KEY].spec.clone();
        runtime
            .mark_resource_ready(KEY, spec.cpu as f64, spec.gpu as f64)
            .unwrap();
        let (json, packed) = footprint_candidates(&mut runtime, KEY, &[30]);
        runtime.register_candidates_json(&json, &packed).unwrap();
        assert!(has(
            &plan(&mut runtime, &shifted_view(1.3))["renderResources"],
            KEY
        ));
        let back = plan(&mut runtime, &shifted_view(0.));
        assert!(has(&back["renderResources"], KEY) && back["requests"] == json!([]));

        // Beyond the padding, or across the country, it is canceled at once.
        for shift in [2., -100.] {
            let mut runtime = setup(&[], 6, 1);
            assert!(has(
                &plan(&mut runtime, &shifted_view(shift))["evictions"],
                KEY
            ));
        }

        // Soft headroom alone does not cancel it: its memory is reserved.
        // Memory a waiting request needs does.
        let mut runtime = setup(&[], 6, 1);
        let used = runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes;
        runtime.limits.cpu_bytes = used;
        let soft = plan(&mut runtime, &shifted_view(1.3));
        assert!(!has(&soft["evictions"], KEY));
        runtime
            .budget_needs
            .insert("7/113/50".into(), BudgetNeed { cpu: used, gpu: 0 });
        assert!(has(
            &plan(&mut runtime, &shifted_view(1.3))["evictions"],
            KEY
        ));

        // Two kept transfers, and a waiting request needing one byte more
        // than the unused ground out of view holds: that ground goes first,
        // then only one transfer, the least recently used.
        let mut runtime = setup(&[], 6, 2);
        let other = "overview:7/112/50:1";
        assert_eq!(runtime.resources[other].state, State::Requested);
        let used = runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes;
        runtime.limits.cpu_bytes = used;
        runtime
            .budget_needs
            .insert("7/113/50".into(), BudgetNeed { cpu: 1, gpu: 0 });
        let short = plan(&mut runtime, &shifted_view(1.3));
        assert_eq!(short["evictions"], json!(["terrain:7/112/50"]));
        let mut runtime = setup(&[], 6, 2);
        let used = runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes;
        runtime.limits.cpu_bytes = used;
        let ground = runtime.resources["terrain:7/112/50"].spec.cpu;
        runtime.budget_needs.insert(
            "7/113/50".into(),
            BudgetNeed {
                cpu: ground + 1,
                gpu: 0,
            },
        );
        let short = plan(&mut runtime, &shifted_view(1.3));
        assert_eq!(short["evictions"], json!(["terrain:7/112/50", KEY]));

        // A wanted chunk waiting for the only network slot takes it.
        let mut runtime = setup(&[30], 1, 1);
        assert_eq!(runtime.resources[NEIGHBOR].state, State::Reserved);
        let turned = plan(&mut runtime, &shifted_view(1.3));
        assert!(has(&turned["evictions"], KEY));
        runtime.cancel_resource(KEY).unwrap();
        let next = plan(&mut runtime, &shifted_view(1.3));
        assert!(
            next["requests"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["key"] == NEIGHBOR)
        );
        // With a slot for each, the turned-away transfer stays.
        let mut runtime = setup(&[30], 2, 1);
        assert_eq!(runtime.resources[NEIGHBOR].state, State::Requested);
        assert!(!has(
            &plan(&mut runtime, &shifted_view(1.3))["evictions"],
            KEY
        ));
    }

    #[test]
    fn a_turned_away_transfer_yields_its_slot_only_to_a_start_it_allows() {
        const KEY: &str = "overview:7/112/50:0";
        const NEIGHBOR: &str = "overview:7/113/50:0";
        const FAR: &str = "overview:7/20/50:0";
        // KEY downloads, NEIGHBOR waits; FAR is a third node far west.
        let setup = |network: usize, neighbor: &[u32], transient_of_key: bool| {
            let mut runtime = KoreaRuntime::with_limits(RuntimeLimits {
                network,
                ..RuntimeLimits::default()
            });
            let stubs = vec![stub(7, 112, 50), stub(7, 113, 50), stub(7, 20, 50)];
            let mut root: Value = serde_json::from_str(&manifest(stubs)).unwrap();
            root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
            runtime.register_manifest_json(&root.to_string()).unwrap();
            for page in [
                footprint_page(7, 112, 50, false, &[30]),
                footprint_page(7, 113, 50, false, neighbor),
                footprint_page(7, 20, 50, false, &[30]),
            ] {
                runtime.register_node_json(&page.to_string()).unwrap();
            }
            for node in ["7/112/50", "7/113/50", "7/20/50"] {
                ready_node(&mut runtime, node);
            }
            if transient_of_key {
                runtime.limits.transient_bytes = runtime.resources[KEY].spec.transient;
            }
            runtime
        };
        let evicts =
            |p: &Value, key: &str| p["evictions"].as_array().unwrap().contains(&json!(key));

        // A transfer cancelled anyway frees its slot first: FAR, started for
        // an earlier view, makes room for NEIGHBOR, so KEY finishes.
        let mut runtime = setup(1, &[30], false);
        plan(&mut runtime, &shifted_view(-92.));
        assert_eq!(runtime.resources[FAR].state, State::Requested);
        runtime.limits.network = 2;
        assert!(evicts(&plan(&mut runtime, &shifted_view(0.)), FAR));
        assert_eq!(runtime.resources[KEY].state, State::Requested);
        assert_eq!(runtime.resources[NEIGHBOR].state, State::Reserved);
        let turned = plan(&mut runtime, &shifted_view(1.3));
        assert!(evicts(&turned, FAR) && !evicts(&turned, KEY));

        // Room for transient bytes: KEY gives it up when that lets NEIGHBOR
        // start, never for a request too large to start either way.
        for (neighbor, yields) in [(&[30][..], true), (&[30, 30][..], false)] {
            let mut runtime = setup(6, neighbor, true);
            plan(&mut runtime, &shifted_view(0.));
            assert_eq!(runtime.resources[KEY].state, State::Requested);
            assert_eq!(runtime.resources[NEIGHBOR].state, State::Reserved);
            assert_eq!(evicts(&plan(&mut runtime, &shifted_view(1.3)), KEY), yields);
        }
    }

    #[test]
    fn a_zoomed_out_leaf_chunk_gives_its_memory_to_waiting_coarse_chunks() {
        let mut runtime = KoreaRuntime::new();
        let mut root: Value =
            serde_json::from_str(&manifest(vec![stub(7, 112, 50), stub(7, 113, 50)])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime.register_manifest_json(&root.to_string()).unwrap();
        let costs = [30; 200];
        // A chunk shown from zoom 13 is judged like a leaf chunk.
        let mut leaf = footprint_page(7, 112, 50, false, &costs);
        leaf["overview"][0]["detailZoom"] = json!(13);
        for page in [leaf, footprint_page(7, 113, 50, false, &[])] {
            runtime.register_node_json(&page.to_string()).unwrap();
        }
        ready_node(&mut runtime, "7/112/50");
        ready_node(&mut runtime, "7/113/50");
        const KEY: &str = "overview:7/112/50:0";
        ready_footprint(&mut runtime, KEY, &costs);
        // An 800 px view `tiles` chunk widths wide, centred on the chunk.
        let zoomed_out = |tiles: f64| {
            let tile = 1. / 128.;
            let (x, y) = (112.5 * tile, 50.5 * tile);
            let half = tiles * tile / 2.;
            view(json!([x - half, y - half, x + half, y + half]), 13.)
        };
        let has = |list: &Value| list.as_array().unwrap().contains(&json!(KEY));
        assert!(has(&plan(&mut runtime, &zoomed_out(1.))["renderResources"]));
        // Zooming out alone never drops a loaded chunk.
        assert!(has(
            &plan(&mut runtime, &zoomed_out(16.))["renderResources"]
        ));
        let used = runtime.usage().cpu_bytes;
        runtime.limits.cpu_bytes = used;
        let waiting = |runtime: &mut KoreaRuntime, tiles: f64| {
            runtime
                .budget_needs
                .insert("7/113/50".into(), BudgetNeed { cpu: used, gpu: 0 });
            plan(runtime, &zoomed_out(tiles))
        };
        // 67 px wide is 22 px² per building: below the loading density but
        // above the keeping one, so a waiting request cannot take it.
        let between = waiting(&mut runtime, 12.);
        assert!(!has(&between["evictions"]) && has(&between["renderResources"]));
        // At 50 px wide (12.5 px² per building) it gives its memory to the
        // waiting request.
        let speck = waiting(&mut runtime, 16.);
        assert!(has(&speck["evictions"]) && !has(&speck["renderResources"]));
        runtime.evict_resource(KEY).unwrap();
    }

    fn footprint_setup(costs: &[u32]) -> (KoreaRuntime, Value, String) {
        let mut runtime = KoreaRuntime::new();
        let s = stub(7, 112, 50);
        let mut root: Value = serde_json::from_str(&manifest(vec![s.clone()])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime.register_manifest_json(&root.to_string()).unwrap();
        let n = footprint_page(7, 112, 50, false, costs);
        runtime.register_node_json(&n.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        ready_footprint(&mut runtime, "overview:7/112/50:0", costs);
        let spec = runtime.resources["terrain:7/112/50"].spec.clone();
        runtime
            .register_ground(
                &spec.key,
                &spec.origin,
                &spec.bounds,
                vec![0.; 129 * 129],
                vec![1; 129 * 129],
            )
            .unwrap();
        let v = view(s["bounds"].clone(), 7.);
        plan(&mut runtime, &v);
        (runtime, n, v)
    }

    fn ready_footprint(runtime: &mut KoreaRuntime, key: &str, costs: &[u32]) {
        assert!(runtime.reserve_group(&[key.into()], "test-footprint"));
        let spec = runtime.resources[key].spec.clone();
        runtime
            .mark_resource_ready(key, spec.cpu as f64, spec.gpu as f64)
            .unwrap();
        let (json, packed) = footprint_candidates(runtime, key, costs);
        runtime.register_candidates_json(&json, &packed).unwrap();
    }

    /// The candidate catalog a footprint chunk registers when it is decoded.
    fn footprint_candidates(
        runtime: &mut KoreaRuntime,
        key: &str,
        costs: &[u32],
    ) -> (String, Vec<u8>) {
        let (mut metadata, packed) = {
            let (json, packed) = candidates(runtime, costs.len(), false);
            (serde_json::from_str::<Value>(&json).unwrap(), packed)
        };
        metadata["key"] = json!(key);
        let mut offset = 0;
        for (i, cost) in costs.iter().enumerate() {
            let meta = &mut metadata["buildings"][i];
            meta["terrainKeys"] = json!([]);
            meta["vertexRange"] = json!([i * 20, 20]);
            meta["indexRange"] = json!([offset, cost]);
            meta["fullWork"] = json!(cost);
            meta["roofWork"] = json!(6);
            meta["roofIndexCount"] = json!(6);
            meta["geometricErrorMeters"] = meta["renderHeight"].clone();
            meta["sourceSlot"] = json!(i + 1);
            offset += cost;
        }
        (metadata.to_string(), packed)
    }

    #[test]
    fn a_footprint_descriptor_reserves_everything_its_decoded_chunk_keeps() {
        use crate::footprint_codec::{self, CodecBuilding, RESIDENT_CANDIDATE_BYTES};
        assert!(std::mem::size_of::<Candidate>() <= RESIDENT_CANDIDATE_BYTES);
        // Long ASCII names on single squares: the most string bytes a
        // building can keep for its geometry, as UTF-16 in the browser.
        let origin = [112. / 128., 0., 50. / 128.];
        let side = 2e-7;
        let buildings: Vec<_> = (0..40)
            .map(|i| {
                let [x, y] = [origin[0] + f64::from(i) * 2. * side, origin[2] + side];
                CodecBuilding {
                    global_id: format!("gis/{i:030}"),
                    name: Some("n".repeat(4000)),
                    source: "vworld-building-register".into(),
                    height: Some(12.5),
                    levels: Some(4.),
                    min_height: 0.,
                    render_height: 12.5,
                    area_meters2: 4.,
                    building: None,
                    min_height_raw: None,
                    min_height_ignored: false,
                    polygons: vec![vec![vec![
                        [x, y],
                        [x + side, y],
                        [x + side, y + side],
                        [x, y + side],
                    ]]],
                    roofs: Vec::new(),
                }
            })
            .collect();
        let built = footprint_codec::build("overview:7/112/50:0", origin, &buildings).unwrap();
        let owner = crate::footprints::FootprintMesh::from_packed(
            built.vertices.clone(),
            built.indices.clone(),
            &built.metadata,
            4 << 20,
        )
        .unwrap();
        // `footprintDetails` in dist/beta_3/stream.js: IDs and offsets, the
        // retained fields as JSON, and each global ID string.
        let metadata: Value = serde_json::from_str(&built.metadata).unwrap();
        let details = metadata["buildings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                let record = json!({"name":b["name"],"source":b["source"],"height":b["height"],
                    "levels":b["levels"],"areaMeters2":b["areaMeters2"]})
                .to_string();
                let id = b["globalId"].as_str().unwrap();
                8 + 2 * record.encode_utf16().count() + 32 + 2 * id.encode_utf16().count()
            })
            .sum::<usize>()
            + 4
            + 256;
        // `register_candidates_json` charges records, ID strings and a header.
        let candidates = buildings.len() * std::mem::size_of::<Candidate>()
            + buildings.iter().map(|b| b.global_id.len()).sum::<usize>()
            + 128;
        // The anchored mesh is built, uploaded and freed: one shared slot.
        assert!(owner.anchored_cpu_limit() <= footprint_codec::MAX_ANCHORED_CPU_BYTES);
        let kept = owner.cpu_bytes() + details + candidates;
        let reserved = footprint_codec::resident_cpu_bytes(
            built.vertices.len() / 28,
            built.indices.len(),
            buildings.len(),
            built.metadata.len(),
        );
        assert!(kept <= reserved, "{kept} > {reserved}");
    }

    #[test]
    fn an_evicted_chunk_reserves_room_for_its_candidates_again() {
        // The browser adapter unregisters candidates while releasing the chunk,
        // before `evict_resource`; other callers may evict directly.
        for adapter_releases_first in [true, false] {
            evicted_chunk_reserves_room_for_its_candidates(adapter_releases_first);
        }
    }

    fn evicted_chunk_reserves_room_for_its_candidates(adapter_releases_first: bool) {
        let (mut runtime, _, _) = footprint_setup(&[30]);
        const KEY: &str = "overview:7/112/50:0";
        let gpu = runtime.resources[KEY].spec.gpu as f64;
        let owned = runtime.resources[KEY].spec.cpu + runtime.resource_aux_cpu(KEY);
        assert!(runtime.resource_aux_cpu(KEY) > 0);
        plan(&mut runtime, &view(stub(7, 1, 1)["bounds"].clone(), 7.));
        if adapter_releases_first {
            runtime.unregister_candidates(KEY);
        }
        runtime.evict_resource(KEY).unwrap();
        // The next load must reserve everything it will own again, or a tight
        // budget accepts the request and then rejects the decoded chunk.
        let base = runtime.usage().cpu_bytes;
        runtime.limits.cpu_bytes = base + owned - 1;
        assert!(!runtime.reserve_group(&[KEY.into()], "reload"));
        runtime.blocked.clear();
        runtime.limits.cpu_bytes = base + owned;
        assert!(runtime.reserve_group(&[KEY.into()], "reload"));
        let (json, packed) = footprint_candidates(&mut runtime, KEY, &[30]);
        runtime.register_candidates_json(&json, &packed).unwrap();
        let measured = owned - runtime.resource_aux_cpu(KEY);
        runtime
            .mark_resource_ready(KEY, measured as f64, gpu)
            .unwrap();
    }

    fn wall_error_view(v: &str, pixels: f64) -> String {
        let mut v: Value = serde_json::from_str(v).unwrap();
        // way/00000 has 10 m * 1e-8 Mercator units in this controlled fixture.
        v["matrix"][9] = json!(pixels / (10. * 1e-8 * 400.));
        v.to_string()
    }

    #[test]
    fn far_specks_and_warm_only_shapes_leave_the_dense_center_its_overflow() {
        let (runtime, _, _) = footprint_setup(&[30; 66]);
        let list = &runtime.candidates["overview:7/112/50:0"].candidates;
        // Three shapes in the center cell; one late shape in each other cell
        // (a speck, or a shape of a resident chunk this view would not load).
        let cells = |late: Option<bool>| {
            let mut cells: [Vec<Ranked<'_, '_>>; 64] = std::array::from_fn(|_| Vec::new());
            let others = (0..64).filter(|&c| c != 27);
            for (i, cell) in [27, 27, 27].into_iter().chain(others).enumerate() {
                let center = cell == 27;
                cells[cell].push(Ranked {
                    chunk: "overview:7/112/50:0",
                    candidate: &list[i],
                    size: if center { 20. } else { 4. },
                    cell,
                    selected: false,
                    lod: FootprintLod::Full,
                    work: 30,
                    error_pixels: None,
                    reason: "test",
                    node_z: 13,
                    footprint: true,
                    gap: 0.,
                    late: late.unwrap_or(!center),
                });
            }
            for cell in &mut cells {
                cell.sort_by(rank_cmp);
            }
            cells
        };
        let admit = |cells: &[Vec<Ranked<'_, '_>>]| {
            let (mut work, mut unique, mut admitted) = (0, HashSet::new(), Vec::new());
            share_cells(cells, 64 * 30, &mut work, &mut unique, &mut admitted);
            assert!(work <= 64 * 30);
            let center = admitted.iter().filter(|r| r.cell == 27).count();
            (center, admitted.len(), unique.len())
        };
        // Late shapes share only what the center leaves: all three drawn,
        // 61 of the 63 others, the same total under the same cap, no repeats.
        assert_eq!(admit(&cells(None)), (3, 64, 64));
        // Without the tier (or with every shape late, as in a zoomed-out city)
        // it is the plain equal-share order: one per cell.
        assert_eq!(admit(&cells(Some(false))), (1, 64, 64));
        assert_eq!(admit(&cells(Some(true))), (1, 64, 64));
    }

    #[test]
    fn specks_the_budget_would_drop_draw_their_roof_lowest_wall_error_first() {
        let (runtime, _, _) = footprint_setup(&[30; 9]);
        let list = &runtime.candidates["overview:7/112/50:0"].candidates;
        // (wall error, projected size, selected, late) per candidate: two
        // larger shapes, a speck over the error cap, three eligible specks
        // (1, 2 and 1.5 px), one without a known error, a larger late shape
        // of a warm-only chunk and a selected speck.
        let shapes = [
            (None, 20., false, false),
            (None, 20., false, false),
            (Some(3.), 4., false, true),
            (Some(1.), 4., false, true),
            (Some(2.), 4., false, true),
            (None, 4., false, true),
            (Some(0.5), 8., false, true),
            (Some(0.5), 4., true, true),
            (Some(1.5), 4., false, true),
        ];
        // `twin`: a second occurrence of candidate 3 (as from an overlapping
        // chunk) in that cell, with its size, tier and chunk zoom.
        let cells = |twin: Option<(usize, f64, bool, u32)>| {
            let mut cells: [Vec<Ranked<'_, '_>>; 64] = std::array::from_fn(|_| Vec::new());
            let twin =
                twin.map(|(cell, size, late, z)| (cell, 3, (Some(1.), size, false, late), z));
            for (cell, i, (error, size, selected, late), node_z) in shapes
                .into_iter()
                .enumerate()
                .map(|(i, s)| (i * 3, i, s, 13))
                .chain(twin)
            {
                cells[cell].push(Ranked {
                    chunk: "overview:7/112/50:0",
                    candidate: &list[i],
                    size,
                    cell,
                    selected,
                    lod: FootprintLod::Full,
                    work: 30,
                    error_pixels: error,
                    reason: "test",
                    node_z,
                    footprint: true,
                    gap: 0.,
                    late,
                });
            }
            cells
        };
        // As `admit_overview_json`: the selected shape first, then the cells.
        let admitted = |cells: &[Vec<Ranked<'_, '_>>], remaining: u64| {
            let (mut work, mut unique, mut admitted) = (0, HashSet::new(), Vec::new());
            for ranked in cells.iter().flatten().filter(|r| r.selected) {
                unique.insert(ranked.candidate.meta.global_id.as_str());
                work += ranked.work;
                admitted.push(ranked);
            }
            share_cells(cells, remaining, &mut work, &mut unique, &mut admitted);
            assert!(work <= remaining);
            admitted.len()
        };
        let admit = |remaining: u64, twin: Option<(usize, f64, bool, u32)>| {
            let mut cells = cells(twin);
            roof_specks_to_fit(&mut cells, remaining);
            let roofs = cells
                .iter()
                .flatten()
                .filter(|r| r.lod == FootprintLod::Roof)
                .map(|r| r.candidate.index)
                .collect::<BTreeSet<_>>();
            (roofs, admitted(&cells, remaining))
        };
        let roofs = |list: &[u32]| list.iter().copied().collect::<BTreeSet<_>>();
        // Every shape fits at full geometry: nothing changes.
        assert_eq!(admit(270, None), (roofs(&[]), 9));
        // 30 short: the lowest errors (1 px, then 1.5 px) draw their roof
        // prefix (6 instead of 30) and all nine fit. The 3 px speck, the one
        // without a known error, the larger warm-only shape and the selected
        // speck keep their walls.
        assert_eq!(admit(240, None), (roofs(&[3, 8]), 9));
        // Without this step one late shape would be left out.
        assert_eq!(admitted(&cells(None), 240), 8);
        // Even every eligible roof cannot fit: only those three change.
        assert_eq!(admit(150, None).0, roofs(&[3, 4, 8]));
        // Larger shapes do not all fit: late shapes get no work, no change.
        assert_eq!(admit(80, None), (roofs(&[]), 2));
        // Candidate 3 also appears larger in another chunk. Its first
        // occurrence in admission order is not a speck, so it keeps its walls
        // wherever the cells list it, and the result does not depend on that.
        for twin in [1, 62] {
            assert_eq!(admit(240, Some((twin, 8., true, 13))), (roofs(&[4, 8]), 9));
            // An early (not late) copy in a coarser chunk: `rank_cmp` alone
            // prefers the z13 speck, but admission takes the early copy in
            // its first round at full geometry. A roof on the speck would
            // save nothing and leave a late shape out.
            assert_eq!(admit(240, Some((twin, 8., false, 12))), (roofs(&[4, 8]), 9));
        }
    }

    #[test]
    fn footprint_admission_charges_real_index_work_and_selection_keeps_full_geometry() {
        let (mut runtime, _, v) = footprint_setup(&[30, 60]);
        runtime.limits.submitted_work = 6 + 12;
        let a: Value = serde_json::from_str(&runtime.admit_overview_json(&v, 6.).unwrap()).unwrap();
        assert_eq!(a["count"], 2);
        assert_eq!(a["submittedWork"], 18);
        assert_eq!(a["chunks"][0]["roofOnly"], json!([true, true]));
        assert!(
            a["transitions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["lod"] == "roof")
        );
        runtime.toggle_selection("way/00000").unwrap();
        runtime.limits.submitted_work = 6 + 30 + 6;
        let a: Value = serde_json::from_str(&runtime.admit_overview_json(&v, 6.).unwrap()).unwrap();
        assert_eq!(a["count"], 2);
        assert_eq!(a["submittedWork"], 42);
        assert_eq!(a["chunks"][0]["roofOnly"], json!([false, true]));
        assert_eq!(a["transitions"][0]["reason"], "selected");
        assert_eq!(
            runtime.candidate_cpu_bytes("overview:7/112/50:0") as u64,
            runtime.candidates["overview:7/112/50:0"].cpu_bytes
        );
    }

    #[test]
    fn footprint_screen_error_changes_lod_at_fixed_zoom_with_per_building_hysteresis() {
        let (mut runtime, _, v) = footprint_setup(&[30]);
        for (error, roof, reason) in [
            (0.6, true, "subpixel-wall-error"),
            (1., true, "hysteresis"),
            (1.3, false, "wall-error-above-threshold"),
            (1., false, "hysteresis"),
            (0.7, true, "subpixel-wall-error"),
        ] {
            let a: Value = serde_json::from_str(
                &runtime
                    .admit_overview_json(&wall_error_view(&v, error), 6.)
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(a["chunks"][0]["roofOnly"], json!([roof]));
            assert_eq!(a["transitions"][0]["reason"], reason);
            assert!((a["transitions"][0]["errorPixels"].as_f64().unwrap() - error).abs() < 1e-5);
        }
        let again = runtime
            .admit_overview_json(&wall_error_view(&v, 0.7), 6.)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&again).unwrap()["transitionCount"],
            0
        );
    }

    #[test]
    fn hidden_footprint_drops_its_lod_history_before_reentry() {
        let (mut runtime, _, v) = footprint_setup(&[30]);
        let key = "overview:7/112/50:0";
        runtime
            .admit_overview_json(&wall_error_view(&v, 0.6), 6.)
            .unwrap();
        assert!(runtime.candidates[key].has_lod_history);
        runtime.rendering.remove(key);
        runtime.admit_overview_json(&v, 6.).unwrap();
        assert!(!runtime.candidates[key].has_lod_history);
        assert_eq!(runtime.candidates[key].candidates[0].previous_lod, None);
        runtime.rendering.insert(key.into());
        let restored: Value = serde_json::from_str(
            &runtime
                .admit_overview_json(&wall_error_view(&v, 1.), 6.)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(restored["chunks"][0]["roofOnly"], json!([false]));
        assert_eq!(restored["transitionCount"], 1);
    }

    #[test]
    fn footprint_near_plane_and_missing_active_ground_keep_full_lod() {
        let (mut runtime, _, v) = footprint_setup(&[30]);
        let mut near: Value = serde_json::from_str(&v).unwrap();
        near["matrix"][14] = json!(-2.);
        near["matrix"][10] = json!(2. / 1e-7);
        let a: Value =
            serde_json::from_str(&runtime.admit_overview_json(&near.to_string(), 6.).unwrap())
                .unwrap();
        assert_eq!(a["chunks"][0]["roofOnly"], json!([false]));
        assert_eq!(a["transitions"][0]["errorPixels"], Value::Null);
        runtime.grounds.clear();
        let a: Value = serde_json::from_str(&runtime.admit_overview_json(&v, 6.).unwrap()).unwrap();
        assert_eq!(a["chunks"][0]["roofOnly"], json!([false]));
        assert_eq!(
            a["transitions"][0]["reason"],
            "near-plane-or-missing-ground"
        );
    }

    #[test]
    fn footprint_payload_and_complete_feature_ranges_are_required() {
        let (mut runtime, n, _) = footprint_setup(&[30, 60]);
        for field in ["mesh", "indices"] {
            let mut incomplete = n.clone();
            incomplete["overview"][0]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(validate_node(&serde_json::from_value(incomplete).unwrap()).is_err());
        }
        let mut underreserved = n.clone();
        underreserved["overview"][0]["gpuBytes"] = json!(1);
        assert!(validate_node(&serde_json::from_value(underreserved).unwrap()).is_err());
        let mut wrong_work = n.clone();
        wrong_work["overview"][0]["work"] = json!(2 * 36);
        assert!(validate_node(&serde_json::from_value(wrong_work).unwrap()).is_err());
        let (raw, bytes) = candidates(&mut runtime, 2, false);
        assert!(runtime.register_candidates_json(&raw, &bytes).is_err());
        let mut metadata: Value = serde_json::from_str(&raw).unwrap();
        for i in 0..2 {
            let meta = &mut metadata["buildings"][i];
            meta["terrainKeys"] = json!([]);
            meta["vertexRange"] = json!([i * 20, 20]);
            meta["indexRange"] = json!([if i == 0 { 0 } else { 29 }, if i == 0 { 30 } else { 60 }]);
            meta["fullWork"] = json!(if i == 0 { 30 } else { 60 });
            meta["roofWork"] = json!(6);
            meta["geometricErrorMeters"] = meta["renderHeight"].clone();
        }
        assert!(
            runtime
                .register_candidates_json(&metadata.to_string(), &bytes)
                .unwrap_err()
                .contains("per-building")
        );
    }

    #[test]
    fn dense_footprint_children_refine_ground_without_reserving_every_building_chunk() {
        let mut runtime = KoreaRuntime::with_limits(RuntimeLimits {
            cpu_bytes: 8 * MIB,
            ..RuntimeLimits::default()
        });
        let s = stub(7, 112, 50);
        let mut root: Value = serde_json::from_str(&manifest(vec![s.clone()])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime.register_manifest_json(&root.to_string()).unwrap();
        let parent = footprint_page(7, 112, 50, true, &[30]);
        runtime.register_node_json(&parent.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        for child in parent["children"].as_array().unwrap() {
            let (z, x, y) = parse_key(child["key"].as_str().unwrap()).unwrap();
            let mut n = footprint_page(z, x, y, false, &[30]);
            n["overview"][0]["cpuBytes"] = json!(6 * MIB);
            runtime.register_node_json(&n.to_string()).unwrap();
        }
        let v = view(s["bounds"].clone(), 8.5);
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        for child in parent["children"].as_array().unwrap() {
            let key = child["key"].as_str().unwrap();
            ready_node(&mut runtime, key);
        }
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"].as_array().unwrap().len(), 4);
        assert!(
            runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes
                <= runtime.limits.cpu_bytes
        );
        assert!(
            runtime
                .resources
                .values()
                .filter(|r| is_footprint_spec(&r.spec)
                    && r.state.reserved()
                    && r.spec.node.starts_with("8/"))
                .count()
                <= 1
        );
    }

    #[test]
    fn footprints_load_under_ground_the_work_limit_coarsened() {
        let setup = |work: u64| {
            let mut runtime = KoreaRuntime::with_limits(RuntimeLimits {
                submitted_work: work,
                ..RuntimeLimits::default()
            });
            let s = stub(7, 112, 50);
            let mut root: Value = serde_json::from_str(&manifest(vec![s.clone()])).unwrap();
            root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
            runtime.register_manifest_json(&root.to_string()).unwrap();
            let parent = footprint_page(7, 112, 50, true, &[]);
            runtime.register_node_json(&parent.to_string()).unwrap();
            ready_node(&mut runtime, "7/112/50");
            let mut children = Vec::new();
            for child in parent["children"].as_array().unwrap() {
                let key = child["key"].as_str().unwrap();
                let (z, x, y) = parse_key(key).unwrap();
                let page = footprint_page(z, x, y, false, &[30]);
                runtime.register_node_json(&page.to_string()).unwrap();
                ready_node(&mut runtime, key);
                children.push(format!("overview:{key}:0"));
            }
            (runtime, view(s["bounds"].clone(), 8.5), children)
        };
        // Four child grounds (work 6 each) fit; their footprints load.
        let (mut runtime, v, children) = setup(2_000_000);
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"].as_array().unwrap().len(), 4);
        let loading = |runtime: &KoreaRuntime| {
            children
                .iter()
                .filter(|key| runtime.resources[*key].state.reserved())
                .count()
        };
        assert_eq!(loading(&runtime), 4);
        // Only the parent ground fits. The same buildings stand on it, so the
        // same chunks load as with the finer ground.
        let (mut runtime, v, _) = setup(20);
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert_eq!(loading(&runtime), 4);
    }

    #[test]
    fn footprint_nodes_keep_covered_detail_and_drop_bare_nodes() {
        let set = |keys: &[&str]| {
            keys.iter()
                .map(|k| (*k).to_owned())
                .collect::<BTreeSet<_>>()
        };
        let lod = set(&["9/450/200", "9/451/200", "8/226/101", "9/460/210"]);
        // 8/225/100 covers both z9 nodes; 7/113/50 covers 8/226/101. The z9
        // node at 460/210 lost its ground (no ready ancestor) and stays out.
        let render = set(&["8/225/100", "7/113/50"]);
        assert_eq!(
            footprint_nodes(&lod, &render),
            set(&[
                "8/225/100",
                "7/113/50",
                "9/450/200",
                "9/451/200",
                "8/226/101"
            ])
        );
        assert_eq!(footprint_nodes(&render, &render), render);
    }

    #[test]
    fn supplemental_footprints_reuse_terrain_and_replace_only_matching_ids_at_detail_zoom() {
        const BASE: &str = "overview:7/112/50:0";
        const DETAIL: &str = "overview:13/7168/3200:0";
        const TERRAIN: &str = "terrain:7/112/50";
        let mut runtime = KoreaRuntime::new();
        let s = stub(7, 112, 50);
        let mut root: Value = serde_json::from_str(&manifest(vec![s.clone()])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime.register_manifest_json(&root.to_string()).unwrap();
        let mut node = footprint_page(7, 112, 50, false, &[30, 30]);
        let mut detail = footprint_page(7, 112, 50, false, &[30])["overview"][0].clone();
        detail["key"] = json!(DETAIL);
        detail["detailZoom"] = json!(14);
        node["overview"].as_array_mut().unwrap().push(detail);
        assert!(runtime.register_node_json(&node.to_string()).is_err());
        node["overview"][1]["detailZoom"] = json!(13);
        runtime.register_node_json(&node.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        ready_footprint(&mut runtime, BASE, &[30, 30]);

        let wide = view(s["bounds"].clone(), 12.99);
        let close = view(s["bounds"].clone(), 13.);
        let p = plan(&mut runtime, &wide);
        assert_eq!(p["renderResources"], json!([BASE, TERRAIN]));
        assert!(p["requests"].as_array().unwrap().is_empty());
        assert_eq!(runtime.resources[DETAIL].state, State::Dormant);
        let p = plan(&mut runtime, &close);
        assert_eq!(p["renderResources"], json!([BASE, TERRAIN]));
        assert_eq!(p["requests"][0]["key"], DETAIL);

        ready_footprint(&mut runtime, DETAIL, &[30]);
        runtime.toggle_selection("way/00000").unwrap();
        let p = plan(&mut runtime, &close);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert_eq!(p["renderResources"], json!([DETAIL, BASE, TERRAIN]));
        let a: Value =
            serde_json::from_str(&runtime.admit_overview_json(&close, 6.).unwrap()).unwrap();
        assert_eq!(a["count"], 2);
        assert_eq!(a["chunks"][0]["key"], DETAIL);
        assert_eq!(a["chunks"][0]["globalIds"], json!(["way/00000"]));
        assert_eq!(a["chunks"][0]["roofOnly"], json!([false]));
        assert_eq!(a["chunks"][1]["globalIds"], json!(["way/00001"]));

        let mut flat: Value = serde_json::from_str(&close).unwrap();
        flat["ground"] = json!(false);
        let p = plan(&mut runtime, &flat.to_string());
        assert_eq!(p["renderResources"], json!([DETAIL, BASE]));
        let p = plan(&mut runtime, &wide);
        assert_eq!(p["renderResources"], json!([BASE, TERRAIN]));
        let a: Value =
            serde_json::from_str(&runtime.admit_overview_json(&wide, 6.).unwrap()).unwrap();
        assert_eq!(
            a["chunks"][0]["globalIds"],
            json!(["way/00000", "way/00001"])
        );
    }

    #[test]
    fn evicted_duplicate_footprint_waits_until_its_finer_catalog_leaves() {
        const BASE: &str = "overview:7/112/50:0";
        const DETAIL: &str = "overview:13/7168/3200:0";
        let mut runtime = KoreaRuntime::new();
        let root = stub(7, 112, 50);
        let mut manifest: Value = serde_json::from_str(&manifest(vec![root.clone()])).unwrap();
        manifest["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime
            .register_manifest_json(&manifest.to_string())
            .unwrap();
        let mut node = footprint_page(7, 112, 50, false, &[30]);
        let mut detail = node["overview"][0].clone();
        detail["key"] = json!(DETAIL);
        detail["detailZoom"] = json!(13);
        node["overview"].as_array_mut().unwrap().push(detail);
        runtime.register_node_json(&node.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        ready_footprint(&mut runtime, BASE, &[30]);
        ready_footprint(&mut runtime, DETAIL, &[30]);

        let close = view(root["bounds"].clone(), 13.);
        let owned = runtime.usage();
        runtime.limits.cpu_bytes = owned.cpu_bytes;
        let full = plan(&mut runtime, &close);
        assert!(
            !full["evictions"].as_array().unwrap().contains(&json!(BASE)),
            "the known duplicate stays resident if the CPU budget has no proof space"
        );
        assert!(
            !full["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!(BASE))
        );
        assert_eq!(runtime.covered_footprint_bytes, 0);

        runtime.limits.cpu_bytes += 2 * 1024;
        let retiring = plan(&mut runtime, &close);
        assert!(
            retiring["evictions"]
                .as_array()
                .unwrap()
                .contains(&json!(BASE))
        );
        assert!(
            retiring["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!(DETAIL))
        );
        assert!(runtime.covered_footprint_bytes > 0);
        assert_eq!(
            runtime.usage().catalog_bytes,
            owned.catalog_bytes + runtime.covered_footprint_bytes
        );
        // The adapter unregisters the CPU owner before confirming eviction.
        runtime.unregister_candidates(BASE);
        runtime.evict_resource(BASE).unwrap();
        for _ in 0..4 {
            let stable = plan(&mut runtime, &close);
            assert!(stable["requests"].as_array().unwrap().is_empty());
            assert_eq!(runtime.resources[BASE].state, State::Dormant);
            assert!(
                stable["renderResources"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(DETAIL))
            );
        }

        let wide = view(root["bounds"].clone(), 12.99);
        let fallback = plan(&mut runtime, &wide);
        assert_eq!(fallback["requests"][0]["key"], BASE);
        assert_eq!(runtime.covered_footprint_bytes, 0);
        assert_eq!(runtime.usage().catalog_bytes, owned.catalog_bytes);
        assert!(
            runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes
                <= runtime.limits.cpu_bytes
        );
    }

    #[test]
    fn a_failed_footprint_chunk_does_not_block_the_terrain_branch() {
        let (mut runtime, _, v) = footprint_setup(&[30]);
        runtime
            .mark_resource_failed("overview:7/112/50:0", "test")
            .unwrap();
        assert!(!runtime.blocked.contains_key("7/112/50"));
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert!(
            !p["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("overview:7/112/50:0"))
        );
    }

    #[test]
    fn flat_refinement_survives_pruned_off_screen_siblings() {
        let mut runtime = KoreaRuntime::new();
        let root = stub(7, 112, 50);
        let mut m: Value = serde_json::from_str(&manifest(vec![root])).unwrap();
        m["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime.register_manifest_json(&m.to_string()).unwrap();
        let parent = footprint_page(7, 112, 50, true, &[30]);
        runtime.register_node_json(&parent.to_string()).unwrap();
        let pages: BTreeMap<String, Value> = parent["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|child| {
                let key = child["key"].as_str().unwrap();
                let (z, x, y) = parse_key(key).unwrap();
                (key.to_owned(), footprint_page(z, x, y, false, &[30]))
            })
            .collect();
        // Terrain off, looking at the north-west corner of child 8/224/100.
        let tile = 1. / 128.;
        let mut flat: Value = serde_json::from_str(&view(
            json!([112. * tile, 50. * tile, 112.125 * tile, 50.125 * tile]),
            8.5,
        ))
        .unwrap();
        flat["ground"] = json!(false);
        let flat = flat.to_string();
        for _ in 0..10 {
            let frame = plan(&mut runtime, &flat);
            if fulfill(&mut runtime, &frame, &pages) == 0 {
                break;
            }
        }
        assert_eq!(
            plan(&mut runtime, &flat)["renderNodes"],
            json!(["8/224/100"])
        );
        // Memory pressure already took the unseen siblings. The next
        // eviction prunes their dormant pages from the catalog.
        for key in ["overview:8/225/100:0", "overview:8/225/101:0"] {
            assert_eq!(runtime.resources[key].state, State::Dormant);
        }
        runtime.prune_dormant_catalog();
        assert!(!runtime.nodes.contains_key("8/225/101"));
        // The refined parent stays refined: the same view fetches no sibling
        // pages or chunks again.
        let frame = plan(&mut runtime, &flat);
        assert_eq!(frame["requests"], json!([]));
        assert_eq!(frame["renderNodes"], json!(["8/224/100"]));
    }

    #[test]
    fn terrain_failure_does_not_block_flat_building_refinement() {
        let mut runtime = KoreaRuntime::new();
        let root = stub(7, 112, 50);
        let mut manifest: Value = serde_json::from_str(&manifest(vec![root.clone()])).unwrap();
        manifest["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        runtime
            .register_manifest_json(&manifest.to_string())
            .unwrap();
        let parent = footprint_page(7, 112, 50, true, &[30]);
        runtime.register_node_json(&parent.to_string()).unwrap();
        let view = view(root["bounds"].clone(), 8.5);
        let terrain = "terrain:7/112/50";
        assert_eq!(plan(&mut runtime, &view)["requests"][0]["key"], terrain);
        runtime
            .mark_resource_failed(terrain, "missing tile")
            .unwrap();
        assert_eq!(plan(&mut runtime, &view)["renderNodes"], json!([]));

        let mut flat: Value = serde_json::from_str(&view).unwrap();
        flat["ground"] = json!(false);
        let flat = flat.to_string();
        let mut requested = BTreeSet::new();
        let child_pages = parent["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|child| {
                let key = child["key"].as_str().unwrap();
                let (z, x, y) = parse_key(key).unwrap();
                (key.to_owned(), footprint_page(z, x, y, false, &[30]))
            })
            .collect();
        for _ in 0..10 {
            let frame = plan(&mut runtime, &flat);
            assert_eq!(frame["blocked"], json!({}));
            assert_eq!(frame["baseWork"], 0);
            for request in frame["requests"].as_array().unwrap() {
                assert_ne!(request["kind"], "terrain");
                requested.insert(request["key"].as_str().unwrap().to_owned());
            }
            if fulfill(&mut runtime, &frame, &child_pages) == 0 {
                break;
            }
        }
        let frame = plan(&mut runtime, &flat);
        assert_eq!(frame["renderNodes"].as_array().unwrap().len(), 4);
        assert!(requested.iter().any(|key| key.starts_with("overview:8/")));
        assert_eq!(runtime.resources[terrain].state, State::Failed);
        assert!(runtime.refined_nodes.is_empty());
        assert_eq!(plan(&mut runtime, &view)["renderNodes"], json!([]));
    }

    #[test]
    fn canonical_lod_moves_to_a_finer_complete_chunk_without_duplicate_submission() {
        let (mut runtime, _, v) = footprint_setup(&[30]);
        let first: Value = serde_json::from_str(
            &runtime
                .admit_overview_json(&wall_error_view(&v, 0.6), 6.)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(first["chunks"][0]["roofOnly"], json!([true]));
        let child = stub(8, 224, 100);
        runtime
            .stubs
            .insert("8/224/100".into(), serde_json::from_value(child).unwrap());
        let n = footprint_page(8, 224, 100, false, &[30]);
        runtime.register_node_json(&n.to_string()).unwrap();
        let child_key = "overview:8/224/100:0";
        assert!(runtime.reserve_group(&[child_key.into()], "test-child"));
        let spec = runtime.resources[child_key].spec.clone();
        runtime
            .mark_resource_ready(child_key, spec.cpu as f64, spec.gpu as f64)
            .unwrap();
        let (metadata, packed) = candidates(&mut runtime, 1, false);
        let mut metadata: Value = serde_json::from_str(&metadata).unwrap();
        metadata["key"] = json!(child_key);
        metadata["origin"] = n["origin"].clone();
        let meta = &mut metadata["buildings"][0];
        meta["terrainKeys"] = json!([]);
        meta["vertexRange"] = json!([0, 20]);
        meta["indexRange"] = json!([0, 30]);
        meta["fullWork"] = json!(30);
        meta["roofWork"] = json!(6);
        meta["geometricErrorMeters"] = json!(10.);
        runtime
            .register_candidates_json(&metadata.to_string(), &packed)
            .unwrap();
        assert_eq!(
            runtime.candidates[child_key].candidates[0].previous_lod,
            Some(FootprintLod::Roof)
        );
        // The child terrain is deliberately not ready and zoom stays at z7.
        // Complete finer geometry survives on the active coarser terrain.
        let coarse = plan(&mut runtime, &v);
        assert_eq!(coarse["renderNodes"], json!(["7/112/50"]));
        assert!(
            coarse["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!(child_key))
        );
        assert!(
            !coarse["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("overview:7/112/50:0"))
        );
        let admitted: Value = serde_json::from_str(
            &runtime
                .admit_overview_json(&wall_error_view(&v, 1.), 6.)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(admitted["count"], 1);
        assert_eq!(admitted["chunks"].as_array().unwrap().len(), 1);
        assert_eq!(admitted["chunks"][0]["key"], child_key);
        assert_eq!(admitted["chunks"][0]["roofOnly"], json!([true]));
        assert_eq!(admitted["transitions"][0]["reason"], "hysteresis");
    }

    #[test]
    fn split_clip_terms_equal_the_full_row_product_bit_for_bit() {
        // The admission projects floor and roof from shared x/y terms; ranking
        // and LOD choices compare these values, so they must not change at all.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64 * 4. - 2.
        };
        for _ in 0..20_000 {
            let matrix: [f64; 16] = std::array::from_fn(|_| next() * 1e3);
            let position = [0.85 + next() * 1e-3, 1., 0.39 + next() * 1e-3, 1.];
            let z = next() * 300.;
            let full: [f64; 4] = std::array::from_fn(|row| {
                (0..4)
                    .map(|col| matrix[col * 4 + row] * [position[0], position[2], z, 1.][col])
                    .sum()
            });
            let split = clip_with_height(&matrix, clip_xy(&matrix, position[0], position[2]), z);
            for row in 0..4 {
                assert!(
                    full[row].to_bits() == split[row].to_bits() || full[row] == split[row],
                    "{full:?} {split:?}"
                );
            }
        }
    }

    #[test]
    fn footprint_diagnostics_are_bounded_without_losing_exact_admitted_work() {
        let costs = vec![30; 160];
        let (mut runtime, n, _) = footprint_setup(&costs);
        let bounds = n["bounds"].as_array().unwrap();
        let x = bounds[0].as_f64().unwrap();
        let y = bounds[1].as_f64().unwrap();
        let v = view(json!([x, y, x + 2. / 128., y + 2. / 128.]), 7.);
        let a: Value = serde_json::from_str(&runtime.admit_overview_json(&v, 6.).unwrap()).unwrap();
        assert_eq!(a["count"], 160);
        assert_eq!(
            a["transitions"].as_array().unwrap().len(),
            LOD_DIAGNOSTIC_LIMIT
        );
        assert_eq!(a["transitionCount"], 160);
        assert_eq!(a["submittedWork"], 6 + 128 * 6 + 32 * 30);
    }

    #[test]
    fn footprint_shared_workspace_is_reserved_once_within_the_owned_cpu_limit() {
        let mut root: Value = serde_json::from_str(&manifest(vec![stub(7, 112, 50)])).unwrap();
        root["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
        root["footprintWorkspaceBytes"] = json!(8 * MIB);
        let mut runtime = KoreaRuntime::new();
        runtime.register_manifest_json(&root.to_string()).unwrap();
        let initial = runtime.usage();
        // Scratch plus the one anchored mesh the browser holds at a time.
        let workspace = 8 * MIB + crate::footprint_codec::MAX_ANCHORED_CPU_BYTES as u64;
        assert_eq!(initial.workspace_bytes, workspace);
        assert_eq!(initial.cpu_bytes, initial.catalog_bytes + workspace);
        let n = footprint_page(7, 112, 50, false, &[30]);
        runtime.register_node_json(&n.to_string()).unwrap();
        assert_eq!(runtime.usage().workspace_bytes, workspace);
        let mut tight = KoreaRuntime::with_limits(RuntimeLimits {
            cpu_bytes: workspace,
            ..RuntimeLimits::default()
        });
        assert!(tight.register_manifest_json(&root.to_string()).is_err());
        assert_eq!(tight.usage().workspace_bytes, 0);
        root["buildingRepresentation"] = json!("");
        assert!(
            KoreaRuntime::new()
                .register_manifest_json(&root.to_string())
                .is_err()
        );
    }

    #[test]
    fn deterministic_8x8_quota_preserves_screen_coverage() {
        let (mut runtime, _, v) = setup(false, 128);
        ready_node(&mut runtime, "7/112/50");
        plan(&mut runtime, &v);
        let (json, bytes) = candidates(&mut runtime, 128, false);
        runtime.register_candidates_json(&json, &bytes).unwrap();
        runtime.limits.submitted_work = 6 + 64 * 36;
        let admitted: Value =
            serde_json::from_str(&runtime.admit_overview_json(&v, 6.).unwrap()).unwrap();
        assert_eq!(admitted["count"], 64);
        assert_eq!(admitted["submittedWork"], 6 + 64 * 36);
        let indices = admitted["chunks"][0]["indices"].as_array().unwrap();
        assert_eq!(indices.len(), 64);
        assert!(indices.iter().all(|i| i.as_u64().unwrap() % 2 == 1));
        assert_eq!(
            serde_json::from_str::<Value>(&runtime.admit_overview_json(&v, 6.).unwrap()).unwrap(),
            admitted
        );
        let quota_cells = indices
            .iter()
            .map(|i| i.as_u64().unwrap() / 2)
            .collect::<BTreeSet<_>>();
        assert_eq!(quota_cells.len(), 64);
    }

    #[test]
    fn detail_suppression_needs_every_piece_and_displayed_terrain() {
        let (mut runtime, _, _) = setup(false, 1);
        ready_node(&mut runtime, "7/112/50");
        let v = view(
            runtime.nodes["7/112/50"]
                .bounds
                .into_iter()
                .collect::<Vec<_>>()
                .into(),
            15.,
        );
        plan(&mut runtime, &v);
        let (json, bytes) = candidates(&mut runtime, 1, true);
        runtime.register_candidates_json(&json, &bytes).unwrap();
        let template = runtime.resources["terrain:7/112/50"].spec.clone();
        for piece in ["a", "b"] {
            let key = format!("detail:7/112/50:{piece}");
            let mut spec = template.clone();
            spec.key = key.clone();
            spec.kind = Kind::Detail;
            runtime.resources.insert(
                key,
                Resource {
                    spec,
                    state: State::Dormant,
                    used_at: 0,
                },
            );
        }
        let count = |r: &mut KoreaRuntime| {
            serde_json::from_str::<Value>(&r.admit_overview_json(&v, 6.).unwrap()).unwrap()["count"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(count(&mut runtime), 1);
        runtime
            .resources
            .get_mut("detail:7/112/50:a")
            .unwrap()
            .state = State::Ready;
        runtime.rendering.insert("detail:7/112/50:a".into());
        assert_eq!(count(&mut runtime), 1);
        runtime
            .resources
            .get_mut("detail:7/112/50:b")
            .unwrap()
            .state = State::Ready;
        runtime.rendering.insert("detail:7/112/50:b".into());
        assert_eq!(count(&mut runtime), 0);
        runtime.rendering.remove("terrain:7/112/50");
        assert_eq!(count(&mut runtime), 1);
    }

    #[test]
    fn selection_survives_eviction_failure_and_gpu_recovery() {
        let (mut runtime, _, v) = setup(false, 1);
        ready_node(&mut runtime, "7/112/50");
        plan(&mut runtime, &v);
        assert!(runtime.toggle_selection("way/123").unwrap());
        assert!(runtime.toggle_selection("way/456").unwrap());
        runtime.gpu_reset();
        assert_eq!(
            runtime.selection_json().unwrap(),
            "[\"way/123\",\"way/456\"]"
        );
        runtime.evict_resource("overview:7/112/50:0").unwrap();
        runtime
            .mark_resource_failed("terrain:7/112/50", "device loss")
            .unwrap();
        assert_eq!(
            runtime.selection_json().unwrap(),
            "[\"way/123\",\"way/456\"]"
        );
        assert!(!runtime.toggle_selection("way/123").unwrap());
        assert_eq!(runtime.selection_json().unwrap(), "[\"way/456\"]");
    }

    #[test]
    fn gpu_recovery_reuses_cpu_owners_without_fetch_or_transient_reservations() {
        let (mut runtime, _, v) = setup(false, 1);
        ready_node(&mut runtime, "7/112/50");
        plan(&mut runtime, &v);
        runtime.gpu_reset();
        let p = plan(&mut runtime, &v);
        assert!(p["requests"].as_array().unwrap().is_empty());
        assert_eq!(p["decodeReady"].as_array().unwrap().len(), 2);
        assert_eq!(runtime.usage().transient_bytes, 0);
        assert_eq!(runtime.usage().network, 0);
        for key in p["decodeReady"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            let spec = runtime.resources[key].spec.clone();
            runtime
                .mark_resource_ready(key, spec.cpu as f64, spec.gpu as f64)
                .unwrap();
        }
        assert_eq!(plan(&mut runtime, &v)["renderNodes"], json!(["7/112/50"]));
    }

    #[test]
    fn recovery_keeps_detail_cpu_until_terrain_restores_without_fetching_or_gpu_pinning_unused_cache()
     {
        let mut runtime = KoreaRuntime::new();
        let s = stub(7, 112, 50);
        let mut n = node(7, 112, 50, false, 1);
        add_details(&mut n);
        runtime
            .register_manifest_json(&manifest(vec![s.clone()]))
            .unwrap();
        runtime.register_node_json(&n.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        let v = view(s["bounds"].clone(), 15.);
        let first = plan(&mut runtime, &v);
        assert_eq!(first["requests"].as_array().unwrap().len(), 2);
        fulfill(&mut runtime, &first, &BTreeMap::new());
        let completed = plan(&mut runtime, &v);
        assert!(
            completed["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:a"))
        );
        runtime.toggle_selection("way/123").unwrap();

        let mut unused = runtime.resources["detail:7/112/50:a"].spec.clone();
        unused.key = "subway:unused".into();
        unused.kind = Kind::Subway;
        unused.node = "subway".into();
        unused.bounds = [0.1, 0.1, 0.2, 0.2];
        runtime.resources.insert(
            unused.key.clone(),
            Resource {
                spec: unused,
                state: State::Ready,
                used_at: 0,
            },
        );
        let owned_before = runtime.usage().cpu_bytes;
        runtime.limits.cpu_bytes = owned_before + 16;
        runtime.gpu_reset();
        assert_eq!(runtime.usage().cpu_bytes, owned_before);
        assert_eq!(runtime.usage().gpu_bytes, 0);
        assert_eq!(runtime.usage().reserved_gpu_bytes, 0);

        let restoring_surface = plan(&mut runtime, &v);
        assert!(restoring_surface["requests"].as_array().unwrap().is_empty());
        assert_eq!(
            restoring_surface["decodeReady"].as_array().unwrap().len(),
            2
        );
        assert!(
            restoring_surface["evictions"]
                .as_array()
                .unwrap()
                .contains(&json!("subway:unused"))
        );
        assert!(
            !restoring_surface["evictions"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:a"))
        );
        assert_eq!(
            runtime.resources["detail:7/112/50:a"].state,
            State::CachedCpu
        );
        assert_eq!(runtime.usage().reserved_cpu_bytes, 0);
        assert_eq!(runtime.usage().reserved_gpu_bytes, 108 + 56);
        runtime.evict_resource("subway:unused").unwrap();
        for step in 0..3 {
            let p = if step == 0 {
                restoring_surface.clone()
            } else {
                plan(&mut runtime, &v)
            };
            assert!(p["requests"].as_array().unwrap().is_empty());
            for key in p["decodeReady"].as_array().unwrap() {
                let key = key.as_str().unwrap();
                let spec = runtime.resources[key].spec.clone();
                runtime
                    .mark_resource_ready(key, spec.cpu as f64, spec.gpu as f64)
                    .unwrap();
            }
        }
        let final_plan = plan(&mut runtime, &v);
        assert!(
            final_plan["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:a"))
        );
        assert!(
            final_plan["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:b"))
        );
        assert_eq!(runtime.selection_json().unwrap(), "[\"way/123\"]");
        assert_eq!(runtime.usage().transient_bytes, 0);
    }

    #[test]
    fn national_to_city_refinement_settles_under_pressure_and_retains_atomic_siblings() {
        let mut runtime = KoreaRuntime::with_limits(RuntimeLimits {
            cpu_bytes: 110 * MIB,
            ..RuntimeLimits::default()
        });
        let roots = (48..52)
            .flat_map(|y| (108..116).map(move |x| stub(7, x, y)))
            .collect::<Vec<_>>();
        let leaf = (13, 112 * 64 + 13, 50 * 64 + 21);
        let mut pages = BTreeMap::new();
        let heavy = |mut n: Value| {
            n["terrain"]["cpuBytes"] = json!(MIB);
            n["terrain"]["gpuBytes"] = json!(MIB);
            n["overview"][0]["cpuBytes"] = json!(2 * MIB);
            n["overview"][0]["gpuBytes"] = json!(MIB);
            n
        };
        for root in &roots {
            let (z, x, y) = parse_key(root["key"].as_str().unwrap()).unwrap();
            let n = heavy(node(z, x, y, x == 112 && y == 50, 1));
            pages.insert(n["key"].as_str().unwrap().to_owned(), n);
        }
        for z in 8..=13 {
            let x = leaf.1 >> (13 - z);
            let y = leaf.2 >> (13 - z);
            for part in 0..4 {
                let cx = x / 2 * 2 + part % 2;
                let cy = y / 2 * 2 + part / 2;
                let mut n = heavy(node(z, cx, cy, z < 13 && cx == x && cy == y, 1));
                if z == 13 && cx == x && cy == y {
                    add_details(&mut n);
                }
                pages.insert(n["key"].as_str().unwrap().to_owned(), n);
            }
        }
        runtime
            .register_manifest_json(&manifest(roots.clone()))
            .unwrap();
        for root in &roots {
            let key = root["key"].as_str().unwrap();
            runtime.register_node_json(&pages[key].to_string()).unwrap();
            ready_node(&mut runtime, key);
        }
        let nation = view(
            json!([108. / 128., 48. / 128., 116. / 128., 52. / 128.]),
            7.,
        );
        assert_eq!(
            plan(&mut runtime, &nation)["renderNodes"]
                .as_array()
                .unwrap()
                .len(),
            32
        );
        let side = 1. / 8192.;
        let city = view(
            json!([
                (leaf.1 as f64 + 0.4) * side,
                (leaf.2 as f64 + 0.4) * side,
                (leaf.1 as f64 + 0.6) * side,
                (leaf.2 as f64 + 0.6) * side
            ]),
            15.5,
        );
        let leaf_key = format!("{}/{}/{}", leaf.0, leaf.1, leaf.2);
        let mut downloads = 0;
        let mut settled = false;
        for _ in 0..160 {
            let p = plan(&mut runtime, &city);
            assert!(p["baseWork"].as_u64().unwrap() <= runtime.limits.submitted_work);
            let usage = runtime.usage();
            assert!(usage.cpu_bytes + usage.reserved_cpu_bytes <= runtime.limits.cpu_bytes);
            assert!(usage.gpu_bytes + usage.reserved_gpu_bytes <= runtime.limits.gpu_bytes);
            let complete = p["renderNodes"] == json!([leaf_key])
                && p["renderResources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|key| key.as_str().unwrap().starts_with("detail:"))
                    .count()
                    == 2;
            downloads += fulfill(&mut runtime, &p, &pages);
            if complete && p["requests"].as_array().unwrap().is_empty() {
                settled = true;
                break;
            }
        }
        assert!(
            settled,
            "national-to-city streaming must converge to ready leaf coverage"
        );
        assert!(
            downloads < 100,
            "each hierarchy payload is downloaded at most once, not thousands of times"
        );
        let before = downloads;
        // Trigger LRU pressure at a stable camera. Off-screen sibling owners
        // are still atomic dependencies; completed parent overviews are not.
        runtime.limits.cpu_bytes = runtime.usage().cpu_bytes + MIB;
        for _ in 0..100 {
            let p = plan(&mut runtime, &city);
            assert_eq!(p["renderNodes"], json!([leaf_key]));
            downloads += fulfill(&mut runtime, &p, &pages);
        }
        assert_eq!(
            downloads, before,
            "pressure must not evict a completed sibling group and refetch it"
        );
        assert!(
            !runtime.resource_ready("overview:7/112/50:0"),
            "inactive ancestor overview is reclaimable"
        );
        assert!(
            runtime.resource_ready("terrain:7/112/50"),
            "small ancestor terrain remains available for bounded coarsening"
        );
    }

    #[test]
    fn a_child_group_evicts_only_needed_unused_cache_even_below_the_lru_watermark() {
        let (mut runtime, parent, _) = setup(true, 1);
        register_children(&mut runtime, &parent, 1);
        runtime
            .resources
            .get_mut("terrain:7/112/50")
            .unwrap()
            .spec
            .cpu = MIB;
        runtime
            .resources
            .get_mut("overview:7/112/50:0")
            .unwrap()
            .spec
            .cpu = 8 * MIB;
        ready_node(&mut runtime, "7/112/50");
        for child in parent["children"].as_array().unwrap() {
            let key = child["key"].as_str().unwrap();
            runtime
                .resources
                .get_mut(&format!("terrain:{key}"))
                .unwrap()
                .spec
                .cpu = MIB;
            runtime
                .resources
                .get_mut(&format!("overview:{key}:0"))
                .unwrap()
                .spec
                .cpu = 14 * MIB;
        }
        for n in 0..3 {
            let mut spec = runtime.resources["terrain:7/112/50"].spec.clone();
            spec.key = format!("subway:unused{n}");
            spec.kind = Kind::Subway;
            spec.node = "subway".into();
            spec.bounds = [0.1, 0.1, 0.2, 0.2];
            spec.cpu = 20 * MIB;
            spec.gpu = 0;
            runtime.resources.insert(
                spec.key.clone(),
                Resource {
                    spec,
                    state: State::Ready,
                    used_at: 0,
                },
            );
        }
        let side = 1. / 256.;
        let v = view(
            json!([
                (224.2) * side,
                (100.2) * side,
                (224.4) * side,
                (100.4) * side
            ]),
            8.5,
        );
        let p = plan(&mut runtime, &v);
        assert!(runtime.usage().cpu_bytes < runtime.limits.cpu_bytes * 3 / 4);
        assert_eq!(p["blocked"]["7/112/50"], "budget");
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert_eq!(
            p["evictions"],
            json!(["subway:unused0"]),
            "only the cache needed to fund the atomic group is evicted"
        );
        fulfill(&mut runtime, &p, &BTreeMap::new());
        let mut downloads = 0;
        for _ in 0..5 {
            let p = plan(&mut runtime, &v);
            let u = runtime.usage();
            assert!(u.cpu_bytes + u.reserved_cpu_bytes <= runtime.limits.cpu_bytes);
            downloads += fulfill(&mut runtime, &p, &BTreeMap::new());
        }
        assert_eq!(downloads, 8);
        assert_eq!(plan(&mut runtime, &v)["renderNodes"], json!(["8/224/100"]));
        for _ in 0..20 {
            let p = plan(&mut runtime, &v);
            assert!(p["requests"].as_array().unwrap().is_empty());
            assert_eq!(p["renderNodes"], json!(["8/224/100"]));
        }
    }

    #[test]
    fn decoded_candidates_consume_their_cpu_reservation_and_measured_owner_still_obeys_the_cap() {
        let (mut runtime, _, v) = setup(false, 128);
        runtime.reserve_group(&["terrain:7/112/50".into()], "7/112/50");
        runtime
            .mark_resource_ready("terrain:7/112/50", 128., 108.)
            .unwrap();
        runtime
            .resources
            .get_mut("overview:7/112/50:0")
            .unwrap()
            .spec
            .cpu = 200_000;
        let p = plan(&mut runtime, &v);
        assert_eq!(p["requests"].as_array().unwrap().len(), 1);
        runtime.mark_downloaded("overview:7/112/50:0").unwrap();
        assert!(runtime.begin_decode("overview:7/112/50:0").unwrap());
        let before = runtime.usage();
        let peak = before.cpu_bytes + before.reserved_cpu_bytes;
        runtime.limits.cpu_bytes = peak;
        let (json, bytes) = candidates(&mut runtime, 128, false);
        runtime.register_candidates_json(&json, &bytes).unwrap();
        let with_candidates = runtime.usage();
        assert!(with_candidates.candidate_bytes > 0);
        assert_eq!(
            with_candidates.cpu_bytes + with_candidates.reserved_cpu_bytes,
            peak,
            "retained candidates consume reserved resource bytes, not another CPU allocation quota"
        );
        assert_eq!(
            before.reserved_cpu_bytes - with_candidates.reserved_cpu_bytes,
            with_candidates.candidate_bytes
        );
        runtime.register_candidates_json(&json, &bytes).unwrap();
        assert_eq!(
            runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes,
            peak
        );
        let actual_owner = 200_000 - runtime.usage().candidate_bytes;
        assert!(
            runtime
                .mark_resource_ready("overview:7/112/50:0", (actual_owner + 1) as f64, 128. * 56.)
                .is_err()
        );
        runtime
            .mark_resource_ready("overview:7/112/50:0", actual_owner as f64, 128. * 56.)
            .unwrap();
        assert_eq!(runtime.usage().cpu_bytes, peak);
        assert_eq!(runtime.usage().reserved_cpu_bytes, 0);
    }

    #[test]
    fn decoded_ground_consumes_reserved_cpu_while_ready_ground_is_charged_separately() {
        let (mut runtime, _, v) = setup(false, 0);
        runtime
            .resources
            .get_mut("terrain:7/112/50")
            .unwrap()
            .spec
            .cpu = 200_000;
        let p = plan(&mut runtime, &v);
        assert_eq!(p["requests"].as_array().unwrap().len(), 1);
        runtime.mark_downloaded("terrain:7/112/50").unwrap();
        assert!(runtime.begin_decode("terrain:7/112/50").unwrap());
        let before = runtime.usage();
        let peak = before.cpu_bytes + before.reserved_cpu_bytes;
        runtime.limits.cpu_bytes = peak;
        let origin = runtime.nodes["7/112/50"].origin;
        let bounds = runtime.nodes["7/112/50"].bounds;
        runtime
            .register_ground(
                "terrain:7/112/50",
                &origin,
                &bounds,
                vec![1e-6; 129 * 129],
                vec![1; 129 * 129],
            )
            .unwrap();
        assert_eq!(
            runtime.usage().cpu_bytes + runtime.usage().reserved_cpu_bytes,
            peak
        );
        let ground = runtime.usage().ground_bytes;
        runtime
            .mark_resource_ready("terrain:7/112/50", (200_000 - ground) as f64, 108.)
            .unwrap();
        assert_eq!(runtime.usage().cpu_bytes, peak);
        runtime.rendering.clear();
        runtime.evict_resource("terrain:7/112/50").unwrap();
        assert_eq!(runtime.usage().ground_bytes, 0);
    }

    #[test]
    fn existing_manifest_terrain_reserves_the_browser_grid_before_decode() {
        let sample_count = 129 * 129;
        let grid_bytes = sample_count * 5;
        let vertices = 494_620;
        let indices = 405_504;
        let mesh_bytes = vertices + indices;
        let terrain_key = "terrain:7/112/50";
        let s = stub(7, 112, 50);
        let v = view(s["bounds"].clone(), 7.);
        for footprint in [false, true] {
            let mut runtime = KoreaRuntime::new();
            let mut m: Value = serde_json::from_str(&manifest(vec![s.clone()])).unwrap();
            let mut n = node(7, 112, 50, false, 0);
            if footprint {
                m["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
                n["buildingRepresentation"] = json!(FOOTPRINT_REPRESENTATION);
            }
            let old_cpu = mesh_bytes
                + grid_bytes * (1 + u64::from(footprint))
                + if footprint { 512 } else { 0 };
            n["terrain"] = json!({
                "key": terrain_key, "vertices": payload_value("/vertices", vertices),
                "indices": payload_value("/indices", indices),
                "ground": payload_value("/ground", sample_count * 4),
                "validity": payload_value("/validity", sample_count),
                "cpuBytes": old_cpu, "gpuBytes": mesh_bytes,
                "transientBytes": (mesh_bytes + grid_bytes) * 4, "work": indices / 4
            });
            runtime.register_manifest_json(&m.to_string()).unwrap();
            runtime.register_node_json(&n.to_string()).unwrap();
            let p = plan(&mut runtime, &v);
            let reservation = p["requests"][0]["cpuBytes"].as_u64().unwrap();
            assert!(reservation >= old_cpu + grid_bytes);
            let usage = runtime.usage();
            runtime.limits.cpu_bytes = usage.cpu_bytes + usage.reserved_cpu_bytes;
            runtime.mark_downloaded(terrain_key).unwrap();
            assert!(runtime.begin_decode(terrain_key).unwrap());
            if footprint {
                let origin = runtime.nodes["7/112/50"].origin;
                let bounds = runtime.nodes["7/112/50"].bounds;
                runtime
                    .register_ground(
                        terrain_key,
                        &origin,
                        &bounds,
                        vec![1e-6; sample_count as usize],
                        vec![1; sample_count as usize],
                    )
                    .unwrap();
            }
            let browser_and_atlas = mesh_bytes + grid_bytes * 2 + 480;
            runtime
                .mark_resource_ready(terrain_key, browser_and_atlas as f64, mesh_bytes as f64)
                .unwrap();
            assert_eq!(runtime.usage().reserved_cpu_bytes, 0);
            assert!(runtime.usage().cpu_bytes <= runtime.limits.cpu_bytes);
        }
    }

    #[test]
    fn fixed_zoom_orbit_retains_complete_detail_shape_and_threshold_hysteresis() {
        let mut runtime = KoreaRuntime::new();
        let s = stub(7, 112, 50);
        let mut n = node(7, 112, 50, false, 1);
        add_details(&mut n);
        runtime
            .register_manifest_json(&manifest(vec![s.clone()]))
            .unwrap();
        runtime.register_node_json(&n.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        let v = view(s["bounds"].clone(), 15.);
        let initial = plan(&mut runtime, &v);
        fulfill(&mut runtime, &initial, &BTreeMap::new());
        plan(&mut runtime, &v);
        runtime.limits.cpu_bytes = runtime.usage().cpu_bytes + 16;
        let (json, bytes) = candidates(&mut runtime, 1, true);
        // Candidate registration is additional owned memory, so reserve room
        // before applying the LRU pressure used for the orbit itself.
        runtime.limits.cpu_bytes = 128 * MIB;
        runtime.register_candidates_json(&json, &bytes).unwrap();
        runtime.limits.cpu_bytes = runtime.usage().cpu_bytes + 16;
        for shift in [-0.02, 0.01, 0.04, -0.01] {
            let mut rotated: Value = serde_json::from_str(&v).unwrap();
            let side = 1. / 128.;
            rotated["bounds"] = json!([
                112. / 128. + side * shift,
                50. / 128.,
                113. / 128. + side * shift,
                51. / 128.
            ]);
            rotated["matrix"][8] = json!(shift * 2.);
            let rotated = rotated.to_string();
            let p = plan(&mut runtime, &rotated);
            assert!(p["requests"].as_array().unwrap().is_empty());
            assert!(p["evictions"].as_array().unwrap().is_empty());
            assert!(
                p["renderResources"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("detail:7/112/50:a"))
            );
            let admission: Value = serde_json::from_str(
                &runtime
                    .admit_overview_json(&rotated, p["baseWork"].as_u64().unwrap() as f64)
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                admission["count"], 0,
                "a fully rendered detail remains a mesh during camera rotation"
            );
        }
        let mut zoom: Value = serde_json::from_str(&v).unwrap();
        zoom["zoom"] = json!(14.2);
        assert!(
            plan(&mut runtime, &zoom.to_string())["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:a"))
        );
        zoom["zoom"] = json!(14.0);
        assert!(
            !plan(&mut runtime, &zoom.to_string())["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:a"))
        );
        assert_eq!(runtime.update_lod_target(12.95), 13);
        assert_eq!(runtime.update_lod_target(12.80), 12);
        assert_eq!(runtime.update_lod_target(13.05), 12);
        assert_eq!(runtime.update_lod_target(13.20), 13);
    }

    #[test]
    fn new_detail_budget_prioritizes_the_camera_center_and_installed_meshes_survive_a_priority_change()
     {
        let mut runtime = KoreaRuntime::new();
        let s = stub(7, 112, 50);
        let mut n = node(7, 112, 50, false, 1);
        add_details(&mut n);
        let side = 1. / 128.;
        let west = 112. / 128.;
        let north = 50. / 128.;
        n["details"][0]["bounds"] = json!([
            west + side * 0.05,
            north + side * 0.05,
            west + side * 0.15,
            north + side * 0.15
        ]);
        n["details"][1]["bounds"] = json!([
            west + side * 0.45,
            north + side * 0.45,
            west + side * 0.55,
            north + side * 0.55
        ]);
        runtime
            .register_manifest_json(&manifest(vec![s.clone()]))
            .unwrap();
        runtime.register_node_json(&n.to_string()).unwrap();
        ready_node(&mut runtime, "7/112/50");
        runtime.limits.gpu_bytes = runtime.usage().gpu_bytes + 84;
        let v = view(s["bounds"].clone(), 15.);
        let p = plan(&mut runtime, &v);
        assert_eq!(p["requests"].as_array().unwrap().len(), 1);
        assert_eq!(
            p["requests"][0]["key"], "detail:7/112/50:b",
            "a center chunk is admitted before the lexicographically earlier distant chunk"
        );
        fulfill(&mut runtime, &p, &BTreeMap::new());
        let mut rotated: Value = serde_json::from_str(&v).unwrap();
        rotated["matrix"][12] = json!(rotated["matrix"][12].as_f64().unwrap() + 0.8);
        rotated["matrix"][13] = json!(rotated["matrix"][13].as_f64().unwrap() - 0.8);
        let p = plan(&mut runtime, &rotated.to_string());
        assert!(p["requests"].as_array().unwrap().is_empty());
        assert!(
            p["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("detail:7/112/50:b"))
        );
        assert!(p["evictions"].as_array().unwrap().is_empty());
    }

    #[test]
    fn selected_complete_piece_group_survives_extra_terrain_work_and_camera_reordering() {
        let mut runtime = KoreaRuntime::new();
        let a = stub(7, 112, 50);
        let b = stub(7, 114, 50);
        let mut n = node(7, 112, 50, false, 1);
        add_details(&mut n);
        let mut pieces = n["details"].as_array().unwrap().clone();
        for key in ["c", "d"] {
            let mut piece = pieces[0].clone();
            piece["key"] = json!(format!("detail:7/112/50:{key}"));
            pieces.push(piece);
        }
        n["details"] = json!(pieces);
        runtime
            .register_manifest_json(&manifest(vec![a.clone(), b.clone()]))
            .unwrap();
        runtime.register_node_json(&n.to_string()).unwrap();
        runtime
            .register_node_json(&node(7, 114, 50, false, 0).to_string())
            .unwrap();
        ready_node(&mut runtime, "7/112/50");
        ready_node(&mut runtime, "7/114/50");
        runtime.limits.submitted_work = 21;
        let v = view(a["bounds"].clone(), 15.);
        let p = plan(&mut runtime, &v);
        fulfill(&mut runtime, &p, &BTreeMap::new());
        assert_eq!(plan(&mut runtime, &v)["baseWork"], 18);
        let (metadata, bytes) = candidates(&mut runtime, 1, true);
        let mut metadata: Value = serde_json::from_str(&metadata).unwrap();
        metadata["buildings"][0]["detailPieceKeys"] =
            json!(["detail:7/112/50:c", "detail:7/112/50:d"]);
        runtime
            .register_candidates_json(&metadata.to_string(), &bytes)
            .unwrap();
        runtime.toggle_selection("way/00000").unwrap();

        let expanded = view(
            json!([
                a["bounds"][0],
                a["bounds"][1],
                b["bounds"][2],
                b["bounds"][3]
            ]),
            15.,
        );
        let p = plan(&mut runtime, &expanded);
        assert_eq!(p["baseWork"], 21);
        let rendering = p["renderResources"].as_array().unwrap();
        for key in ["c", "d"] {
            assert!(rendering.contains(&json!(format!("detail:7/112/50:{key}"))));
        }
        assert!(
            runtime.detail_complete(&runtime.candidates["overview:7/112/50:0"].candidates[0].meta)
        );
        assert!(!rendering.contains(&json!("detail:7/112/50:b")));

        let mut rotated: Value = serde_json::from_str(&expanded).unwrap();
        rotated["matrix"][12] = json!(rotated["matrix"][12].as_f64().unwrap() + 0.7);
        rotated["matrix"][13] = json!(rotated["matrix"][13].as_f64().unwrap() - 0.4);
        let next = plan(&mut runtime, &rotated.to_string());
        assert_eq!(next["renderResources"], p["renderResources"]);
        assert!(next["requests"].as_array().unwrap().is_empty());
        assert!(next["baseWork"].as_u64().unwrap() <= runtime.limits.submitted_work);
    }

    #[test]
    fn widened_view_restores_evicted_sibling_without_replacing_completed_nearby_coverage() {
        let (mut runtime, parent, wide) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        for child in parent["children"].as_array().unwrap() {
            ready_node(&mut runtime, child["key"].as_str().unwrap());
        }
        assert_eq!(
            plan(&mut runtime, &wide)["renderNodes"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        let near = &parent["children"][0];
        let far = parent["children"][3]["key"].as_str().unwrap();
        let bounds: [f64; 4] = serde_json::from_value(near["bounds"].clone()).unwrap();
        let dx = (bounds[2] - bounds[0]) * 0.3;
        let dy = (bounds[3] - bounds[1]) * 0.3;
        let narrow = view(
            json!([
                bounds[0] + dx,
                bounds[1] + dy,
                bounds[2] - dx,
                bounds[3] - dy
            ]),
            8.,
        );
        let p = plan(&mut runtime, &narrow);
        assert_eq!(p["renderNodes"], json!([near["key"]]));
        runtime
            .evict_resource(&format!("overview:{far}:0"))
            .unwrap();
        let p = plan(&mut runtime, &wide);
        let nodes = p["renderNodes"].as_array().unwrap();
        assert!(nodes.contains(&near["key"]));
        assert!(
            nodes.contains(&json!(far)),
            "the returning sibling retains its own ready terrain"
        );
        assert!(!nodes.contains(&json!("7/112/50")));
        assert!(
            p["requests"]
                .as_array()
                .unwrap()
                .iter()
                .any(|request| request["key"] == format!("overview:{far}:0"))
        );
    }

    #[test]
    fn ground_sampler_matches_sw_ne_triangles_and_leaves_nodata_missing() {
        let (mut runtime, _, v) = setup(false, 0);
        ready_node(&mut runtime, "7/112/50");
        plan(&mut runtime, &v);
        let origin = runtime.nodes["7/112/50"].origin;
        let bounds = runtime.nodes["7/112/50"].bounds;
        let mut values = vec![0.; 129 * 129];
        values[0] = 1e-6;
        values[1] = 3e-6;
        values[129] = 5e-6;
        values[130] = 9e-6;
        let valid = vec![1; values.len()];
        runtime
            .register_ground("terrain:7/112/50", &origin, &bounds, values, valid)
            .unwrap();
        let sample = |r: &KoreaRuntime, fx: f64, fz: f64| {
            let p = lng_lat_from_mercator(
                origin[0] + (bounds[2] - bounds[0]) * fx / 128.,
                origin[2] + (bounds[3] - bounds[1]) * fz / 128.,
            )
            .unwrap();
            serde_json::from_str::<Value>(&r.sample_ground_json(p[0], p[1]).unwrap()).unwrap()
        };
        let northwest = sample(&runtime, 0.25, 0.25);
        assert!((northwest["mercatorHeight"].as_f64().unwrap() - 2.5e-6).abs() < 1e-12);
        let southeast = sample(&runtime, 0.75, 0.75);
        assert!((southeast["mercatorHeight"].as_f64().unwrap() - 6.5e-6).abs() < 1e-12);
        runtime
            .grounds
            .get_mut("terrain:7/112/50")
            .unwrap()
            .validity[130] = 0;
        assert!(sample(&runtime, 0.75, 0.75).is_null());
        assert!(!sample(&runtime, 0.25, 0.25).is_null());
        runtime.rendering.clear();
        assert!(sample(&runtime, 0.25, 0.25).is_null());
    }

    #[test]
    fn coordinate_roundtrips_cover_national_latitudes_and_islands() {
        for (lon, lat) in [
            (126.978, 37.5665),
            (129.0756, 35.1796),
            (126.5312, 33.4996),
            (131.867, 37.241),
            (124.67, 37.96),
        ] {
            let p = mercator_from_lng_lat(lon, lat).unwrap();
            let q = lng_lat_from_mercator(p[0], p[1]).unwrap();
            assert!((q[0] - lon).abs() < 1e-11 && (q[1] - lat).abs() < 1e-11);
        }
        assert!(mercator_from_lng_lat(127., 89.).is_err());
        assert!(lng_lat_from_mercator(f64::NAN, 0.5).is_err());
    }

    #[test]
    fn neighbors_are_coarsened_until_lod_difference_is_one() {
        let mut runtime = KoreaRuntime::new();
        runtime
            .register_manifest_json(&manifest(vec![stub(7, 112, 50), stub(7, 113, 50)]))
            .unwrap();
        runtime
            .register_node_json(&node(7, 112, 50, true, 0).to_string())
            .unwrap();
        runtime
            .register_node_json(&node(7, 113, 50, false, 0).to_string())
            .unwrap();
        ready_node(&mut runtime, "7/112/50");
        ready_node(&mut runtime, "7/113/50");
        let middle = node(8, 225, 100, true, 0);
        runtime.register_node_json(&middle.to_string()).unwrap();
        ready_node(&mut runtime, "8/225/100");
        register_children(&mut runtime, &middle, 0);
        ready_node(&mut runtime, "9/451/200");
        let mut render = BTreeSet::from(["9/451/200".into(), "7/113/50".into()]);
        runtime.balance_neighbors(&mut render);
        assert_eq!(
            render,
            BTreeSet::from(["8/225/100".into(), "7/113/50".into()])
        );
    }

    /// Root 7/112/50, its four z8 children with z9 children each, and the
    /// z10 children of 9/450/200. Only the listed nodes get a ready surface.
    fn terrain_share_runtime(ready: &[&str]) -> (KoreaRuntime, View) {
        terrain_share_tree(ready, &[(9, 450, 200)])
    }
    /// The same tree with z10 children under each of the `split` z9 nodes.
    fn terrain_share_tree(ready: &[&str], split: &[(u32, u32, u32)]) -> (KoreaRuntime, View) {
        let (mut runtime, root, v) = setup(true, 0);
        for child in root["children"].as_array().unwrap() {
            let (z, x, y) = parse_key(child["key"].as_str().unwrap()).unwrap();
            let page = node(z, x, y, true, 0);
            runtime.register_node_json(&page.to_string()).unwrap();
            for grandchild in page["children"].as_array().unwrap() {
                let (z, x, y) = parse_key(grandchild["key"].as_str().unwrap()).unwrap();
                let split = split.contains(&(z, x, y));
                let page = node(z, x, y, split, 0);
                runtime.register_node_json(&page.to_string()).unwrap();
                if split {
                    register_children(&mut runtime, &page, 0);
                }
            }
        }
        for key in ready {
            ready_node(&mut runtime, key);
        }
        (runtime, parse_view(&v).unwrap())
    }
    fn keys(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn buildings_get_terrain_work_down_to_half_the_budget_and_none_without_demand() {
        let z8 = ["8/224/100", "8/225/100", "8/224/101", "8/225/101"];
        let mut ready = vec!["7/112/50"];
        ready.extend(z8);
        let (mut runtime, view) = terrain_share_runtime(&ready);
        runtime.limits.submitted_work = 30;
        // Four children cost 24 of 30. Nothing to draw (or buildings off):
        // the ground keeps its finest ready level.
        let mut render = keys(&z8);
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 0, 0, &view);
        assert_eq!(render, keys(&z8));
        // A few buildings fit beside the ground: unchanged as well.
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 0, 6, &view);
        assert_eq!(render, keys(&z8));
        // A dense city: ground may give way, but only down to half (15),
        // and only to a ready parent that covers the same area.
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 0, 1_000, &view);
        assert_eq!(render, keys(&["7/112/50"]));
        // Other layers come off the budget first: 24 left, so 12 of
        // building demand already makes the ground give way.
        let mut render = keys(&z8);
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 6, 0, &view);
        assert_eq!(render, keys(&z8));
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 6, 12, &view);
        assert_eq!(render, keys(&["7/112/50"]));
    }

    #[test]
    fn terrain_gives_way_farthest_first_on_a_pitched_camera() {
        let z8 = ["8/224/100", "8/225/100", "8/224/101", "8/225/101"];
        let z9 = z8
            .iter()
            .flat_map(|k| {
                let (z, x, y) = parse_key(k).unwrap();
                (0..4).map(move |n| format!("{}/{}/{}", z + 1, x * 2 + n % 2, y * 2 + n / 2))
            })
            .collect::<Vec<_>>();
        let mut ready = z8.to_vec();
        ready.extend(z9.iter().map(String::as_str));
        ready.extend(["10/900/400", "10/901/400", "10/900/401", "10/901/401"]);
        let (mut runtime, mut view) = terrain_share_runtime(&ready);
        // Smaller y (north) is farther: w = 1 + 100 * (south edge - y).
        let south = 51. / 128.;
        view.matrix[7] = -100.;
        view.matrix[15] = 1. + 100. * south;
        runtime.limits.submitted_work = 160;
        let mut render = z9.iter().cloned().collect::<BTreeSet<_>>();
        // 16 x 6 = 96 over the 80 floor: one northern group gives way.
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 0, 1_000, &view);
        assert_eq!(render.len(), 13);
        let coarse = render
            .iter()
            .filter(|k| k.starts_with("8/"))
            .collect::<Vec<_>>();
        assert_eq!(coarse.len(), 1);
        assert!(coarse[0].ends_with("/100"), "{coarse:?}");
        assert!(
            z9.iter()
                .filter(|k| k.ends_with("/202") || k.ends_with("/203"))
                .all(|k| render.contains(k))
        );
    }

    #[test]
    fn a_step_that_spreads_past_its_parent_under_the_target_keeps_the_nearest_detail() {
        // West: a z9 group under 8/224/100. Beside it two z10 groups, under
        // 9/450/200 (north) and 9/450/201 (south, nearest the camera).
        let west = ["9/448/200", "9/449/200", "9/448/201", "9/449/201"];
        let north = ["10/900/400", "10/901/400", "10/900/401", "10/901/401"];
        let south = ["10/900/402", "10/901/402", "10/900/403", "10/901/403"];
        let east = ["9/451/200", "9/451/201"];
        let mut ready = vec!["8/224/100", "9/450/200", "9/450/201"];
        ready.extend(west);
        ready.extend(north);
        ready.extend(south);
        ready.extend(east);
        let (mut runtime, mut view) = terrain_share_tree(&ready, &[(9, 450, 200), (9, 450, 201)]);
        // Farther west and north: w = 1 + 200 (east - x) + 100 (south - y).
        let (east_edge, south_edge) = (226. / 256., 101. / 256.);
        view.matrix[3] = -200.;
        view.matrix[7] = -100.;
        view.matrix[15] = 1. + 200. * east_edge + 100. * south_edge;
        runtime.limits.submitted_work = 200;
        let before = keys(&[&west[..], &north[..], &south[..], &east[..]].concat());
        // 14 nodes (84) over the 70 target. The farthest choice, 8/224/100,
        // sits beside both z10 groups: rebalancing pulls them up as well,
        // the nearest ground included, and leaves 30 in one step.
        let mut naive = before.clone();
        naive.retain(|key| !is_descendant(key, "8/224/100"));
        naive.insert("8/224/100".into());
        runtime.balance_neighbors(&mut naive);
        assert_eq!(
            naive,
            keys(&[
                "8/224/100",
                "9/450/200",
                "9/450/201",
                "9/451/200",
                "9/451/201"
            ])
        );
        // One farther group gives way instead: 66, just under the target.
        let mut render = before.clone();
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 60, 1_000, &view);
        let expected = keys(&[&west[..], &["9/450/200"], &south[..], &east[..]].concat());
        assert_eq!(render, expected);
        // Without building demand the ground is left alone.
        let mut render = before.clone();
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 60, 0, &view);
        assert_eq!(render, before);
        // An ordinary farthest step is kept even when another would keep
        // more ground: 36 over the 30 target, the west group gives way to
        // 8/224/100 (18) rather than the nearer pair to 8/225/100 (30).
        ready_node(&mut runtime, "8/225/100");
        let pair = ["9/450/200", "9/451/200"];
        let before = keys(&[&west[..], &pair[..]].concat());
        let mut render = before.clone();
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 140, 1_000, &view);
        assert_eq!(render, keys(&[&["8/224/100"][..], &pair[..]].concat()));
    }

    #[test]
    fn terrain_share_never_omits_a_neighbor_whose_parents_are_not_ready() {
        // 8/224/100 has a ready surface; 9/450/200, 8/225/100 and the root do
        // not. Coarsening 8/224/100 would put a z8 node beside the z10
        // children of 9/450/200, and rebalancing could only omit them.
        let west = ["9/448/200", "9/449/200", "9/448/201", "9/449/201"];
        let east = ["10/900/400", "10/901/400", "10/900/401", "10/901/401"];
        let rest = [
            "9/451/200",
            "9/450/201",
            "9/451/201",
            "8/224/101",
            "8/225/101",
        ];
        let mut ready = vec!["8/224/100"];
        ready.extend(west);
        ready.extend(east);
        ready.extend(rest);
        let (mut runtime, view) = terrain_share_runtime(&ready);
        runtime.limits.submitted_work = 200;
        let before = keys(&[&west[..], &east[..], &rest[..]].concat());
        // The old behavior: rebalancing after that coarsening drops ground.
        let mut naive = before.clone();
        naive.retain(|key| !is_descendant(key, "8/224/100"));
        naive.insert("8/224/100".into());
        runtime.balance_neighbors(&mut naive);
        assert!(!covers_all(&naive, &before));
        // 13 nodes (78) over the 30 target, but every choice would leave a hole.
        let mut render = before.clone();
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 140, 1_000, &view);
        assert_eq!(render, before);
        // Once 9/450/200 is ready, the east side can rebalance onto it.
        ready_node(&mut runtime, "9/450/200");
        runtime.share_terrain_work(&mut render, &mut BTreeSet::new(), 140, 1_000, &view);
        assert!(covers_all(&render, &before));
        assert!(
            render.contains("8/224/100") && render.contains("9/450/200"),
            "{render:?}"
        );
    }

    #[test]
    fn a_released_parent_surface_is_requested_again_before_the_ground_gives_way() {
        // After a closer look, the four z8 children are drawn and the parent
        // surface has been released (never loaded here).
        let z8 = ["8/224/100", "8/225/100", "8/224/101", "8/225/101"];
        let (mut runtime, view) = terrain_share_runtime(&z8);
        runtime.limits.submitted_work = 30;
        let surface = runtime.nodes["7/112/50"]
            .terrain
            .as_ref()
            .unwrap()
            .key
            .clone();
        assert_eq!(runtime.resources[&surface].state, State::Dormant);
        // Without building demand nothing is requested.
        let (mut render, mut wanted) = (keys(&z8), BTreeSet::new());
        runtime.share_terrain_work(&mut render, &mut wanted, 0, 0, &view);
        assert!(wanted.is_empty());
        // A dense city: the ground keeps its children (no hole) and asks for
        // the parent surface instead of starving the buildings for good.
        runtime.share_terrain_work(&mut render, &mut wanted, 0, 1_000, &view);
        assert_eq!(render, keys(&z8));
        assert_eq!(wanted, keys(&[&surface]));
        assert_eq!(runtime.resources[&surface].state, State::Reserved);
        // Once it arrives, the ground gives way on the next plan.
        ready_node(&mut runtime, "7/112/50");
        let mut wanted = BTreeSet::new();
        runtime.share_terrain_work(&mut render, &mut wanted, 0, 1_000, &view);
        assert_eq!(render, keys(&["7/112/50"]));
        assert!(wanted.is_empty());
    }

    #[test]
    fn terrain_work_uses_parent_coverage_when_four_children_exceed_budget() {
        let (mut runtime, parent, v) = setup(true, 0);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 0);
        for child in parent["children"].as_array().unwrap() {
            ready_node(&mut runtime, child["key"].as_str().unwrap());
        }
        runtime.limits.submitted_work = 12;
        let p = plan(&mut runtime, &v);
        assert_eq!(p["renderNodes"], json!(["7/112/50"]));
        assert_eq!(p["baseWork"], 6);
        runtime.limits.submitted_work = 3;
        let p = plan(&mut runtime, &v);
        assert!(p["renderNodes"].as_array().unwrap().is_empty());
        assert_eq!(p["baseWork"], 0);
    }

    #[test]
    fn small_fixed_zoom_pan_holds_the_terrain_planning_window() {
        let (mut runtime, parent, _) = setup(true, 0);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 0);
        for child in parent["children"].as_array().unwrap() {
            ready_node(&mut runtime, child["key"].as_str().unwrap());
        }

        let v = |west: f64| {
            view(
                json!([west / 256., 100.3 / 256., (west + 0.2) / 256., 100.5 / 256.]),
                8.5,
            )
        };
        let first = plan(&mut runtime, &v(224.74));
        assert_eq!(first["renderNodes"], json!(["8/224/100"]));
        let moved = plan(&mut runtime, &v(224.77));
        assert_eq!(moved["renderResources"], first["renderResources"]);
        assert_eq!(moved["requests"], json!([]));
        let crossed = plan(&mut runtime, &v(224.84));
        assert_eq!(crossed["renderNodes"], json!(["8/224/100", "8/225/100"]));
    }

    #[test]
    fn refined_terrain_keeps_a_ready_parent_until_visible_missing_child_returns() {
        let (mut runtime, parent, _) = setup(true, 1);
        ready_node(&mut runtime, "7/112/50");
        register_children(&mut runtime, &parent, 1);
        for child in parent["children"].as_array().unwrap() {
            ready_node(&mut runtime, child["key"].as_str().unwrap());
        }

        let v = |west: f64| {
            view(
                json!([west / 256., 100.3 / 256., (west + 0.2) / 256., 100.5 / 256.]),
                8.5,
            )
        };
        assert_eq!(
            plan(&mut runtime, &v(224.45))["renderNodes"],
            json!(["8/224/100"])
        );
        runtime.evict_resource("terrain:8/225/100").unwrap();
        let prefetch = plan(&mut runtime, &v(224.78));
        assert_eq!(prefetch["renderNodes"], json!(["8/224/100"]));
        assert_eq!(prefetch["requests"][0]["key"], "terrain:8/225/100");

        let loading = plan(&mut runtime, &v(224.86));
        assert_eq!(loading["renderNodes"], json!(["7/112/50"]));
        assert_eq!(loading["evictions"], json!([]));
        let spec = &runtime.resources["terrain:8/225/100"].spec;
        let (cpu, gpu) = (spec.cpu as f64, spec.gpu as f64);
        runtime
            .mark_resource_ready("terrain:8/225/100", cpu, gpu)
            .unwrap();
        let settled = plan(&mut runtime, &v(224.86));
        assert_eq!(settled["renderNodes"], json!(["8/224/100", "8/225/100"]));
        assert_eq!(settled["requests"], json!([]));
    }

    #[test]
    fn cache_pressure_reclaims_only_the_needed_offscreen_terrain() {
        let (mut runtime, _, _) = setup(false, 0);
        runtime.limits.cpu_bytes = 100 * MIB;
        let template = runtime.resources["terrain:7/112/50"].spec.clone();
        let old_keys = ["terrain:7/109/50", "terrain:7/110/50", "terrain:7/111/50"];
        for (used_at, key) in old_keys.iter().enumerate() {
            let mut spec = template.clone();
            spec.key = (*key).to_owned();
            spec.cpu = 30 * MIB;
            runtime.resources.insert(
                (*key).to_owned(),
                Resource {
                    spec,
                    state: State::Ready,
                    used_at: used_at as u64,
                },
            );
        }
        let far = view(stub(7, 1, 1)["bounds"].clone(), 7.);
        let eviction = plan(&mut runtime, &far);
        assert_eq!(eviction["evictions"], json!([old_keys[0]]));
        runtime.evict_resource(old_keys[0]).unwrap();
        assert_eq!(plan(&mut runtime, &far)["evictions"], json!([]));
        assert!(runtime.resource_ready(old_keys[1]));
        assert!(runtime.resource_ready(old_keys[2]));
    }

    #[test]
    fn dormant_pages_beside_the_view_survive_pruning_and_far_ones_go() {
        let mut runtime = KoreaRuntime::new();
        runtime
            .register_manifest_json(&manifest(vec![stub(7, 112, 50), stub(7, 113, 50)]))
            .unwrap();
        for (x, key) in [(112, "7/112/50"), (113, "7/113/50")] {
            runtime
                .register_node_json(&node(7, x, 50, false, 1).to_string())
                .unwrap();
            ready_node(&mut runtime, key);
        }
        plan(&mut runtime, &shifted_view(0.));
        // Turned away: 7/113/50 leaves the planned view but is still near it.
        plan(&mut runtime, &shifted_view(-1.));
        runtime.evict_resource("terrain:7/113/50").unwrap();
        runtime.evict_resource("overview:7/113/50:0").unwrap();
        assert!(runtime.nodes.contains_key("7/113/50"));
        // Turning back needs no page request.
        let back = plan(&mut runtime, &shifted_view(0.));
        assert!(
            back["requests"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["kind"] != "page")
        );
        // Far away, a dormant page is pruned as before.
        plan(&mut runtime, &shifted_view(-4.));
        for key in ["terrain:7/112/50", "overview:7/112/50:0"] {
            runtime.evict_resource(key).unwrap();
        }
        assert!(!runtime.nodes.contains_key("7/112/50"));
    }

    #[test]
    fn dormant_catalog_is_pruned_and_reloadable_without_losing_selection() {
        let (mut runtime, _, v) = setup(false, 1);
        ready_node(&mut runtime, "7/112/50");
        plan(&mut runtime, &v);
        let before = runtime.usage().catalog_bytes;
        runtime.toggle_selection("way/persist").unwrap();
        let far = view(stub(7, 1, 1)["bounds"].clone(), 7.);
        plan(&mut runtime, &far);
        runtime.evict_resource("terrain:7/112/50").unwrap();
        runtime.evict_resource("overview:7/112/50:0").unwrap();
        assert!(runtime.nodes.is_empty());
        assert!(runtime.usage().catalog_bytes < before);
        assert_eq!(runtime.selection_json().unwrap(), "[\"way/persist\"]");
        assert_eq!(plan(&mut runtime, &v)["requests"][0]["kind"], "page");
        runtime
            .register_node_json(&node(7, 112, 50, false, 1).to_string())
            .unwrap();
        ready_node(&mut runtime, "7/112/50");
        assert_eq!(plan(&mut runtime, &v)["renderNodes"], json!(["7/112/50"]));
    }

    #[test]
    fn subway_shares_streaming_and_frame_work_budgets() {
        let s = stub(7, 112, 50);
        let mut m: Value = serde_json::from_str(&manifest(vec![s.clone()])).unwrap();
        m["subway"] = json!([{"key":"subway:0","origin":s["origin"],"bounds":s["bounds"],"mesh":payload_value("/subway",84),
            "cpuBytes":84,"gpuBytes":84,"transientBytes":336,"work":3}]);
        let mut runtime = KoreaRuntime::new();
        runtime.register_manifest_json(&m.to_string()).unwrap();
        runtime
            .register_node_json(&node(7, 112, 50, false, 0).to_string())
            .unwrap();
        ready_node(&mut runtime, "7/112/50");
        let mut v: Value = serde_json::from_str(&view(s["bounds"].clone(), 7.)).unwrap();
        v["subway"] = json!(true);
        let p = plan(&mut runtime, &v.to_string());
        assert_eq!(p["requests"][0]["kind"], "subway");
        assert_eq!(p["baseWork"], 6);
        runtime.mark_resource_ready("subway:0", 84., 84.).unwrap();
        let p = plan(&mut runtime, &v.to_string());
        assert_eq!(p["baseWork"], 9);
        assert!(
            p["renderResources"]
                .as_array()
                .unwrap()
                .contains(&json!("subway:0"))
        );
        v["subway"] = json!(false);
        assert_eq!(plan(&mut runtime, &v.to_string())["baseWork"], 6);
    }

    #[test]
    fn page_hash_and_dataset_version_are_verified_at_the_contract_boundary() {
        let mut s = stub(7, 112, 50);
        s["pageSha256"] = json!("abcdef");
        let mut runtime = KoreaRuntime::new();
        runtime
            .register_manifest_json(&manifest(vec![s.clone()]))
            .unwrap();
        let p = plan(&mut runtime, &view(s["bounds"].clone(), 7.));
        assert_eq!(
            p["requests"][0]["payloads"][0]["payload"]["sha256"],
            "abcdef"
        );
        let mut n = node(7, 112, 50, false, 0);
        n["datasetId"] = json!("another-version");
        assert!(runtime.register_node_json(&n.to_string()).is_err());
        n["datasetId"] = json!("test-v2");
        runtime.register_node_json(&n.to_string()).unwrap();
    }

    #[test]
    fn invalid_geometry_size_origins_and_peak_counts_fail_before_reservation() {
        let (mut runtime, mut parent, _) = setup(true, 0);
        runtime.nodes.clear();
        runtime.resources.clear();
        parent["terrain"]["transientBytes"] = json!(0);
        assert!(runtime.register_node_json(&parent.to_string()).is_err());
        parent["terrain"]["transientBytes"] = json!(452);
        parent["children"][0]["origin"][0] = json!(0.);
        assert!(runtime.register_node_json(&parent.to_string()).is_err());
        assert!(
            runtime
                .mark_resource_ready("unknown", f64::NAN, 0.)
                .is_err()
        );
        assert!(runtime.admit_overview_json("{}", 0.).is_err());
    }
}

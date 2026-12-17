//! Original normalized footprints, shared indexed full/roof LOD, relative Y.
//! Every canonical feature is complete inside one bounded resource. The old
//! index and terrain remain immutable; a manifest is published only at the end.
use super::*;
use crate::footprint_codec::{self, CodecBuilding};
use geo::Geometry;
use rusqlite::OpenFlags;

const REPRESENTATION: &str = "footprint-v3";
const MAX_FEATURES: usize = 900;
// Indexed originals cost much more than shared boxes. Preserve spatial quotas
// while leaving room for sibling transitions and terrain under 128/96 MiB.
const COARSE_REPRESENTATIVES: usize = 512;
const TARGET_CHUNK_GEOMETRY: usize = 2 * 1024 * 1024;
const REFRESH_FEATURES: usize = 384;

pub fn index_buildings(pbf: &Path, sha256: &str, index: &Path) -> Result<()> {
    let actual = digest(pbf)?;
    ensure!(actual == sha256, "OSM extract SHA-256 mismatch");
    let mut db = db_open(index)?;
    extract(&mut db, pbf, &actual, true)?;
    normalize_buildings(&mut db, &[], true)?;
    db.execute(
        "INSERT OR REPLACE INTO meta VALUES('source_bytes',?1)",
        [fs::metadata(pbf)?.len().to_string()],
    )?;
    Ok(())
}

#[derive(Default)]
struct Mesh {
    vertices: Vec<u8>,
    indices: Vec<u32>,
    roof: usize,
}

fn original_geometry(bytes: &[u8]) -> Result<MultiPolygon<f64>> {
    let source: geojson::Geometry = serde_json::from_slice(bytes)?;
    // The index already stores repaired/normalized geometry. Repeating a union
    // here could reorder or alter its rings; retain precisely these coordinates.
    Ok(match Geometry::try_from(&source)? {
        Geometry::Polygon(p) => MultiPolygon(vec![p]),
        Geometry::MultiPolygon(p) => p,
        _ => bail!("Normalized building is not a polygon"),
    })
}

fn footprint_mesh(building: &Building, key: Key, feature: u32) -> Result<Mesh> {
    let geometry = original_geometry(&building.geometry)?;
    let [ox, _, oy] = key.origin();
    let roof = building.properties["renderHeight"]
        .as_f64()
        .context("Roof")?;
    let floor = building.properties["minHeight"].as_f64().context("Floor")?;
    ensure!(
        floor.is_finite() && roof.is_finite() && floor >= 0. && roof > floor,
        "Invalid extrusion height"
    );
    let color = if building.properties["source"] == "unknown" {
        [0.72, 0.77, 0.79]
    } else {
        [0.88, 0.90, 0.91]
    };
    let mut mesh = Mesh::default();
    let vertex = |mesh: &mut Mesh, p: Coord<f64>, height: f64| -> Result<u32> {
        let position = [
            (p.x - ox) as f32,
            (height * meter_scale(p.y)) as f32,
            (p.y - oy) as f32,
        ];
        ensure!(
            position.iter().all(|v| v.is_finite()),
            "Footprint position overflows Float32"
        );
        let index = u32::try_from(mesh.vertices.len() / 28)?;
        packed_vertex(&mut mesh.vertices, position, color, feature);
        Ok(index)
    };
    // Roof indices are a contiguous prefix for each feature, across all parts.
    // Independent roof triangle vertices retain flat normals after grounding;
    // adjacent roofs may become non-planar on a different active terrain LOD.
    for polygon in &geometry.0 {
        for triangle in polygon.earcut_triangles() {
            for p in [triangle.v1(), triangle.v2(), triangle.v3()] {
                let index = vertex(&mut mesh, p, roof)?;
                mesh.indices.push(index);
            }
        }
    }
    mesh.roof = mesh.indices.len();
    for polygon in &geometry.0 {
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            for edge in ring.0.windows(2) {
                let [a, b] = [edge[0], edge[1]];
                if (a.x - b.x).hypot(a.y - b.y) < 1e-12 {
                    continue;
                }
                // Share only within one wall face; never merge wall/roof or
                // different-edge vertices and accidentally smooth a corner.
                let a0 = vertex(&mut mesh, a, floor)?;
                let b0 = vertex(&mut mesh, b, floor)?;
                let b1 = vertex(&mut mesh, b, roof)?;
                let a1 = vertex(&mut mesh, a, roof)?;
                mesh.indices.extend([a0, b0, b1, a0, b1, a1]);
            }
        }
    }
    ensure!(
        mesh.roof > 0 && mesh.indices.len().is_multiple_of(3),
        "Empty/incomplete footprint"
    );
    ensure!(
        mesh.vertices.len() + mesh.indices.len() * 4 <= MAX_CHUNK,
        "A complete original footprint exceeds the 4 MiB resource limit; refusing to split or replace it with a box: {}",
        building.gid
    );
    Ok(mesh)
}

#[derive(Default)]
struct Chunk {
    mesh: Mesh,
    instances: Vec<u8>,
    records: Vec<Value>,
    metadata_size: usize,
    /// Filled only when chunks are written as compact outlines.
    outlines: Vec<CodecBuilding>,
}

/// Attributes an outline chunk keeps; everything else in a record is derived.
/// `globalId` repeats the record key and is checked against it.
const OUTLINE_PROPERTIES: [&str; 10] = [
    "name",
    "source",
    "height",
    "levels",
    "minHeight",
    "renderHeight",
    "globalId",
    "building",
    "minHeightRaw",
    "minHeightIgnored",
];

fn codec_building(building: &Building, earcut: &mut earcut::Earcut<f64>) -> Result<CodecBuilding> {
    let properties = building
        .properties
        .as_object()
        .context("Building properties")?;
    if let Some(extra) = properties
        .keys()
        .find(|k| !OUTLINE_PROPERTIES.contains(&k.as_str()))
    {
        bail!("Outline chunks cannot keep the building property {extra}");
    }
    if let Some(id) = properties.get("globalId") {
        ensure!(
            id.as_str() == Some(building.gid.as_str()),
            "Building {} has a different globalId property",
            building.gid
        );
    }
    let text = |key: &str| -> Result<Option<String>> {
        match properties.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.clone())),
            Some(other) => bail!("Outline chunks keep {key} only as text, not {other}"),
        }
    };
    let number = |key: &str| properties.get(key).and_then(Value::as_f64);
    let polygons: Vec<Vec<Vec<[f64; 2]>>> = original_geometry(&building.geometry)?
        .0
        .iter()
        .map(|polygon| {
            std::iter::once(polygon.exterior())
                .chain(polygon.interiors())
                .map(|ring| {
                    ring.0[..ring.0.len().saturating_sub(1)]
                        .iter()
                        .map(|c| [c.x, c.y])
                        .collect()
                })
                .collect()
        })
        .collect();
    // The source triangles, as the packed mesh draws them; the encoder keeps
    // them only where earcut on the rounded outline would differ.
    let roofs = polygons
        .iter()
        .map(|polygon: &Vec<Vec<[f64; 2]>>| Some(footprint_codec::roof_triangles(polygon, earcut)))
        .collect();
    Ok(CodecBuilding {
        global_id: building.gid.clone(),
        name: properties
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned),
        source: properties
            .get("source")
            .and_then(Value::as_str)
            .context("Building source")?
            .to_owned(),
        height: number("height"),
        levels: number("levels"),
        min_height: number("minHeight").unwrap_or(0.),
        render_height: number("renderHeight").context("Roof")?,
        area_meters2: (building.area * 100.).round() / 100.,
        building: text("building")?,
        min_height_raw: text("minHeightRaw")?,
        min_height_ignored: match properties.get("minHeightIgnored") {
            None | Some(Value::Null) => false,
            Some(value) => value.as_bool().context("minHeightIgnored")?,
        },
        polygons,
        roofs,
    })
}

/// Browser memory while one chunk downloads and decodes, besides its wire
/// bytes: the decoded buffers and parsed metadata, the owners being built and
/// their temporary normal accumulation. This bounds work in flight rather than
/// what stays resident, and keeps the allowance chunks have always had.
fn decode_peak_bytes(
    geometry: usize,
    instances: usize,
    metadata: usize,
    buildings: usize,
) -> usize {
    geometry * 6 + instances * 3 + metadata * 7 + buildings * 512
}

/// Which generator formula a footprint chunk's `cpuBytes` came from. Datasets
/// written by earlier generators stay valid while they reserve at least what
/// a decoded chunk keeps today; only the formulas generators wrote are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CpuReservation {
    /// [`footprint_codec::resident_cpu_bytes`], the current generator.
    Resident,
    /// The 0ca8408 generator: also the anchored copy kept for picking
    /// (28-byte vertices, a second u32 index set, a 104-byte record each).
    ResidentWithAnchored,
    /// Every generator from 11ab4a9 to 09d4c14, and preview-kogl-heights.py:
    /// four times the packed geometry and metadata, the instances, and 512
    /// bytes per building.
    Legacy,
}

impl CpuReservation {
    const ALL: [Self; 3] = [Self::Resident, Self::ResidentWithAnchored, Self::Legacy];

    fn name(self) -> &'static str {
        match self {
            Self::Resident => "resident",
            Self::ResidentWithAnchored => "residentWithAnchored",
            Self::Legacy => "legacy",
        }
    }

    /// Classifies a chunk's reservation. Less than the resident bound could
    /// let the browser exceed its memory budget; any other value is not what
    /// a generator wrote.
    fn of(
        cpu: u64,
        vertices: usize,
        indices: usize,
        buildings: usize,
        metadata_bytes: usize,
    ) -> Result<(Self, u64)> {
        let resident =
            footprint_codec::resident_cpu_bytes(vertices, indices, buildings, metadata_bytes);
        let formula = |kind| match kind {
            Self::Resident => resident,
            Self::ResidentWithAnchored => resident + vertices * 28 + indices * 4 + buildings * 104,
            Self::Legacy => {
                (vertices * 28 + indices * 4) * 4
                    + buildings * 56
                    + metadata_bytes * 4
                    + buildings * 512
            }
        };
        ensure!(
            cpu >= resident as u64,
            "Footprint memory reservation below the resident bound ({cpu} < {resident})"
        );
        let kind = Self::ALL
            .into_iter()
            .find(|&kind| formula(kind) as u64 == cpu)
            .context("Footprint memory reservation mismatch")?;
        Ok((kind, resident as u64))
    }
}

/// Writes a chunk as one compact outline file. The runtime rebuilds the
/// packed buffers with the same code, so every count here is exact.
fn save_outline_chunk(
    out: &Path,
    key: Key,
    resource: &str,
    stem: &str,
    chunk: &Chunk,
) -> Result<Value> {
    let origin = key.origin();
    let compact = footprint_codec::encode(origin, &chunk.outlines).map_err(anyhow::Error::msg)?;
    let built = footprint_codec::decode(origin, &compact)
        .and_then(|buildings| footprint_codec::build(resource, origin, &buildings))
        .map_err(anyhow::Error::msg)?;
    let document: Value = serde_json::from_str(&built.metadata)?;
    let outlines = payload(out, &format!("{stem}.outlines.bin.gz"), &compact)?;
    let geometry = built.vertices.len() + built.indices.len() * 4;
    let meta = built.metadata.len();
    let count = chunk.outlines.len();
    let cpu = footprint_codec::resident_cpu_bytes(
        built.vertices.len() / 28,
        built.indices.len(),
        count,
        meta,
    );
    let compressed = outlines["compressedByteLength"].as_u64().unwrap() as usize;
    let transient =
        decode_peak_bytes(geometry, built.instances.len(), meta, count) + compressed * 2;
    ensure!(
        geometry <= MAX_CHUNK && meta <= MAX_CHUNK,
        "Outline chunk exceeds 4 MiB once rebuilt"
    );
    ensure!(
        transient <= 32 * 1024 * 1024,
        "Outline chunk exceeds transient budget"
    );
    let records = document["buildings"]
        .as_array()
        .context("Rebuilt buildings")?;
    let max_feature = records
        .iter()
        .filter_map(|v| v["vertexRange"][1].as_u64())
        .max()
        .unwrap_or(0);
    let [ox, _, oy] = origin;
    let edge = |i: usize, offset: f64, pick: fn(f64, f64) -> f64, start: f64| {
        records
            .iter()
            .map(|v| v["bounds"][i].as_f64().unwrap() + offset)
            .fold(start, pick)
    };
    let bounds = [
        edge(0, ox, f64::min, f64::INFINITY),
        edge(1, oy, f64::min, f64::INFINITY),
        edge(2, ox, f64::max, f64::NEG_INFINITY),
        edge(3, oy, f64::max, f64::NEG_INFINITY),
    ];
    Ok(
        json!({"key":resource,"origin":origin,"bounds":bounds,"buildingRepresentation":REPRESENTATION,
        "outlines":outlines,"instanceStride":56,"instanceCount":count,"vertexStride":28,
        "vertexCount":built.vertices.len()/28,"indexCount":built.indices.len(),"cpuBytes":cpu,
        "gpuBytes":geometry,"transientBytes":transient,"work":built.indices.len(),"maxFeatureVertexCount":max_feature}),
    )
}

fn save_chunk(out: &Path, key: Key, number: usize, chunk: &mut Chunk) -> Result<Value> {
    let resource = format!("overview:{}:{number}", key.name());
    let stem = format!("overview/{}-{number}", key.name());
    if !chunk.outlines.is_empty() {
        return save_outline_chunk(out, key, &resource, &stem, chunk);
    }
    let slots: BTreeMap<String, u32> = chunk
        .records
        .iter()
        .map(|v| {
            (
                v["globalId"].as_str().unwrap().to_owned(),
                v["sourceSlot"].as_u64().unwrap() as u32,
            )
        })
        .collect();
    let document = json!({"formatVersion":2,"buildingRepresentation":REPRESENTATION,"key":resource,"origin":key.origin(),"buildings":chunk.records,"sourceSlots":slots});
    let meta_bytes = serde_json::to_vec(&document)?;
    ensure!(
        meta_bytes.len() <= MAX_CHUNK,
        "Footprint metadata exceeds 4 MiB"
    );
    let mesh = payload(
        out,
        &format!("{stem}.vertices.bin.gz"),
        &chunk.mesh.vertices,
    )?;
    let index_bytes: Vec<u8> = chunk
        .mesh
        .indices
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let indices = payload(out, &format!("{stem}.indices.bin.gz"), &index_bytes)?;
    let instances = payload(out, &format!("{stem}.bin.gz"), &chunk.instances)?;
    let metadata = payload(out, &format!("{stem}.json.gz"), &meta_bytes)?;
    let geometry = chunk.mesh.vertices.len() + index_bytes.len();
    let cpu = footprint_codec::resident_cpu_bytes(
        chunk.mesh.vertices.len() / 28,
        chunk.mesh.indices.len(),
        chunk.records.len(),
        meta_bytes.len(),
    );
    let compressed: u64 = [&mesh, &indices, &instances, &metadata]
        .iter()
        .map(|v| v["compressedByteLength"].as_u64().unwrap())
        .sum();
    let transient = decode_peak_bytes(
        geometry,
        chunk.instances.len(),
        meta_bytes.len(),
        chunk.records.len(),
    ) + compressed as usize * 2;
    let max_feature = chunk
        .records
        .iter()
        .filter_map(|v| v["vertexRange"][1].as_u64())
        .max()
        .unwrap_or(0);
    let [ox, _, oy] = key.origin();
    let bounds = [
        chunk
            .records
            .iter()
            .map(|v| v["bounds"][0].as_f64().unwrap() + ox)
            .fold(f64::INFINITY, f64::min),
        chunk
            .records
            .iter()
            .map(|v| v["bounds"][1].as_f64().unwrap() + oy)
            .fold(f64::INFINITY, f64::min),
        chunk
            .records
            .iter()
            .map(|v| v["bounds"][2].as_f64().unwrap() + ox)
            .fold(f64::NEG_INFINITY, f64::max),
        chunk
            .records
            .iter()
            .map(|v| v["bounds"][3].as_f64().unwrap() + oy)
            .fold(f64::NEG_INFINITY, f64::max),
    ];
    ensure!(
        transient <= 32 * 1024 * 1024,
        "Complete original footprint chunk exceeds transient budget"
    );
    Ok(
        json!({"key":resource,"origin":key.origin(),"bounds":bounds,"buildingRepresentation":REPRESENTATION,"instances":instances,"metadata":metadata,"mesh":mesh,"indices":indices,"instanceStride":56,"instanceCount":chunk.records.len(),"vertexStride":28,"vertexCount":chunk.mesh.vertices.len()/28,"indexCount":chunk.mesh.indices.len(),"cpuBytes":cpu,"gpuBytes":geometry,"transientBytes":transient,"work":chunk.mesh.indices.len(),"maxFeatureVertexCount":max_feature}),
    )
}

/// Hilbert-curve rank of a building's center inside its leaf tile. Unlike a
/// Z-order jump, every contiguous run of ranks stays spatially connected, so a
/// chunk's bounding box stays small.
fn hilbert_order(building: &Building, key: Key) -> u64 {
    let tiles = f64::from(1u32 << LEAF_Z);
    let [w, n, e, s] = building.bounds;
    let cell = |center: f64, origin: u32| {
        ((center * tiles - f64::from(origin)).clamp(0., 0.999_999) * 65536.) as u64
    };
    let (mut x, mut y) = (cell((w + e) / 2., key.x), cell((n + s) / 2., key.y));
    let (mut rank, mut step) = (0u64, 32768u64);
    while step > 0 {
        let (rx, ry) = (u64::from(x & step > 0), u64::from(y & step > 0));
        rank += step * step * ((3 * rx) ^ ry);
        if ry == 0 {
            if rx == 1 {
                x = 65535 - x;
                y = 65535 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        step /= 2;
    }
    rank
}

/// Keep significant digits only; metadata does not need f64 noise.
fn round_sig(value: f64, digits: i32) -> f64 {
    if value == 0. || !value.is_finite() {
        return value;
    }
    let scale = 10f64.powi(digits - 1 - value.abs().log10().floor() as i32);
    (value * scale).round() / scale
}

fn overview(
    db: &Connection,
    out: &Path,
    key: Key,
    max_features: usize,
    outlines: bool,
) -> Result<Vec<Value>> {
    let mut earcut = earcut::Earcut::new();
    let shift = LEAF_Z - key.z;
    let minx = key.x << shift;
    let miny = key.y << shift;
    let bins = (1u32 << shift).min(8);
    let span = (1u32 << shift) / bins;
    // Leaf tiles are cut into chunks after a Hilbert sort below, so a viewport
    // needs a few compact chunks instead of long north-south strips.
    let order = if key.z == LEAF_Z {
        "gid"
    } else {
        "height DESC,area DESC,gid"
    };
    let sql = format!(
        "SELECT {BUILDING_COLUMNS} FROM buildings WHERE x>=?1 AND x<?2 AND y>=?3 AND y<?4 ORDER BY {order} LIMIT ?5"
    );
    let mut statement = db.prepare(&sql)?;
    let mut chunk = Chunk::default();
    let mut results = Vec::new();
    for row in 0..bins {
        for col in 0..bins {
            let x = minx + col * span;
            let y = miny + row * span;
            let quota = if key.z == LEAF_Z {
                100_000_000i64
            } else {
                (COARSE_REPRESENTATIVES / (bins * bins) as usize) as i64
            };
            let mut records = statement
                .query_map(params![x, x + span, y, y + span, quota], row_building)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if key.z == LEAF_Z {
                records
                    .sort_by_cached_key(|record| (hilbert_order(record, key), record.gid.clone()));
            }
            for record in records {
                let estimated = serde_json::to_vec(&record.properties)?.len() + 768;
                let outline = if outlines {
                    Some(codec_building(&record, &mut earcut)?)
                } else {
                    None
                };
                let mut geometry = footprint_mesh(&record, key, 1)?;
                if !chunk.records.is_empty()
                    && (chunk.records.len() >= max_features
                        || chunk.mesh.vertices.len()
                            + geometry.vertices.len()
                            + (chunk.mesh.indices.len() + geometry.indices.len()) * 4
                            > TARGET_CHUNK_GEOMETRY
                        || chunk.metadata_size + estimated > MAX_CHUNK - 262144)
                {
                    results.push(save_chunk(out, key, results.len(), &mut chunk)?);
                    chunk = Chunk::default();
                }
                let id = (chunk.records.len() + 1) as u32;
                let vertex_start = chunk.mesh.vertices.len() / 28;
                let index_start = chunk.mesh.indices.len();
                let vertex_count = geometry.vertices.len() / 28;
                let index_count = geometry.indices.len();
                for v in geometry.vertices.chunks_exact_mut(28) {
                    v[24..28].copy_from_slice(&id.to_le_bytes());
                }
                chunk.mesh.vertices.extend(geometry.vertices);
                chunk.mesh.indices.extend(
                    geometry
                        .indices
                        .into_iter()
                        .map(|i| i + vertex_start as u32),
                );
                let [w, n, e, s] = record.bounds;
                let [ox, _, oy] = key.origin();
                let floor = record.properties["minHeight"].as_f64().context("Floor")?;
                let roof = record.properties["renderHeight"].as_f64().context("Roof")?;
                for v in [
                    (w - ox) as f32,
                    (n - oy) as f32,
                    (e - ox) as f32,
                    (s - oy) as f32,
                ]
                .into_iter()
                .chain([
                    (floor * meter_scale(n)) as f32,
                    (floor * meter_scale(s)) as f32,
                    (floor * meter_scale(n)) as f32,
                    (floor * meter_scale(s)) as f32,
                ])
                .chain([
                    (roof * meter_scale(n)) as f32,
                    (roof * meter_scale(s)) as f32,
                    (roof * meter_scale(n)) as f32,
                    (roof * meter_scale(s)) as f32,
                ]) {
                    chunk.instances.extend(v.to_le_bytes());
                }
                chunk
                    .instances
                    .extend(if record.properties["source"] == "unknown" {
                        [184, 196, 201, 255]
                    } else {
                        [224, 230, 232, 255]
                    });
                chunk.instances.extend(id.to_le_bytes());
                let mut metadata = local_metadata(&record, key, id);
                metadata["sourceSlot"] = json!(id);
                metadata["sourceKey"] = json!(record.gid);
                metadata["terrainKeys"] = json!([]);
                metadata["detailPieceKeys"] = json!([]);
                metadata["vertexRange"] = json!([vertex_start, vertex_count]);
                metadata["indexRange"] = json!([index_start, index_count]);
                metadata["roofIndexCount"] = json!(geometry.roof);
                metadata["fullWork"] = json!(index_count);
                metadata["roofWork"] = json!(geometry.roof);
                metadata["geometricErrorMeters"] = json!(roof - floor);
                // The verifier reads footprintSha256, so keep it. `center` has no reader.
                metadata["footprintSha256"] = json!(sha(&record.geometry));
                let fields = metadata.as_object_mut().context("Building metadata")?;
                fields.remove("center");
                if let Some(bounds) = fields.get_mut("bounds").and_then(Value::as_array_mut) {
                    for value in bounds {
                        *value = json!(round_sig(value.as_f64().context("Bounds")?, 9));
                    }
                }
                metadata["areaMeters2"] = json!((record.area * 100.).round() / 100.);
                chunk.records.push(metadata);
                chunk.outlines.extend(outline);
                chunk.metadata_size += estimated;
            }
        }
    }
    if !chunk.records.is_empty() {
        results.push(save_chunk(out, key, results.len(), &mut chunk)?);
    }
    Ok(results)
}

fn immutable_links(source: &Path, out: &Path) -> Result<u64> {
    let mut count = 0;
    if !source.exists() {
        return Ok(0);
    }
    fs::create_dir_all(out)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = out.join(entry.file_name());
        let kind = entry.file_type()?;
        ensure!(!kind.is_symlink(), "Dataset reuse refuses symlinks");
        if kind.is_dir() {
            count += immutable_links(&entry.path(), &target)?;
        } else if kind.is_file() {
            immutable_link(&entry.path(), &target)?;
            count += 1;
        }
    }
    Ok(count)
}

fn immutable_link(source: &Path, out: &Path) -> Result<()> {
    if !out.exists() {
        fs::create_dir_all(out.parent().context("Dataset output directory")?)?;
        if fs::hard_link(source, out).is_err() {
            fs::copy(source, out)?;
        }
    }
    ensure!(
        fs::metadata(source)?.len() == fs::metadata(out)?.len(),
        "Reusable dataset file length changed"
    );
    Ok(())
}

fn page_keys(root: &Path) -> Result<Vec<Key>> {
    let mut keys = Vec::new();
    for z in ROOT_Z..=LEAF_Z {
        let directory = root.join(format!("nodes/{z}"));
        if !directory.exists() {
            continue;
        }
        for x in fs::read_dir(directory)? {
            let x = x?;
            let x_value: u32 = x.file_name().to_string_lossy().parse()?;
            for y in fs::read_dir(x.path())? {
                let y = y?;
                let path = y.path();
                if path.extension().is_some_and(|e| e == "json") {
                    keys.push(Key {
                        z,
                        x: x_value,
                        y: path
                            .file_stem()
                            .context("Page name")?
                            .to_string_lossy()
                            .parse()?,
                    });
                }
            }
        }
    }
    keys.sort_by_key(|k| (std::cmp::Reverse(k.z), k.x, k.y));
    Ok(keys)
}

pub fn refresh(
    terrain_source: &Path,
    index: &Path,
    receipt: &Path,
    out: &Path,
    outlines: bool,
) -> Result<()> {
    let terrain_source = terrain_source.canonicalize()?;
    fs::create_dir_all(out)?;
    let out = out.canonicalize()?;
    ensure!(
        !out.starts_with(&terrain_source)
            && !terrain_source.starts_with(&out)
            && fs::read_dir(&out)?.next().is_none(),
        "Use a separate, empty destination for building refresh"
    );
    let receipt = read_json(receipt)?;
    let dataset = receipt["datasetId"]
        .as_str()
        .context("Refresh dataset ID")?;
    let snapshot = receipt["snapshot"].as_str().context("Building snapshot")?;
    let gis_source = match receipt.get("sourceKind") {
        None => false,
        Some(kind) if kind == "vworld-gis" => true,
        _ => bail!("Unsupported building source"),
    };
    ensure!(
        out.file_name().and_then(|name| name.to_str()) == Some(dataset),
        "Destination name does not match refresh receipt"
    );
    // A release receipt that names the chunk format pins it to the dataset ID.
    if let Some(format) = receipt.get("outlineChunks") {
        ensure!(
            format.as_bool() == Some(outlines),
            "The release receipt requires outlineChunks={format}"
        );
    }
    let mut manifest = read_json(terrain_source.join("manifest.json"))?;
    ensure!(
        manifest["datasetId"] == "korea-261009-pages-shared-v4"
            && manifest["buildingRepresentation"] == REPRESENTATION
            && manifest["subway"] == json!([]),
        "Expected the compact public terrain dataset"
    );
    let db = Connection::open_with_flags(index, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA cache_size=-32768; PRAGMA temp_store=FILE;")?;
    let meta = |key: &str| {
        db.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| {
            r.get::<_, String>(0)
        })
    };
    let file = &receipt["file"];
    let expected_suffix = if gis_source { ".zip" } else { ".osm.pbf" };
    ensure!(
        file["file"]
            .as_str()
            .is_some_and(|name| name.ends_with(expected_suffix))
            && file["sha256"] == meta("source")?
            && file["bytes"].as_u64() == Some(meta("source_bytes")?.parse()?)
            && meta("normalized")? == "[]"
            && (!gis_source || meta("source_kind")? == "vworld-gis"),
        "Building index does not match the verified source in the release receipt"
    );

    let count = db.query_row("SELECT count(*) FROM buildings", [], |row| {
        row.get::<_, i64>(0)
    })? as u64;
    let failures = db.query_row("SELECT count(*) FROM failures", [], |row| {
        row.get::<_, i64>(0)
    })? as u64;
    let mut provenance = read_json(terrain_source.join("sources.json"))?;
    let files = provenance["files"].as_array_mut().context("Source list")?;
    files.retain(|file| {
        !file["file"]
            .as_str()
            .is_some_and(|name| name.ends_with(".osm.pbf"))
    });
    files.insert(0, file.clone());
    provenance["snapshot"] = json!(snapshot);
    if gis_source {
        provenance.as_object_mut().unwrap().remove("osm");
        provenance["buildings"] = receipt["buildings"].clone();
    } else {
        provenance["osm"]["replication_timestamp"] = receipt["replication_timestamp"].clone();
        provenance["osm"]["replication_sequence"] = receipt["replication_sequence"].clone();
    }
    write_json(out.join("sources.json"), &provenance)?;
    let mut reused = BTreeSet::new();

    // Every populated z13 tile belongs either to its own terrain page or to
    // the nearest existing quadtree ancestor. New outlying root tiles have no
    // terrain and still retain all their OSM outlines.
    let mut keys = page_keys(&terrain_source)?
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut detail = BTreeMap::<Key, Vec<Key>>::new();
    let mut statement = db.prepare("SELECT DISTINCT x,y FROM buildings ORDER BY x,y")?;
    for leaf in statement.query_map([], |row| {
        Ok(Key {
            z: LEAF_Z,
            x: row.get(0)?,
            y: row.get(1)?,
        })
    })? {
        let leaf = leaf?;
        let mut page = leaf;
        while !keys.contains(&page) && page.z > ROOT_Z {
            page = page.parent();
        }
        keys.insert(page);
        if page != leaf {
            detail.entry(page).or_default().push(leaf);
        }
    }
    let mut stubs = BTreeMap::new();
    let mut emitted = 0u64;
    for (number, key) in keys.iter().rev().enumerate() {
        let path = format!("nodes/{}.json", key.name());
        let mut page = if terrain_source.join(&path).is_file() {
            read_json(terrain_source.join(&path))?
        } else {
            json!({"formatVersion":2,"key":key.name(),"z":key.z,"x":key.x,"y":key.y,
                "origin":key.origin(),"bounds":key.bounds(),"children":[]})
        };
        let terrain = &page["terrain"];
        if !terrain.is_null() {
            ensure!(
                terrain["vertices"].is_null() && terrain["indices"].is_null(),
                "Expected terrain height and validity grids in {path}"
            );
            for kind in ["ground", "validity"] {
                let url = terrain[kind]["url"]
                    .as_str()
                    .context("Terrain payload URL")?;
                let relative = Path::new(url);
                ensure!(
                    relative
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_))),
                    "Terrain payload must be relative to the source dataset"
                );
                if reused.insert(url.to_owned()) {
                    let input = terrain_source.join(relative).canonicalize()?;
                    ensure!(
                        input.starts_with(&terrain_source),
                        "Terrain source symlink escapes the dataset"
                    );
                    immutable_link(&input, &out.join(relative))?;
                }
            }
        }
        let mut chunks = overview(&db, &out, *key, REFRESH_FEATURES, outlines)?;
        let feature_count = |chunks: &[Value]| {
            chunks
                .iter()
                .map(|chunk| chunk["instanceCount"].as_u64().unwrap())
                .sum::<u64>()
        };
        if key.z == LEAF_Z {
            emitted += feature_count(&chunks);
        }
        if let Some(leaves) = detail.get(key) {
            for leaf in leaves {
                let mut tile = overview(&db, &out, *leaf, REFRESH_FEATURES, outlines)?;
                emitted += feature_count(&tile);
                for chunk in &mut tile {
                    chunk["detailZoom"] = json!(LEAF_Z);
                }
                chunks.append(&mut tile);
            }
        }
        page["datasetId"] = json!(dataset);
        page["buildingRepresentation"] = json!(REPRESENTATION);
        page["overview"] = json!(chunks);
        page["details"] = json!([]);
        for child in page["children"]
            .as_array_mut()
            .context("Terrain page children")?
        {
            *child = stubs
                .get(child["key"].as_str().context("Child key")?)
                .cloned()
                .context("Terrain child was not built")?;
        }
        let bytes = serde_json::to_vec(&page)?;
        ensure!(
            bytes.len() <= MAX_CHUNK,
            "Refreshed page exceeds size limit: {path}"
        );
        write(out.join(&path), &bytes)?;
        stubs.insert(key.name(), node_stub(&page, &bytes));
        if (number + 1).is_multiple_of(400) {
            println!(
                "Refreshed pages {}/{} ({emitted} detailed footprints)",
                number + 1,
                keys.len()
            );
        }
    }
    ensure!(
        emitted == count && count > 0,
        "Refresh did not cover all normalized building footprints"
    );
    let previous = manifest["datasetId"].clone();
    for field in [
        "coverage",
        "filesUrl",
        "licenseUrl",
        "apartmentIds",
        "searchIndexUrl",
        "previewCoverage",
    ] {
        manifest.as_object_mut().unwrap().remove(field);
    }
    manifest["datasetId"] = json!(dataset);
    manifest["derivedFromDatasetId"] = previous.clone();
    manifest["terrainSourceDatasetId"] = previous;
    manifest["snapshot"] = json!(snapshot);
    if gis_source {
        manifest["buildingCoverage"] = json!("seoul-vworld");
        manifest["heightPolicy"] =
            json!("VWorld A16 registered height; else floors*3m; else unknown 1.5m marker");
    }
    manifest["canonicalBuildings"] = json!(count);
    manifest["sourceCanonicalBuildings"] = json!(count);
    manifest["footprints"]["maxCanonicalPerResource"] = json!(REFRESH_FEATURES);
    manifest["roots"] = json!(
        keys.iter()
            .filter(|key| key.z == ROOT_Z)
            .map(|key| &stubs[&key.name()])
            .collect::<Vec<_>>()
    );
    manifest["qualityUrl"] = json!("quality.json");
    write_json(
        out.join("quality.json"),
        &json!({
            "snapshot":snapshot,"detailedCanonicalBuildings": count,
        "sourceNormalizationFailures":failures, "reusedImmutableTerrainFiles":reused.len(),
        }),
    )?;
    write_json(out.join("manifest.pending.json"), &manifest)?;
    fs::rename(out.join("manifest.pending.json"), out.join("manifest.json"))?;
    println!(
        "Refreshed {count} normalized footprints; {failures} source geometries could not be normalized"
    );
    Ok(())
}

pub fn derive(source: &Path, out: &Path) -> Result<()> {
    let source = source.canonicalize()?;
    fs::create_dir_all(out)?;
    let out = out.canonicalize()?;
    ensure!(
        source != out && !out.starts_with(&source) && !source.starts_with(&out),
        "Footprint destination must be a separate dataset directory"
    );
    ensure!(
        !out.join("manifest.json").exists(),
        "A completed destination dataset already exists"
    );
    let dataset_id = out
        .file_name()
        .and_then(|v| v.to_str())
        .context("Dataset ID")?;
    ensure!(
        dataset_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "Unsafe dataset ID"
    );
    let mut manifest = read_json(source.join("manifest.json"))?;
    ensure!(
        manifest["formatVersion"] == 2 && manifest["buildingRepresentation"].is_null(),
        "Expected the existing V2 source dataset"
    );
    let has_subway = manifest["subway"]
        .as_array()
        .is_some_and(|resources| !resources.is_empty());
    if !has_subway {
        crate::korea_subway::require_clean_output(&out)?;
        manifest
            .as_object_mut()
            .unwrap()
            .remove("subwayStationsUrl");
    }
    let db = Connection::open_with_flags(
        source.join("index.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.execute_batch("PRAGMA cache_size=-32768; PRAGMA temp_store=FILE;")?;
    let count = db.query_row("SELECT count(*) FROM buildings", [], |r| r.get::<_, i64>(0))? as u64;
    let mut reused = 0;
    for directory in ["terrain", "ground"] {
        reused += immutable_links(&source.join(directory), &out.join(directory))?;
    }
    if has_subway {
        reused += immutable_links(&source.join("subway"), &out.join("subway"))?;
    }
    fs::copy(source.join("sources.json"), out.join("sources.json"))?;
    let keys = page_keys(&source)?;
    let mut stubs = BTreeMap::new();
    let mut total_features = 0u64;
    let mut total_vertices = 0u64;
    let mut total_indices = 0u64;
    let mut geometry_bytes = 0u64;
    let mut max_chunk_bytes = 0u64;
    let mut max_feature_vertices = 0u64;
    println!("Reused {reused} immutable terrain/ground/subway files; {count} canonical footprints");
    for (number, key) in keys.iter().enumerate() {
        let mut page = read_json(source.join(format!("nodes/{}.json", key.name())))?;
        let overview = overview(&db, &out, *key, MAX_FEATURES, false)
            .with_context(|| format!("Original footprints in {}", key.name()))?;
        for resource in &overview {
            total_features += resource["instanceCount"].as_u64().unwrap();
            total_vertices += resource["vertexCount"].as_u64().unwrap();
            total_indices += resource["indexCount"].as_u64().unwrap();
            let bytes = resource["gpuBytes"].as_u64().unwrap();
            geometry_bytes += bytes;
            max_chunk_bytes = max_chunk_bytes.max(bytes);
            max_feature_vertices =
                max_feature_vertices.max(resource["maxFeatureVertexCount"].as_u64().unwrap_or(0));
        }
        page["datasetId"] = json!(dataset_id);
        page["buildingRepresentation"] = json!(REPRESENTATION);
        page["overview"] = json!(overview);
        page["details"] = json!([]);
        if !page["terrain"].is_null() {
            let sampler = page["terrain"]["ground"]["byteLength"]
                .as_u64()
                .unwrap_or(0)
                + page["terrain"]["validity"]["byteLength"]
                    .as_u64()
                    .unwrap_or(0)
                + 512;
            page["terrain"]["cpuBytes"] = json!(
                page["terrain"]["cpuBytes"]
                    .as_u64()
                    .context("Terrain CPU allowance")?
                    + sampler
            );
        }
        if let Some(children) = page["children"].as_array_mut() {
            for child in children {
                let parsed: Vec<u32> = child["key"]
                    .as_str()
                    .context("Child key")?
                    .split('/')
                    .map(str::parse)
                    .collect::<std::result::Result<_, _>>()?;
                ensure!(parsed.len() == 3, "Invalid child key");
                *child = stubs
                    .get(&Key {
                        z: parsed[0],
                        x: parsed[1],
                        y: parsed[2],
                    })
                    .cloned()
                    .context("Child footprint page not complete")?;
            }
        }
        let bytes = serde_json::to_vec(&page)?;
        ensure!(
            bytes.len() <= MAX_CHUNK,
            "Footprint node page exceeds 4 MiB"
        );
        write(out.join(format!("nodes/{}.json", key.name())), &bytes)?;
        stubs.insert(*key, node_stub(&page, &bytes));
        if (number + 1).is_multiple_of(500) {
            println!("Footprint pages {}/{}", number + 1, keys.len());
        }
    }
    let mut quality = read_json(source.join("quality.json"))?;
    quality["buildingRepresentation"] = json!(REPRESENTATION);
    quality["derivedFromDatasetId"] = manifest["datasetId"].clone();
    quality["legacyV2DetailedCanonicalBuildings"] = quality["detailedCanonicalBuildings"].clone();
    quality["detailedCanonicalBuildings"] = json!(count);
    quality["sourceSkipReasons"] = quality["skipReasons"].clone();
    quality["skipReasons"] = json!({});
    quality["originalFootprintCanonicalBuildings"] = json!(count);
    quality["overviewInstancesAllLevels"] = json!(total_features);
    quality["overviewFootprintVerticesAllLevels"] = json!(total_vertices);
    quality["overviewFootprintIndicesAllLevels"] = json!(total_indices);
    quality["overviewFootprintGeometryBytesAllLevels"] = json!(geometry_bytes);
    quality["maxFootprintResourceGeometryBytes"] = json!(max_chunk_bytes);
    quality["maxCanonicalFootprintVertices"] = json!(max_feature_vertices);
    quality["reusedImmutableFiles"] = json!(reused);
    quality["preprocessingPeakResidentBytes"] = json!(peak_resident_bytes());
    quality["footprintPolicy"] = json!(
        "Unmodified normalized MultiPolygon boundary; exterior/interior walls; roof-only index prefix shares vertices with full extrusion; relative per-vertex altitude; one complete canonical per resource; no box fallback. Active terrain anchoring is performed in Rust at runtime."
    );
    write_json(out.join("quality.json"), &quality)?;
    manifest["derivedFromDatasetId"] = manifest["datasetId"].clone();
    manifest["datasetId"] = json!(dataset_id);
    manifest["buildingRepresentation"] = json!(REPRESENTATION);
    manifest["roots"] = json!(
        stubs
            .iter()
            .filter(|(k, _)| k.z == ROOT_Z)
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>()
    );
    manifest["detailMinZoom"] = json!(0);
    // Serial Rust grounding/normal rebuilding shares one workspace across all
    // admitted chunks; actual persistent owner accounting replaces the larger
    // descriptor decode allowance after each resource has been imported.
    manifest["footprintWorkspaceBytes"] = json!(8 * 1024 * 1024);
    manifest["footprints"] = json!({"vertexStride":28,"indices":"u32; each canonical roof prefix then exterior/interior wall faces","coordinates":"XYZ tile-relative normalized Web Mercator; Y is relative height times per-vertex latitude scale, active ground added at runtime","fullWork":"indexRange count","roofWork":"roofIndexCount prefix","geometricErrorMeters":"physical extrusion height (roof-only versus full); original boundary error is zero","maxGeometryBytes":MAX_CHUNK,"maxCanonicalPerResource":MAX_FEATURES});
    write_json(out.join("manifest.pending.json"), &manifest)?;
    fs::rename(out.join("manifest.pending.json"), out.join("manifest.json"))?;
    println!(
        "{count} canonical footprints; {total_features} appearances, {total_vertices} shared vertices, {total_indices} indices, {} peak bytes",
        peak_resident_bytes().unwrap_or(0)
    );
    Ok(())
}

pub(super) fn decoded(root: &Path, descriptor: &Value) -> Result<Vec<u8>> {
    use flate2::read::GzDecoder;
    let url = descriptor["url"].as_str().context("Payload URL")?;
    ensure!(
        Path::new(url)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        "Unsafe payload path"
    );
    let size = descriptor["byteLength"]
        .as_u64()
        .context("Decoded length")? as usize;
    ensure!(size > 0 && size <= MAX_CHUNK, "Payload exceeds 4 MiB");
    let path = root.join(url).canonicalize()?;
    ensure!(
        path.starts_with(root.canonicalize()?),
        "Payload symlink escapes dataset"
    );
    let compressed_size = fs::metadata(&path)?.len();
    ensure!(
        compressed_size <= MAX_CHUNK as u64 + 65536
            && descriptor["compressedByteLength"].as_u64() == Some(compressed_size),
        "Compressed payload exceeds declared/bounded size"
    );
    let compressed = fs::read(path)?;
    ensure!(
        compressed.len() as u64
            == descriptor["compressedByteLength"]
                .as_u64()
                .context("Compressed length")?
            && sha(&compressed) == descriptor["sha256"],
        "Compressed payload integrity failure"
    );
    let mut result = Vec::with_capacity(size);
    GzDecoder::new(compressed.as_slice())
        .take(size as u64 + 1)
        .read_to_end(&mut result)?;
    ensure!(
        result.len() == size && sha(&result) == descriptor["uncompressedSha256"],
        "Decoded payload integrity failure"
    );
    Ok(result)
}

/// What one verified chunk contributes to the validation report.
struct ChunkCheck {
    buildings: usize,
    reservation: CpuReservation,
    /// What the current generator would reserve for the same chunk.
    resident_cpu_bytes: u64,
}

fn validate_chunk(
    resource: &Value,
    mesh: &[u8],
    indices: &[u8],
    instances: &[u8],
    document: &Value,
    metadata_bytes: usize,
    outline: bool,
) -> Result<ChunkCheck> {
    ensure!(
        mesh.len().is_multiple_of(28)
            && indices.len().is_multiple_of(12)
            && instances.len().is_multiple_of(56),
        "Unaligned footprint data"
    );
    ensure!(
        mesh.len() + indices.len() <= MAX_CHUNK,
        "Geometry exceeds bounded chunk"
    );
    ensure!(
        resource["vertexCount"].as_u64() == Some((mesh.len() / 28) as u64)
            && resource["indexCount"].as_u64() == Some((indices.len() / 4) as u64)
            && resource["work"] == resource["indexCount"],
        "Footprint work/count mismatch"
    );
    ensure!(
        resource["gpuBytes"].as_u64() == Some((mesh.len() + indices.len()) as u64)
            && resource["transientBytes"]
                .as_u64()
                .is_some_and(|v| v <= 32 * 1024 * 1024),
        "Footprint memory reservation mismatch"
    );
    let (reservation, resident_cpu_bytes) = CpuReservation::of(
        resource["cpuBytes"]
            .as_u64()
            .context("Footprint memory reservation mismatch")?,
        mesh.len() / 28,
        indices.len() / 4,
        instances.len() / 56,
        metadata_bytes,
    )?;
    let buildings = document["buildings"]
        .as_array()
        .context("Metadata buildings")?;
    ensure!(
        buildings.len() * 56 == instances.len() && buildings.len() <= MAX_FEATURES,
        "Footprint candidate count mismatch"
    );
    let mut vertex_cursor = 0usize;
    let mut index_cursor = 0usize;
    let origin = resource["origin"][2].as_f64().context("Origin Z")?;
    for (number, b) in buildings.iter().enumerate() {
        let id = (number + 1) as u32;
        let range = |name: &str| -> Result<[usize; 2]> {
            let a = b[name].as_array().context("Feature range")?;
            ensure!(a.len() == 2, "Feature range length");
            Ok([
                a[0].as_u64().context("Feature range start")? as usize,
                a[1].as_u64().context("Feature range count")? as usize,
            ])
        };
        let [vstart, vcount] = range("vertexRange")?;
        let [istart, icount] = range("indexRange")?;
        let roof = b["roofIndexCount"].as_u64().context("Roof prefix")? as usize;
        ensure!(
            vstart == vertex_cursor
                && istart == index_cursor
                && vcount > 0
                && icount > 0
                && icount.is_multiple_of(3)
                && roof > 0
                && roof <= icount
                && roof.is_multiple_of(3),
            "Incomplete canonical ranges"
        );
        ensure!(
            vstart + vcount <= mesh.len() / 28 && istart + icount <= indices.len() / 4,
            "Canonical range overflow"
        );
        ensure!(
            b["id"] == id
                && b["sourceSlot"] == id
                && b["fullWork"].as_u64() == Some(icount as u64)
                && b["roofWork"].as_u64() == Some(roof as u64),
            "Canonical ID/work mismatch"
        );
        let global = b["globalId"].as_str().context("Canonical globalId")?;
        ensure!(
            document["sourceSlots"][global] == id,
            "Canonical source slot mapping mismatch"
        );
        // Outline chunks carry the outline itself, checked by the chunk digest.
        if !outline {
            let source_sha = b["footprintSha256"]
                .as_str()
                .context("Original footprint digest")?;
            ensure!(
                source_sha.len() == 64 && source_sha.bytes().all(|c| c.is_ascii_hexdigit()),
                "Invalid original footprint digest"
            );
        }
        ensure!(
            b["terrainKeys"] == json!([]) && b["detailPieceKeys"] == json!([]),
            "Footprints retain old shard dependencies"
        );
        let floor = b["minHeight"].as_f64().context("Physical floor")?;
        let height = b["renderHeight"].as_f64().context("Physical roof")?;
        ensure!(
            (b["geometricErrorMeters"].as_f64().context("SSE error")? - (height - floor)).abs()
                < 1e-9,
            "LOD error mismatch"
        );
        for v in mesh[vstart * 28..(vstart + vcount) * 28].chunks_exact(28) {
            let values: [f32; 6] = std::array::from_fn(|i| {
                f32::from_le_bytes(v[i * 4..i * 4 + 4].try_into().unwrap())
            });
            let vertex_id = u32::from_le_bytes(v[24..28].try_into().unwrap());
            ensure!(
                vertex_id == id
                    && values.iter().all(|v| v.is_finite())
                    && values[3..].iter().all(|v| (0. ..=1.).contains(v)),
                "Vertex ID/position mismatch"
            );
            let physical = values[1] as f64 / meter_scale(origin + values[2] as f64);
            ensure!(
                (physical - floor).abs() < 0.001 || (physical - height).abs() < 0.001,
                "Relative vertex altitude changed"
            );
        }
        for index in indices[istart * 4..(istart + icount) * 4].chunks_exact(4) {
            let value = u32::from_le_bytes(index.try_into().unwrap()) as usize;
            ensure!(
                (vstart..vstart + vcount).contains(&value),
                "Index crosses canonical footprint"
            );
        }
        for index in indices[istart * 4..(istart + roof) * 4].chunks_exact(4) {
            let value = u32::from_le_bytes(index.try_into().unwrap()) as usize;
            let y =
                f32::from_le_bytes(mesh[value * 28 + 4..value * 28 + 8].try_into().unwrap()) as f64;
            let z = f32::from_le_bytes(mesh[value * 28 + 8..value * 28 + 12].try_into().unwrap())
                as f64;
            ensure!(
                (y / meter_scale(origin + z) - height).abs() < 0.001,
                "Roof-only index references floor"
            );
        }
        ensure!(
            u32::from_le_bytes(
                instances[number * 56 + 52..number * 56 + 56]
                    .try_into()
                    .unwrap()
            ) == id,
            "Candidate source slot mismatch"
        );
        vertex_cursor += vcount;
        index_cursor += icount;
    }
    ensure!(
        vertex_cursor == mesh.len() / 28 && index_cursor == indices.len() / 4,
        "Unused/unowned footprint geometry"
    );
    Ok(ChunkCheck {
        buildings: buildings.len(),
        reservation,
        resident_cpu_bytes,
    })
}

pub fn verify(dataset: &Path) -> Result<()> {
    let started = std::time::Instant::now();
    let manifest = read_json(dataset.join("manifest.json"))?;
    ensure!(
        manifest["buildingRepresentation"] == REPRESENTATION,
        "Expected footprint dataset"
    );
    let mut resources = 0u64;
    let mut appearances = 0u64;
    let mut leaves = 0u64;
    let mut geometry = 0u64;
    let mut leaf_vertices = 0u64;
    let mut leaf_indices = 0u64;
    let mut leaf_geometry = 0u64;
    let mut compressed = 0u64;
    let mut max_cpu = 0u64;
    let mut max_gpu = 0u64;
    let mut max_transient = 0u64;
    let mut max_features = 0u64;
    let mut max_node_cpu = 0u64;
    let mut max_feature_vertices = 0u64;
    let mut total_cpu = 0u64;
    let mut resident_cpu = 0u64;
    let mut reservations: BTreeMap<&str, u64> = CpuReservation::ALL
        .into_iter()
        .map(|kind| (kind.name(), 0))
        .collect();
    let temporary = std::env::temp_dir().join(format!(
        "wgpu-footprint-validation-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    struct Remove(PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _cleanup = Remove(temporary.clone());
    let mut seen = Connection::open(&temporary)?;
    seen.execute_batch("PRAGMA cache_size=-8192; PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; CREATE TABLE seen(gid TEXT PRIMARY KEY) WITHOUT ROWID;")?;
    let transaction = seen.transaction()?;
    for key in page_keys(dataset)? {
        let page = read_json(dataset.join(format!("nodes/{}.json", key.name())))?;
        ensure!(
            page["buildingRepresentation"] == REPRESENTATION && page["details"] == json!([]),
            "Mixed footprint/page contract"
        );
        let mut node_cpu = page["terrain"]["cpuBytes"].as_u64().unwrap_or(0);
        for resource in page["overview"].as_array().context("Overview resources")? {
            let outline = resource.get("outlines").is_some();
            let (mesh, indices, instances, metadata, text) = if outline {
                // Rebuild exactly what the browser will draw, then check that.
                let origin: [f64; 3] = serde_json::from_value(resource["origin"].clone())?;
                let key = resource["key"].as_str().context("Resource key")?;
                let built =
                    footprint_codec::decode(origin, &decoded(dataset, &resource["outlines"])?)
                        .and_then(|buildings| footprint_codec::build(key, origin, &buildings))
                        .map_err(anyhow::Error::msg)?;
                let indices: Vec<u8> = built.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                let metadata: Value = serde_json::from_str(&built.metadata)?;
                let text = built.metadata.len();
                (built.vertices, indices, built.instances, metadata, text)
            } else {
                let text = decoded(dataset, &resource["metadata"])?;
                (
                    decoded(dataset, &resource["mesh"])?,
                    decoded(dataset, &resource["indices"])?,
                    decoded(dataset, &resource["instances"])?,
                    serde_json::from_slice(&text)?,
                    text.len(),
                )
            };
            let check = validate_chunk(
                resource, &mesh, &indices, &instances, &metadata, text, outline,
            )
            .with_context(|| format!("Resource {}", resource["key"]))?;
            let count = check.buildings as u64;
            *reservations.entry(check.reservation.name()).or_default() += 1;
            resident_cpu += check.resident_cpu_bytes;
            appearances += count;
            if key.z == LEAF_Z || resource["detailZoom"] == LEAF_Z {
                leaves += count;
                leaf_vertices += (mesh.len() / 28) as u64;
                leaf_indices += (indices.len() / 4) as u64;
                leaf_geometry += (mesh.len() + indices.len()) as u64;
                for building in metadata["buildings"].as_array().unwrap() {
                    transaction
                        .execute(
                            "INSERT INTO seen VALUES(?1)",
                            params![
                                building["globalId"]
                                    .as_str()
                                    .context("Canonical globalId")?
                            ],
                        )
                        .context("Duplicate canonical across footprint leaf resources")?;
                }
            }
            resources += 1;
            geometry += (mesh.len() + indices.len()) as u64;
            for field in ["mesh", "indices", "instances", "metadata", "outlines"] {
                compressed += resource[field]["compressedByteLength"]
                    .as_u64()
                    .unwrap_or(0);
            }
            let cpu = resource["cpuBytes"].as_u64().unwrap();
            node_cpu += cpu;
            total_cpu += cpu;
            max_cpu = max_cpu.max(cpu);
            max_gpu = max_gpu.max(resource["gpuBytes"].as_u64().unwrap());
            max_transient = max_transient.max(resource["transientBytes"].as_u64().unwrap());
            max_features = max_features.max(count);
            max_feature_vertices =
                max_feature_vertices.max(resource["maxFeatureVertexCount"].as_u64().unwrap_or(0));
        }
        max_node_cpu = max_node_cpu.max(node_cpu);
    }
    transaction.commit()?;
    ensure!(
        manifest["canonicalBuildings"].as_u64() == Some(leaves),
        "Canonical leaf coverage mismatch"
    );
    let report = json!({"buildingRepresentation":REPRESENTATION,"complete":true,"canonicalLeafBuildings":leaves,"canonicalLeafVertices":leaf_vertices,"canonicalLeafIndices":leaf_indices,"canonicalLeafGeometryBytes":leaf_geometry,"resourceChunks":resources,"buildingAppearances":appearances,"geometryBytes":geometry,"compressedFootprintPayloadBytes":compressed,"maxResourceCpuBytes":max_cpu,"maxResourceGpuBytes":max_gpu,"maxResourceTransientBytes":max_transient,"maxResourceBuildings":max_features,"maxNodeCpuBytes":max_node_cpu,"maxCanonicalFootprintVertices":max_feature_vertices,"cpuReservationChunks":reservations,"totalResourceCpuBytes":total_cpu,"totalResidentCpuBytes":resident_cpu,"elapsedSeconds":started.elapsed().as_secs_f64(),"peakResidentBytes":peak_resident_bytes()});
    write_json(dataset.join("footprint-validation-report.json"), &report)?;
    let mut quality = read_json(dataset.join("quality.json"))?;
    // Keep source V2 grounding failures as provenance, not as a claim that the
    // new relative-footprint generator discarded those canonical geometries.
    if quality["legacyV2DetailedCanonicalBuildings"].is_null() {
        quality["legacyV2DetailedCanonicalBuildings"] =
            quality["detailedCanonicalBuildings"].clone();
        quality["sourceSkipReasons"] = quality["skipReasons"].clone();
    }
    quality["detailedCanonicalBuildings"] = json!(leaves);
    quality["skipReasons"] = json!({});
    write_json(dataset.join("quality.json"), &quality)?;
    println!(
        "Verified {resources} resources, {leaves} complete canonical footprints, {appearances} appearances; CPU reservations {reservations:?}, {total_cpu} bytes ({resident_cpu} resident)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: Key = Key {
        z: 13,
        x: 7000,
        y: 3000,
    };

    fn at(x: f64, y: f64) -> Building {
        let tiles = f64::from(1u32 << LEAF_Z);
        let (cx, cy) = (
            (f64::from(KEY.x) + x) / tiles,
            (f64::from(KEY.y) + y) / tiles,
        );
        Building {
            gid: String::new(),
            bounds: [cx, cy, cx, cy],
            geometry: Vec::new(),
            properties: Value::Null,
            detail_keys: Vec::new(),
            terrain_keys: Vec::new(),
            source_key: String::new(),
            area: 0.,
        }
    }

    #[test]
    fn leaf_order_reads_fewer_buildings_for_a_small_view_than_north_south_strips() {
        const SIDE: usize = 128;
        const CHUNK: usize = 384;
        const VIEW: usize = 20;
        let cells = |order: &dyn Fn(&Building) -> u64| {
            let mut grid: Vec<_> = (0..SIDE)
                .flat_map(|row| {
                    (0..SIDE).map(move |col| {
                        (
                            col,
                            row,
                            at(
                                (col as f64 + 0.5) / SIDE as f64,
                                (row as f64 + 0.5) / SIDE as f64,
                            ),
                        )
                    })
                })
                .collect();
            grid.sort_by_key(|(_, _, building)| order(building));
            grid.chunks(CHUNK)
                .map(|chunk| {
                    let range = |pick: fn(&(usize, usize, Building)) -> usize| {
                        (
                            chunk.iter().map(pick).min().unwrap(),
                            chunk.iter().map(pick).max().unwrap(),
                        )
                    };
                    (range(|c| c.0), range(|c| c.1), chunk.len())
                })
                .collect::<Vec<_>>()
        };
        // A chunk's x span, y span and building count.
        type Span = ((usize, usize), (usize, usize), usize);
        // Buildings downloaded for every view window: all chunks touching it.
        let fetched = |chunks: &[Span]| {
            let mut total = 0;
            for x in (0..=SIDE - VIEW).step_by(4) {
                for y in (0..=SIDE - VIEW).step_by(4) {
                    total += chunks
                        .iter()
                        .filter(|(cx, cy, _)| {
                            cx.0 < x + VIEW && cx.1 >= x && cy.0 < y + VIEW && cy.1 >= y
                        })
                        .map(|chunk| chunk.2)
                        .sum::<usize>();
                }
            }
            total
        };
        let hilbert = fetched(&cells(&|b| hilbert_order(b, KEY)));
        let strips = fetched(&cells(&|b| {
            (b.bounds[0] * 1e9) as u64 * 1_000_000_000 + (b.bounds[1] * 1e9) as u64
        }));
        assert!(
            hilbert * 4 < strips * 3,
            "hilbert {hilbert} vs strips {strips}"
        );
        assert_eq!(hilbert_order(&at(0., 0.), KEY), 0);
    }

    #[test]
    fn metadata_numbers_keep_only_meaningful_digits() {
        assert_eq!(round_sig(2.7763147260939647e-5, 9), 2.77631473e-5);
        assert_eq!(round_sig(0., 9), 0.);
        assert_eq!(round_sig(-123.456789, 3), -123.);
        assert!(round_sig(f64::NAN, 9).is_nan());
    }

    fn ring(points: &[[f64; 2]]) -> LineString<f64> {
        let [ox, _, oy] = KEY.origin();
        let scale = meter_scale(oy);
        LineString(
            points
                .iter()
                .map(|p| Coord {
                    x: ox + p[0] * scale,
                    y: oy + p[1] * scale,
                })
                .collect(),
        )
    }
    fn fixture(polygons: Vec<Polygon<f64>>) -> Building {
        let geometry = MultiPolygon(polygons);
        let rect = geometry.bounding_rect().unwrap();
        Building {
            gid: "way/original".into(),
            bounds: [rect.min().x, rect.min().y, rect.max().x, rect.max().y],
            geometry: serde_json::to_vec(&geojson::Geometry::from(&geometry)).unwrap(),
            properties: json!({"renderHeight":23.,"minHeight":3.,"source":"OSM height"}),
            detail_keys: vec!["old-shard-whole".into()],
            terrain_keys: vec!["old-terrain".into()],
            source_key: "old-source".into(),
            area: geometry.unsigned_area() / meter_scale(KEY.origin()[2]).powi(2),
        }
    }
    fn assert_roof_area_and_boundary(building: &Building) {
        let original = original_geometry(&building.geometry).unwrap();
        let mesh = footprint_mesh(building, KEY, 17).unwrap();
        let xyz = |i: usize| -> [f64; 3] {
            std::array::from_fn(|axis| {
                f32::from_le_bytes(
                    mesh.vertices[i * 28 + axis * 4..i * 28 + axis * 4 + 4]
                        .try_into()
                        .unwrap(),
                ) as f64
            })
        };
        let area: f64 = mesh.indices[..mesh.roof]
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [xyz(t[0] as usize), xyz(t[1] as usize), xyz(t[2] as usize)];
                ((b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0])).abs() / 2.
            })
            .sum();
        assert!(
            (area - original.unsigned_area()).abs() / original.unsigned_area() < 1e-5,
            "Roof changed original polygon area"
        );
        for polygon in &original.0 {
            for r in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
                for p in &r.0 {
                    let [ox, _, oy] = KEY.origin();
                    assert!(
                        (0..mesh.vertices.len() / 28).any(|i| {
                            let v = xyz(i);
                            ((v[0] + ox - p.x).hypot(v[2] + oy - p.y)) / meter_scale(p.y) < 0.001
                        }),
                        "Original ring vertex lost"
                    );
                }
            }
        }
        for v in mesh.vertices.chunks_exact(28) {
            assert_eq!(u32::from_le_bytes(v[24..28].try_into().unwrap()), 17);
        }
        assert!(
            mesh.indices
                .iter()
                .all(|i| (*i as usize) < mesh.vertices.len() / 28)
        );
    }
    #[test]
    fn l_and_u_original_concave_outlines_remain() {
        for points in [
            vec![
                [0., 0.],
                [4., 0.],
                [4., 1.],
                [1., 1.],
                [1., 4.],
                [0., 4.],
                [0., 0.],
            ],
            vec![
                [0., 0.],
                [4., 0.],
                [4., 4.],
                [3., 4.],
                [3., 1.],
                [1., 1.],
                [1., 4.],
                [0., 4.],
                [0., 0.],
            ],
        ] {
            assert_roof_area_and_boundary(&fixture(vec![Polygon::new(ring(&points), vec![])]));
        }
    }
    #[test]
    fn courtyard_hole_and_multipart_roof_prefix_are_complete() {
        let exterior = ring(&[[0., 0.], [10., 0.], [10., 10.], [0., 10.], [0., 0.]]);
        let hole = ring(&[[3., 3.], [3., 7.], [7., 7.], [7., 3.], [3., 3.]]);
        let annex = ring(&[[20., 0.], [22., 0.], [22., 2.], [20., 2.], [20., 0.]]);
        let building = fixture(vec![
            Polygon::new(exterior, vec![hole]),
            Polygon::new(annex, vec![]),
        ]);
        assert_roof_area_and_boundary(&building);
        let mesh = footprint_mesh(&building, KEY, 1).unwrap();
        // All 12 original ring edges retain independent exterior/interior walls.
        assert_eq!(mesh.indices.len() - mesh.roof, 12 * 6);
        for index in &mesh.indices[..mesh.roof] {
            let v = &mesh.vertices[*index as usize * 28..(*index as usize + 1) * 28];
            let height = f32::from_le_bytes(v[4..8].try_into().unwrap()) as f64;
            let z = f32::from_le_bytes(v[8..12].try_into().unwrap()) as f64 + KEY.origin()[2];
            assert!((height / meter_scale(z) - 23.).abs() < 0.001);
        }
    }
    #[test]
    fn complete_feature_chunks_keep_exact_ids_ranges_and_reject_corruption() {
        let out =
            std::env::temp_dir().join(format!("wgpu-footprint-chunks-{}", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        let db = db_open(Path::new(":memory:")).unwrap();
        let building = fixture(vec![Polygon::new(
            ring(&[
                [0., 0.],
                [4., 0.],
                [4., 1.],
                [1., 1.],
                [1., 4.],
                [0., 4.],
                [0., 0.],
            ]),
            vec![],
        )]);
        for i in 0..1030 {
            let [w, n, e, s] = building.bounds;
            db.execute("INSERT INTO buildings(gid,x,y,west,north,east,south,height,area,geometry,properties) VALUES(?1,?2,?3,?4,?5,?6,?7,23,7,?8,?9)",params![format!("way/{i:05}"),KEY.x,KEY.y,w,n,e,s,building.geometry,serde_json::to_vec(&building.properties).unwrap()]).unwrap();
        }
        let resources = overview(&db, &out, KEY, MAX_FEATURES, false).unwrap();
        assert_eq!(resources.len(), 2);
        assert_eq!(
            resources
                .iter()
                .map(|r| r["instanceCount"].as_u64().unwrap())
                .sum::<u64>(),
            1030
        );
        for resource in resources {
            let mesh = decoded(&out, &resource["mesh"]).unwrap();
            let indices = decoded(&out, &resource["indices"]).unwrap();
            let instances = decoded(&out, &resource["instances"]).unwrap();
            let text = decoded(&out, &resource["metadata"]).unwrap().len();
            let mut metadata: Value =
                serde_json::from_slice(&decoded(&out, &resource["metadata"]).unwrap()).unwrap();
            let check = validate_chunk(
                &resource, &mesh, &indices, &instances, &metadata, text, false,
            )
            .unwrap();
            assert_eq!(check.reservation, CpuReservation::Resident);
            // The reservation is exactly what a decoded chunk can keep.
            let mut short = resource.clone();
            short["cpuBytes"] = json!(resource["cpuBytes"].as_u64().unwrap() - 1);
            let error = validate_chunk(&short, &mesh, &indices, &instances, &metadata, text, false)
                .err()
                .unwrap();
            assert!(error.to_string().contains("below the resident bound"));
            // Earlier generators' larger reservations still verify; any other
            // value above the bound is not one a generator wrote.
            let (vertices, index_count, buildings) =
                (mesh.len() / 28, indices.len() / 4, instances.len() / 56);
            for (cpu, kind) in [
                (
                    check.resident_cpu_bytes as usize
                        + vertices * 28
                        + index_count * 4
                        + buildings * 104,
                    Some(CpuReservation::ResidentWithAnchored),
                ),
                (
                    (mesh.len() + indices.len()) * 4 + instances.len() + text * 4 + buildings * 512,
                    Some(CpuReservation::Legacy),
                ),
                (check.resident_cpu_bytes as usize + 1, None),
                (64 * 1024 * 1024, None),
            ] {
                let mut old = resource.clone();
                old["cpuBytes"] = json!(cpu);
                let result =
                    validate_chunk(&old, &mesh, &indices, &instances, &metadata, text, false);
                assert_eq!(result.ok().map(|c| c.reservation), kind, "{cpu}");
            }
            // Chunk metadata carries no unread fields and no f64 digit noise.
            let first = &metadata["buildings"][0];
            assert!(first.get("center").is_none());
            assert!(first["footprintSha256"].is_string());
            assert!(first["bounds"].as_array().unwrap().iter().all(|v| {
                let value = v.as_f64().unwrap();
                value == round_sig(value, 9)
            }));
            assert_eq!(first["areaMeters2"], json!(7.));
            let mut cross_feature = indices.clone();
            let next_vertex = metadata["buildings"][1]["vertexRange"][0].as_u64().unwrap() as u32;
            cross_feature[..4].copy_from_slice(&next_vertex.to_le_bytes());
            assert!(
                validate_chunk(
                    &resource,
                    &mesh,
                    &cross_feature,
                    &instances,
                    &metadata,
                    text,
                    false
                )
                .is_err()
            );
            let mut missing_range = metadata.clone();
            missing_range["buildings"][0]["indexRange"][1] = json!(3);
            assert!(
                validate_chunk(
                    &resource,
                    &mesh,
                    &indices,
                    &instances,
                    &missing_range,
                    text,
                    false
                )
                .is_err()
            );
            metadata["buildings"][0]["roofIndexCount"] = json!(0);
            assert!(
                validate_chunk(
                    &resource, &mesh, &indices, &instances, &metadata, text, false
                )
                .is_err()
            );
        }
        fs::remove_dir_all(out).unwrap();
    }
    #[test]
    fn an_earlier_generator_reservation_must_still_cover_the_resident_bound() {
        // One small building: the legacy formula reserves less than a decoded
        // chunk keeps today, so the chunk needs regenerating.
        let (vertices, indices, buildings, metadata) = (8, 36, 1, 300);
        let resident =
            footprint_codec::resident_cpu_bytes(vertices, indices, buildings, metadata) as u64;
        let legacy = ((vertices * 28 + indices * 4) * 4 + 56 + metadata * 4 + 512) as u64;
        assert!(legacy < resident);
        let error = CpuReservation::of(legacy, vertices, indices, buildings, metadata)
            .err()
            .unwrap();
        assert!(error.to_string().contains("below the resident bound"));
        assert_eq!(
            CpuReservation::of(resident, vertices, indices, buildings, metadata).unwrap(),
            (CpuReservation::Resident, resident)
        );
        // A large chunk's legacy reservation is above the bound and accepted.
        let (vertices, indices, buildings, metadata) = (12_852, 16_872, 204, 40_000);
        let legacy = ((vertices * 28 + indices * 4) * 4 + buildings * 568 + metadata * 4) as u64;
        assert_eq!(
            CpuReservation::of(legacy, vertices, indices, buildings, metadata)
                .unwrap()
                .0,
            CpuReservation::Legacy
        );
    }
    #[test]
    fn outline_chunks_rebuild_the_packed_chunk_counts_and_pass_validation() {
        let root = std::env::temp_dir().join(format!("wgpu-outline-chunks-{}", std::process::id()));
        let db = db_open(Path::new(":memory:")).unwrap();
        let building = fixture(vec![Polygon::new(
            ring(&[
                [0., 0.],
                [4., 0.],
                [4., 1.],
                [1., 1.],
                [1., 4.],
                [0., 4.],
                [0., 0.],
            ]),
            vec![],
        )]);
        for i in 0..400 {
            let [w, n, e, s] = building.bounds;
            db.execute("INSERT INTO buildings(gid,x,y,west,north,east,south,height,area,geometry,properties) VALUES(?1,?2,?3,?4,?5,?6,?7,23,7,?8,?9)",params![format!("gis/{i}"),KEY.x,KEY.y,w,n,e,s,building.geometry,serde_json::to_vec(&building.properties).unwrap()]).unwrap();
        }
        let [packed_out, outline_out] = ["packed", "outline"].map(|name| root.join(name));
        for dir in [&packed_out, &outline_out] {
            fs::create_dir_all(dir).unwrap();
        }
        let packed = overview(&db, &packed_out, KEY, REFRESH_FEATURES, false).unwrap();
        let outlines = overview(&db, &outline_out, KEY, REFRESH_FEATURES, true).unwrap();
        assert_eq!(packed.len(), outlines.len());
        for (packed, outline) in packed.iter().zip(&outlines) {
            for field in [
                "key",
                "instanceCount",
                "vertexCount",
                "indexCount",
                "work",
                "gpuBytes",
            ] {
                assert_eq!(packed[field], outline[field], "{field}");
            }
            assert!(outline.get("mesh").is_none() && outline.get("metadata").is_none());
            let origin: [f64; 3] = serde_json::from_value(outline["origin"].clone()).unwrap();
            let key = outline["key"].as_str().unwrap();
            let bytes = decoded(&outline_out, &outline["outlines"]).unwrap();
            let built = footprint_codec::build(
                key,
                origin,
                &footprint_codec::decode(origin, &bytes).unwrap(),
            )
            .unwrap();
            let indices: Vec<u8> = built.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            assert_eq!(indices, decoded(&packed_out, &packed["indices"]).unwrap());
            let metadata: Value = serde_json::from_str(&built.metadata).unwrap();
            validate_chunk(
                outline,
                &built.vertices,
                &indices,
                &built.instances,
                &metadata,
                built.metadata.len(),
                true,
            )
            .unwrap();
            assert!(
                validate_chunk(
                    outline,
                    &built.vertices,
                    &indices,
                    &built.instances,
                    &metadata,
                    built.metadata.len(),
                    false
                )
                .is_err()
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn relative_extrusion_is_independent_of_ground_lod() {
        let building = fixture(vec![Polygon::new(
            ring(&[[0., 0.], [4., 0.], [4., 4.], [0., 4.], [0., 0.]]),
            vec![],
        )]);
        let mesh = footprint_mesh(&building, KEY, 1).unwrap();
        let floor_vertices = mesh
            .vertices
            .chunks_exact(28)
            .filter(|v| {
                let y = f32::from_le_bytes(v[4..8].try_into().unwrap()) as f64;
                let z = f32::from_le_bytes(v[8..12].try_into().unwrap()) as f64 + KEY.origin()[2];
                (y / meter_scale(z) - 3.).abs() < 0.001
            })
            .count();
        assert_eq!(floor_vertices, 8);
        assert!(
            mesh.vertices
                .chunks_exact(28)
                .all(|v| f32::from_le_bytes(v[4..8].try_into().unwrap()) < 1e-5)
        );
    }
}

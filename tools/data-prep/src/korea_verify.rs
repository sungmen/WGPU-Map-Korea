//! Complete national V2 validation with bounded buffers and disk-backed IDs.
use crate::{
    common::*,
    korea::{GroundCache, meter_scale, peak_resident_bytes},
};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};
const MAX_PAYLOAD: usize = 4 * 1024 * 1024;
const GRID: usize = 129;
#[derive(Default)]
struct Stats {
    pages: u64,
    payloads: u64,
    compressed: u64,
    decoded: u64,
    terrain_indices: u64,
    detail_vertices: u64,
    instances: u64,
    contacts: u64,
    max_error: f64,
    contact_errors: u64,
    examples: Vec<Value>,
}
fn relative(root: &Path, url: &str) -> Result<PathBuf> {
    ensure!(
        Path::new(url)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        "Invalid dataset path"
    );
    let path = root.join(url).canonicalize()?;
    ensure!(path.starts_with(root), "Dataset symlink escapes root");
    Ok(path)
}
fn digest_file(path: &Path) -> Result<(u64, String)> {
    let mut file = fs::File::open(path)?;
    let mut buffer = [0u8; 65536];
    let mut bytes = 0u64;
    let mut hash = Sha256::new();
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        hash.update(&buffer[..n]);
    }
    Ok((bytes, format!("{:x}", hash.finalize())))
}
fn bounded_file(path: &Path, expected: Option<u64>, limit: usize) -> Result<Vec<u8>> {
    let size = fs::metadata(path)?.len();
    ensure!(
        size <= limit as u64 && expected.is_none_or(|v| v == size),
        "File length exceeds declared/bounded limit: {}",
        path.display()
    );
    let mut bytes = Vec::with_capacity(size as usize);
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == size, "File changed while reading");
    Ok(bytes)
}
fn control_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&bounded_file(
        path,
        None,
        MAX_PAYLOAD,
    )?)?)
}
fn payload(root: &Path, descriptor: &Value, stats: &mut Stats) -> Result<Vec<u8>> {
    let path = relative(root, descriptor["url"].as_str().context("Payload URL")?)?;
    let expected = descriptor["byteLength"]
        .as_u64()
        .context("Payload decoded length")? as usize;
    ensure!(
        expected > 0 && expected <= MAX_PAYLOAD,
        "Payload exceeds decoded 4 MiB limit: {}",
        path.display()
    );
    let expected_compressed = descriptor["compressedByteLength"]
        .as_u64()
        .context("Compressed length")?;
    let compressed = bounded_file(&path, Some(expected_compressed), MAX_PAYLOAD + 65536)?;
    ensure!(
        compressed.len() as u64
            == descriptor["compressedByteLength"]
                .as_u64()
                .context("Compressed length")?
            && sha(&compressed) == descriptor["sha256"],
        "Compressed integrity mismatch: {}",
        path.display()
    );
    let mut raw = Vec::with_capacity(expected);
    GzDecoder::new(compressed.as_slice())
        .take(expected as u64 + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() == expected && sha(&raw) == descriptor["uncompressedSha256"],
        "Decoded integrity mismatch: {}",
        path.display()
    );
    stats.payloads += 1;
    stats.compressed += compressed.len() as u64;
    stats.decoded += raw.len() as u64;
    Ok(raw)
}
fn f32_at(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn mesh(bytes: &[u8], indices: Option<&[u8]>, ids: &BTreeMap<u32, Value>) -> Result<()> {
    ensure!(
        !bytes.is_empty() && bytes.len().is_multiple_of(28),
        "Mesh vertex alignment"
    );
    for vertex in bytes.chunks_exact(28) {
        let values: [f32; 6] = std::array::from_fn(|i| f32_at(vertex, i * 4));
        ensure!(
            values.iter().all(|v| v.is_finite())
                && values[3..].iter().all(|v| (0. ..=1.).contains(v)),
            "Non-finite vertex/color"
        );
        let id = u32::from_le_bytes(vertex[24..28].try_into().unwrap());
        ensure!(
            id < 1024
                && (if ids.is_empty() {
                    id == 0
                } else {
                    ids.contains_key(&id)
                }),
            "Mesh feature ID does not match metadata"
        );
    }
    if let Some(indices) = indices {
        ensure!(
            !indices.is_empty() && indices.len().is_multiple_of(12),
            "Incomplete indexed terrain"
        );
        ensure!(
            indices
                .chunks_exact(4)
                .all(|b| (u32::from_le_bytes(b.try_into().unwrap()) as usize) < bytes.len() / 28),
            "Terrain index outside vertex buffer"
        );
    } else {
        ensure!(bytes.len().is_multiple_of(84), "Incomplete mesh triangles");
        for triangle in bytes.chunks_exact(84) {
            ensure!(
                triangle[24..28] == triangle[52..56] && triangle[24..28] == triangle[80..84],
                "Triangle crosses feature IDs"
            );
        }
    }
    Ok(())
}
fn metadata(
    root: &Path,
    resource: &Value,
    stats: &mut Stats,
) -> Result<(Value, BTreeMap<u32, Value>)> {
    let raw = payload(root, &resource["metadata"], stats)?;
    let metadata: Value = serde_json::from_slice(&raw)?;
    ensure!(
        metadata["key"] == resource["key"] && metadata["origin"] == resource["origin"],
        "Metadata resource identity"
    );
    let mut ids = BTreeMap::new();
    for building in metadata["buildings"]
        .as_array()
        .context("Building metadata array")?
    {
        let id = building["id"].as_u64().context("Feature ID")? as u32;
        ensure!(
            id > 0 && ids.insert(id, building.clone()).is_none(),
            "Duplicate/invalid feature ID"
        );
    }
    Ok((metadata, ids))
}
fn origin(resource: &Value) -> Result<[f64; 3]> {
    let array = resource["origin"].as_array().context("Origin")?;
    ensure!(array.len() == 3, "Origin shape");
    Ok([
        array[0].as_f64().context("Origin X")?,
        array[1].as_f64().context("Origin Y")?,
        array[2].as_f64().context("Origin Z")?,
    ])
}
fn contact(stats: &mut Stats, error: f64, key: &Value, id: &Value) {
    stats.contacts += 1;
    stats.max_error = stats.max_error.max(error);
    if error > 0.005 {
        stats.contact_errors += 1;
        if stats.examples.len() < 20 {
            stats
                .examples
                .push(json!({"key":key,"globalId":id,"errorMeters":error}));
        }
    }
}
fn detail(
    root: &Path,
    resource: &Value,
    db: &Connection,
    cache: &mut GroundCache<'_>,
    stats: &mut Stats,
) -> Result<()> {
    let (metadata, ids) = metadata(root, resource, stats)?;
    ensure!(
        ids.len() <= 900
            && ids.keys().all(|id| *id < 1024)
            && ids.len() as u64 == resource["buildingCount"],
        "Detail count bound"
    );
    let key = resource["key"].as_str().context("Detail key")?;
    let resource_origin = origin(resource)?;
    for building in metadata["buildings"].as_array().unwrap() {
        let gid = building["globalId"].as_str().context("Canonical ID")?;
        let (expected_keys, expected_terrain, properties): (String, String, Vec<u8>) = db
            .prepare_cached(
                "SELECT detail_keys,terrain_keys,properties FROM buildings WHERE gid=?1",
            )?
            .query_row([gid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let expected_keys: Value = serde_json::from_str(&expected_keys)?;
        let expected_terrain: Value = serde_json::from_str(&expected_terrain)?;
        let properties: Value = serde_json::from_slice(&properties)?;
        ensure!(
            expected_keys == building["detailPieceKeys"]
                && expected_terrain == building["terrainKeys"]
                && expected_keys
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == key)),
            "Canonical completion group mismatch"
        );
        for field in ["source", "renderHeight", "minHeight"] {
            ensure!(
                properties[field] == building[field],
                "Source physical height/source changed"
            );
        }
        db.prepare_cached("INSERT INTO seen_piece VALUES(?1,?2)")?
            .execute(params![gid, key])?;
        for terrain in expected_terrain
            .as_array()
            .context("Terrain dependencies")?
        {
            let key = terrain
                .as_str()
                .context("Terrain dependency key")?
                .strip_prefix("terrain:")
                .context("Terrain namespace")?;
            ensure!(
                root.join(format!("nodes/{key}.json")).is_file(),
                "Missing required terrain node"
            );
        }
    }
    let bytes = payload(root, &resource["mesh"], stats)?;
    mesh(&bytes, None, &ids)?;
    ensure!(
        bytes.len() / 28 == resource["vertexCount"].as_u64().context("Vertex count")? as usize,
        "Detail vertex count"
    );
    stats.detail_vertices += (bytes.len() / 28) as u64;
    for vertex in bytes.chunks_exact(28) {
        let id = u32::from_le_bytes(vertex[24..28].try_into().unwrap());
        let building = &ids[&id];
        let x = resource_origin[0] + f32_at(vertex, 0) as f64;
        let z = resource_origin[2] + f32_at(vertex, 8) as f64;
        let y = f32_at(vertex, 4) as f64;
        let scale = meter_scale(z);
        let Some(ground) = cache.sample(x, z)? else {
            stats.contact_errors += 1;
            continue;
        };
        let minimum = building["minHeight"].as_f64().context("Minimum height")?;
        let roof = building["renderHeight"].as_f64().context("Roof height")?;
        let error = (y - ground - minimum * scale)
            .abs()
            .min((y - ground - roof * scale).abs())
            / scale;
        contact(stats, error, &resource["key"], &building["globalId"]);
    }
    Ok(())
}
fn overview(
    root: &Path,
    resource: &Value,
    z: u32,
    cache: &mut GroundCache<'_>,
    stats: &mut Stats,
) -> Result<()> {
    let (metadata, ids) = metadata(root, resource, stats)?;
    let bytes = payload(root, &resource["instances"], stats)?;
    ensure!(
        bytes.len().is_multiple_of(56)
            && bytes.len() / 56 == ids.len()
            && ids.len() as u64 == resource["instanceCount"],
        "Overview count/stride"
    );
    let source_slots = metadata["sourceSlots"]
        .as_object()
        .context("Source slots")?;
    ensure!(source_slots.len() <= 1023, "Source slot budget");
    let sources: BTreeMap<u32, &str> = source_slots
        .iter()
        .map(|(key, value)| {
            Ok((
                value.as_u64().context("Source slot value")? as u32,
                key.as_str(),
            ))
        })
        .collect::<Result<_>>()?;
    ensure!(
        sources.len() == source_slots.len() && sources.keys().copied().eq(1..=sources.len() as u32),
        "Duplicate or noncontiguous source slots"
    );
    let resource_origin = origin(resource)?;
    for (index, instance) in bytes.chunks_exact(56).enumerate() {
        let b = &ids[&((index + 1) as u32)];
        let values: [f32; 12] = std::array::from_fn(|i| f32_at(instance, i * 4));
        let slot = u32::from_le_bytes(instance[52..56].try_into().unwrap());
        ensure!(
            values.iter().all(|v| v.is_finite())
                && values[0] < values[2]
                && values[1] < values[3]
                && (0..4).all(|i| values[4 + i] < values[8 + i])
                && slot > 0
                && slot <= 1023
                && b["sourceSlot"] == slot,
            "Invalid overview wire record"
        );
        let source_key = b["sourceKey"]
            .as_str()
            .context("Overview completion source key")?;
        let source_key = if source_key.is_empty() {
            format!(
                "unavailable:{}",
                b["globalId"].as_str().context("Canonical ID")?
            )
        } else {
            source_key.to_owned()
        };
        ensure!(
            sources.get(&slot).is_some_and(|s| *s == source_key),
            "Source slot points at a different completion group"
        );
        let minimum = b["minHeight"].as_f64().context("Overview minimum height")?;
        let roof = b["renderHeight"].as_f64().context("Overview roof height")?;
        if b["source"] == "unknown" {
            ensure!(minimum == 0. && roof == 1.5, "Unknown marker changed");
        }
        for (corner, (xi, zi)) in [(0, 1), (0, 3), (2, 1), (2, 3)].into_iter().enumerate() {
            let x = resource_origin[0] + values[xi] as f64;
            let y = resource_origin[2] + values[zi] as f64;
            let scale = meter_scale(y);
            if let Some(ground) = cache.sample_at_z(x, y, z)? {
                let floor_error =
                    (values[4 + corner] as f64 - ground - minimum * scale).abs() / scale;
                let roof_error = (values[8 + corner] as f64 - ground - roof * scale).abs() / scale;
                contact(
                    stats,
                    floor_error.max(roof_error),
                    &resource["key"],
                    &b["globalId"],
                );
            } else {
                stats.contact_errors += 1;
            }
        }
    }
    stats.instances += (bytes.len() / 56) as u64;
    Ok(())
}
fn terrain(root: &Path, resource: &Value, stats: &mut Stats) -> Result<()> {
    let vertices = payload(root, &resource["vertices"], stats)?;
    let indices = payload(root, &resource["indices"], stats)?;
    mesh(&vertices, Some(&indices), &BTreeMap::new())?;
    ensure!(
        vertices.len() / 28 == resource["vertexCount"].as_u64().unwrap() as usize
            && indices.len() / 4 == resource["indexCount"].as_u64().unwrap() as usize,
        "Terrain counts"
    );
    stats.terrain_indices += (indices.len() / 4) as u64;
    let ground = payload(root, &resource["ground"], stats)?;
    let valid = payload(root, &resource["validity"], stats)?;
    ensure!(
        ground.len() == GRID * GRID * 4
            && valid.len() == GRID * GRID
            && valid.iter().all(|v| *v <= 1),
        "Ground grid/mask shape"
    );
    for (index, vertex) in vertices.chunks_exact(28).take(GRID * GRID).enumerate() {
        ensure!(
            vertex[4..8] == ground[index * 4..index * 4 + 4],
            "Terrain Y differs from shared ground grid"
        );
    }
    Ok(())
}
fn disk_usage(root: &Path) -> Result<(u64, u64)> {
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() {
            let (b, f) = disk_usage(&path)?;
            bytes += b;
            files += f;
        } else {
            bytes += fs::metadata(path)?.len();
            files += 1;
        }
    }
    Ok((bytes, files))
}
fn cities(db: &Connection, root: &Path, national: bool) -> Result<Value> {
    let regions = [
        ("Seoul", 126.76, 37.41, 127.19, 37.72),
        ("Busan", 128.83, 34.87, 129.32, 35.39),
        ("Daejeon", 127.20, 36.17, 127.61, 36.50),
        ("Gwangju", 126.65, 35.03, 127.02, 35.28),
        ("Jeju", 126.12, 33.11, 126.99, 33.60),
        ("Ulleung", 130.75, 37.43, 131.03, 37.62),
        ("Dokdo", 131.85, 37.22, 131.88, 37.25),
        ("Baengnyeong", 124.60, 37.90, 124.76, 38.03),
    ];
    let mercator = |lon: f64, lat: f64| {
        [
            (lon + 180.) / 360.,
            (1. - (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.)
                .tan()
                .ln()
                / std::f64::consts::PI)
                / 2.,
        ]
    };
    let mut reports = Vec::new();
    let mut cache = GroundCache::new(root);
    for (name, w, s, e, n) in regions {
        let [west, north] = mercator(w, n);
        let [east, south] = mercator(e, s);
        let (count,details):(i64,i64)=db.query_row("SELECT count(*),coalesce(sum(source_key IS NOT NULL),0) FROM buildings WHERE (west+east)/2 BETWEEN ?1 AND ?2 AND (north+south)/2 BETWEEN ?3 AND ?4",params![west,east,north,south],|r|Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(
            !national || (count > 0 && details > 0),
            "Region has no detailed coverage: {name}"
        );
        let x = (west + east) / 2.;
        let y = (north + south) / 2.;
        let sample = cache.sample(x, y)?.map(|v| v / meter_scale(y));
        reports.push(json!({"name":name,"bounds":[w,s,e,n],"canonicalBuildings":count,"detailedBuildings":details,"centerEstimatedGroundMeters":sample,"membership":"bounding-box midpoint test; not administrative totals"}));
    }
    Ok(json!(reports))
}
pub fn verify(dataset: &Path, sources: &Path) -> Result<()> {
    let started = std::time::Instant::now();
    let root = dataset.canonicalize()?;
    let manifest = control_json(&root.join("manifest.json"))?;
    ensure!(manifest["formatVersion"] == 2, "Expected V2 manifest");
    let quality = control_json(&root.join("quality.json"))?;
    let provenance = control_json(&root.join("sources.json"))?;
    let files = provenance["files"].as_array().context("Source list")?;
    for file in files {
        let name = file["file"].as_str().context("Source name")?;
        ensure!(
            Path::new(name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Source name path"
        );
        let path = sources
            .join(if name.ends_with(".pbf") {
                "raw/osm"
            } else {
                "raw/elevation"
            })
            .join(name);
        let (bytes, hash) = digest_file(&path)?;
        ensure!(
            file["bytes"] == bytes && file["sha256"] == hash,
            "Original source integrity mismatch"
        );
    }
    let db =
        Connection::open_with_flags(root.join("index.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA cache_size=-32768;PRAGMA temp_store=FILE;CREATE TEMP TABLE seen_piece(gid TEXT,key TEXT,PRIMARY KEY(gid,key)) WITHOUT ROWID;BEGIN")?;
    let mut stats = Stats::default();
    let mut cache = GroundCache::new(&root);
    let mut queue = manifest["roots"].as_array().context("Roots")?.clone();
    while let Some(stub) = queue.pop() {
        let path = relative(&root, stub["url"].as_str().context("Node URL")?)?;
        let bytes = bounded_file(
            &path,
            Some(stub["pageBytes"].as_u64().context("Node length")?),
            MAX_PAYLOAD,
        )?;
        ensure!(
            bytes.len() as u64 == stub["pageBytes"].as_u64().context("Node length")?
                && sha(&bytes) == stub["pageSha256"],
            "Node integrity mismatch"
        );
        let page: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            page["key"] == stub["key"]
                && page["datasetId"] == manifest["datasetId"]
                && page["origin"] == stub["origin"]
                && page["bounds"] == stub["bounds"],
            "Node identity mismatch"
        );
        let children = page["children"].as_array().context("Children")?;
        ensure!(
            children.is_empty() || children.len() == 4,
            "Hierarchy child count"
        );
        queue.extend(children.iter().cloned());
        if !page["terrain"].is_null() {
            terrain(&root, &page["terrain"], &mut stats)?;
        }
        for resource in page["details"].as_array().context("Details")? {
            detail(&root, resource, &db, &mut cache, &mut stats)?;
        }
        for resource in page["overview"].as_array().context("Overview")? {
            overview(
                &root,
                resource,
                page["z"].as_u64().context("Zoom")? as u32,
                &mut cache,
                &mut stats,
            )?;
        }
        stats.pages += 1;
        if stats.pages.is_multiple_of(1000) {
            println!(
                "Validated pages {}/{}",
                stats.pages, quality["hierarchyNodes"]
            );
        }
    }
    for resource in manifest["subway"].as_array().into_iter().flatten() {
        let bytes = payload(&root, &resource["mesh"], &mut stats)?;
        mesh(&bytes, None, &BTreeMap::new())?;
        ensure!(
            bytes.len() / 28 == resource["vertexCount"].as_u64().context("Subway count")? as usize,
            "Subway vertex count"
        );
    }
    ensure!(
        stats.pages == quality["hierarchyNodes"].as_u64().unwrap()
            && stats.instances == quality["overviewInstancesAllLevels"].as_u64().unwrap()
            && stats.terrain_indices
                == quality["terrainSubmittedIndicesAllLevels"]
                    .as_u64()
                    .unwrap(),
        "National reported totals differ"
    );
    let completed:i64=db.query_row("SELECT count(*) FROM buildings b WHERE source_key IS NOT NULL AND NOT EXISTS(SELECT 1 FROM json_each(b.detail_keys) p WHERE NOT EXISTS(SELECT 1 FROM seen_piece s WHERE s.gid=b.gid AND s.key=p.value))",[],|r|r.get(0))?;
    ensure!(
        completed as u64 == quality["detailedCanonicalBuildings"].as_u64().unwrap(),
        "Missing canonical detail pieces"
    );
    let region_report = cities(
        &db,
        &root,
        quality["preprocessingBounds"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
    )?;
    let (disk_bytes, disk_files) = disk_usage(&root)?;
    let report = json!({"datasetId":manifest["datasetId"],"passed":stats.contact_errors==0,"sourceFiles":files.len(),"pages":stats.pages,"payloads":stats.payloads,"compressedPayloadBytes":stats.compressed,"decodedPayloadBytes":stats.decoded,"terrainIndices":stats.terrain_indices,"detailVertices":stats.detail_vertices,"overviewInstances":stats.instances,"completedCanonicalDetails":completed,"contactsChecked":stats.contacts,"maximumContactErrorMeters":stats.max_error,"contactErrorsOver5mm":stats.contact_errors,"examples":stats.examples,"cityAndIslandCoverage":region_report,"dataDirectoryBytes":disk_bytes,"dataDirectoryFiles":disk_files,"validationElapsedSeconds":started.elapsed().as_secs_f64(),"validationPeakResidentBytes":peak_resident_bytes(),"preprocessingPeakResidentBytes":quality["preprocessingPeakResidentBytes"],"generationElapsedSeconds":null});
    write_json(root.join("validation-report.json"), &report)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    ensure!(
        stats.contact_errors == 0,
        "{} terrain contacts exceed 5 mm; inspect validation-report.json",
        stats.contact_errors
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn triangle_id_mismatch_nonfinite_and_index_escape_are_rejected() {
        let mut wire = Vec::new();
        for _ in 0..3 {
            for v in [0f32, 0., 0., 1., 1., 1.] {
                wire.extend(v.to_le_bytes());
            }
            wire.extend(0u32.to_le_bytes());
        }
        mesh(&wire, None, &BTreeMap::new()).unwrap();
        let mut invalid = wire.clone();
        invalid[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(mesh(&invalid, None, &BTreeMap::new()).is_err());
        let index: Vec<_> = [0u32, 1, 3]
            .into_iter()
            .flat_map(|i| i.to_le_bytes())
            .collect();
        assert!(mesh(&wire, Some(&index), &BTreeMap::new()).is_err());
        let ids = BTreeMap::from([(1, json!({})), (2, json!({}))]);
        for vertex in wire.chunks_exact_mut(28) {
            vertex[24..28].copy_from_slice(&1u32.to_le_bytes());
        }
        mesh(&wire, None, &ids).unwrap();
        wire[52..56].copy_from_slice(&2u32.to_le_bytes());
        assert!(mesh(&wire, None, &ids).is_err());
    }
    #[test]
    fn oversized_sparse_payload_and_page_are_rejected_before_read() {
        let root =
            std::env::temp_dir().join(format!("wgpu-korea-verify-limit-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let path = root.join("oversized.bin.gz");
        let file = fs::File::create(&path).unwrap();
        file.set_len(1024 * 1024 * 1024).unwrap();
        drop(file);
        let descriptor = json!({"url":"oversized.bin.gz","byteLength":4,"compressedByteLength":1024*1024*1024u64,"sha256":"unused","uncompressedSha256":"unused"});
        let mut stats = Stats::default();
        assert!(payload(&root, &descriptor, &mut stats).is_err());
        assert_eq!(stats.payloads, 0);
        assert!(bounded_file(&path, Some(1024 * 1024 * 1024), MAX_PAYLOAD).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

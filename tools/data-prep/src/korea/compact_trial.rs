//! Trial of the compact outline format on an existing packed dataset.
//! Recovers each building's outline from its packed wall quads, re-encodes it
//! compactly, rebuilds the packed buffers and reports size and differences.
use super::footprints::decoded;
use super::*;
use crate::footprint_codec::{self, CodecBuilding};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

fn point(vertices: &[u8], index: u32, origin: [f64; 3]) -> [f64; 2] {
    let at = index as usize * 28;
    let f = |o: usize| f32::from_le_bytes(vertices[at + o..at + o + 4].try_into().unwrap());
    [origin[0] + f(0) as f64, origin[2] + f(8) as f64]
}
fn inside(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}
/// Walls are emitted ring by ring, edge by edge, so consecutive wall quads
/// trace each ring from its first point. A ring inside the current exterior
/// is one of its holes; otherwise it starts a new polygon.
fn outline(vertices: &[u8], indices: &[u32], origin: [f64; 3]) -> Vec<Vec<Vec<[f64; 2]>>> {
    let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut current: Vec<[f64; 2]> = Vec::new();
    for quad in indices.chunks_exact(6) {
        let (a, b) = (
            point(vertices, quad[0], origin),
            point(vertices, quad[1], origin),
        );
        if current.is_empty() {
            current.push(a);
        }
        if b == current[0] {
            rings.push(std::mem::take(&mut current));
        } else {
            current.push(b);
        }
    }
    let mut polygons: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
    for ring in rings {
        let n = ring.len() as f64;
        let mid = [
            ring.iter().map(|p| p[0]).sum::<f64>() / n,
            ring.iter().map(|p| p[1]).sum::<f64>() / n,
        ];
        match polygons.last_mut() {
            Some(polygon) if inside(mid, &polygon[0]) => polygon.push(ring),
            _ => polygons.push(vec![ring]),
        }
    }
    polygons
}
/// The packed roof triangles as point indices of each polygon, so the
/// compact chunk can keep them where earcut on rounded points would differ.
fn packed_roofs(
    vertices: &[u8],
    roof: &[u32],
    origin: [f64; 3],
    polygons: &[Vec<Vec<[f64; 2]>>],
) -> Vec<Option<Vec<u32>>> {
    let mut lookup = std::collections::HashMap::new();
    for (p, polygon) in polygons.iter().enumerate() {
        for (i, point) in polygon.iter().flatten().enumerate() {
            lookup
                .entry((point[0].to_bits(), point[1].to_bits()))
                .or_insert((p, i as u32));
        }
    }
    let mut roofs = vec![Vec::new(); polygons.len()];
    for triangle in roof.chunks_exact(3) {
        let found: Option<Vec<(usize, u32)>> = triangle
            .iter()
            .map(|&v| {
                let q = point(vertices, v, origin);
                lookup.get(&(q[0].to_bits(), q[1].to_bits())).copied()
            })
            .collect();
        match found {
            Some(f) if f.iter().all(|(p, _)| *p == f[0].0) => {
                roofs[f[0].0].extend(f.iter().map(|(_, i)| *i))
            }
            _ => return Vec::new(),
        }
    }
    roofs
        .into_iter()
        .map(|r| (!r.is_empty()).then_some(r))
        .collect()
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
}
fn roof_area(vertices: &[u8], indices: &[u32]) -> f64 {
    indices
        .chunks_exact(3)
        .map(|t| {
            let p = [t[0], t[1], t[2]].map(|i| point(vertices, i, [0.; 3]));
            ((p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]))
                .abs()
                / 2.
        })
        .sum()
}

pub fn run(dataset: &Path, write: Option<&Path>, rebuild: Option<&Path>) -> Result<()> {
    let mut updated = BTreeMap::new();
    let mut invalid_boxes = 0usize;
    let mut seen = BTreeSet::new();
    let mut resources = Vec::new();
    let mut stack = vec![dataset.join("nodes")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "json") {
                let page: Value = serde_json::from_slice(&fs::read(&path)?)?;
                for r in page["overview"].as_array().into_iter().flatten() {
                    if r.get("mesh").is_some()
                        && seen.insert(r["key"].as_str().unwrap_or("").to_owned())
                    {
                        resources.push(r.clone());
                    }
                }
            }
        }
    }
    let (mut old_bytes, mut new_bytes, mut buildings, mut raw_bytes) = (0u64, 0u64, 0usize, 0u64);
    let (
        mut topology_mismatch,
        mut roof_mismatch,
        mut attribute_mismatch,
        mut failed,
        mut area_mismatch,
        mut area_over_1m2,
        mut worse_than_packed,
    ) = (0, 0, 0, 0, 0, 0, 0);
    let (mut max_xz_m, mut max_y_rel, mut max_area_rel, mut max_instance) =
        (0f64, 0f64, 0f64, 0f64);
    let mut decode_time = std::time::Duration::ZERO;
    for resource in &resources {
        let origin: [f64; 3] = serde_json::from_value(resource["origin"].clone())?;
        let key = resource["key"].as_str().context("Resource key")?;
        let mesh = decoded(dataset, &resource["mesh"])?;
        let index_bytes = decoded(dataset, &resource["indices"])?;
        let instances = decoded(dataset, &resource["instances"])?;
        let document: Value = serde_json::from_slice(&decoded(dataset, &resource["metadata"])?)?;
        let indices: Vec<u32> = index_bytes
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        old_bytes += ["mesh", "indices", "instances", "metadata"]
            .iter()
            .map(|k| resource[*k]["compressedByteLength"].as_u64().unwrap_or(0))
            .sum::<u64>();
        let records = document["buildings"].as_array().context("Buildings")?;
        let mut input = Vec::with_capacity(records.len());
        for b in records {
            let [start, count]: [usize; 2] = serde_json::from_value(b["indexRange"].clone())?;
            let roof = b["roofIndexCount"].as_u64().context("Roof count")? as usize;
            input.push(CodecBuilding {
                global_id: b["globalId"].as_str().context("Global ID")?.to_owned(),
                name: b["name"].as_str().map(str::to_owned),
                source: b["source"].as_str().unwrap_or("unknown").to_owned(),
                height: number(&b["height"]),
                levels: number(&b["levels"]),
                min_height: number(&b["minHeight"]).unwrap_or(0.),
                render_height: number(&b["renderHeight"]).context("Render height")?,
                area_meters2: number(&b["areaMeters2"]).unwrap_or(0.),
                building: b["building"].as_str().map(str::to_owned),
                min_height_raw: b["minHeightRaw"].as_str().map(str::to_owned),
                min_height_ignored: b["minHeightIgnored"].as_bool().unwrap_or(false),
                polygons: outline(&mesh, &indices[start + roof..start + count], origin),
                roofs: Vec::new(),
            });
            let building = input.last_mut().unwrap();
            building.roofs = packed_roofs(
                &mesh,
                &indices[start..start + roof],
                origin,
                &building.polygons,
            );
        }
        let compact = match footprint_codec::encode(origin, &input) {
            Ok(bytes) => bytes,
            Err(error) => {
                failed += 1;
                eprintln!("{key}: {error}");
                continue;
            }
        };
        let gz = gzip(&compact, 6)?;
        raw_bytes += compact.len() as u64;
        new_bytes += gz.len() as u64;
        buildings += input.len();
        if let Some(out) = write {
            let path = out.join(format!("{}.bin.gz", key.replace(':', "/")));
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, &gz)?;
        }
        let started = Instant::now();
        let built = match footprint_codec::decode(origin, &compact)
            .and_then(|b| footprint_codec::build(key, origin, &b))
        {
            Ok(built) => built,
            Err(error) => {
                failed += 1;
                eprintln!("{key}: chunk rebuild failed: {error}");
                if failed <= 3 {
                    for (i, b) in input.iter().enumerate() {
                        let single = footprint_codec::encode(origin, std::slice::from_ref(b))
                            .and_then(|bytes| footprint_codec::decode(origin, &bytes));
                        if single
                            .and_then(|d| footprint_codec::build(key, origin, &d))
                            .is_err()
                        {
                            eprintln!(
                                "{key}: rebuild failed: {error}; #{i} {} roof {} rings {:?} first {:?}",
                                b.global_id,
                                records[i]["roofIndexCount"],
                                b.polygons
                                    .iter()
                                    .map(|p| p.iter().map(Vec::len).collect::<Vec<_>>())
                                    .collect::<Vec<_>>(),
                                b.polygons[0][0]
                                    .iter()
                                    .take(8)
                                    .map(|p| [
                                        ((p[0] - b.polygons[0][0][0][0])
                                            / footprint_codec::COORD_STEP)
                                            .round(),
                                        ((p[1] - b.polygons[0][0][0][1])
                                            / footprint_codec::COORD_STEP)
                                            .round()
                                    ])
                                    .collect::<Vec<_>>()
                            );
                        }
                    }
                }
                continue;
            }
        };
        decode_time += started.elapsed();
        let rebuilt: Value = serde_json::from_str(&built.metadata)?;
        if let Some(dir) = rebuild {
            let url = |role: &str| resource[role]["url"].as_str().unwrap().to_owned();
            let index_bytes: Vec<u8> = built.indices.iter().flat_map(|v| v.to_le_bytes()).collect();
            let max_feature = rebuilt["buildings"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|b| b["vertexRange"][1].as_u64())
                .max();
            updated.insert(
                key.to_owned(),
                json!({
                    "mesh": payload(dir, &url("mesh"), &built.vertices)?,
                    "indices": payload(dir, &url("indices"), &index_bytes)?,
                    "instances": payload(dir, &url("instances"), &built.instances)?,
                    "metadata": payload(dir, &url("metadata"), built.metadata.as_bytes())?,
                    "vertexCount": built.vertices.len() / 28, "indexCount": built.indices.len(),
                    "work": built.indices.len(), "maxFeatureVertexCount": max_feature,
                }),
            );
        }
        for (i, (old, new)) in records
            .iter()
            .zip(rebuilt["buildings"].as_array().unwrap())
            .enumerate()
        {
            for field in [
                "globalId",
                "name",
                "source",
                "height",
                "levels",
                "minHeight",
                "renderHeight",
                "areaMeters2",
            ] {
                if old[field] != new[field] && number(&old[field]) != number(&new[field]) {
                    attribute_mismatch += 1;
                    if attribute_mismatch <= 5 {
                        eprintln!("{key} #{i} {field}: {} != {}", old[field], new[field]);
                    }
                }
            }
            let range = |v: &Value| -> (usize, usize, usize) {
                let r: [usize; 2] = serde_json::from_value(v["indexRange"].clone()).unwrap();
                (r[0], r[1], v["roofIndexCount"].as_u64().unwrap() as usize)
            };
            let ((os, oc, oroof), (ns, nc, nroof)) = (range(old), range(new));
            let (a, b) = (
                roof_area(&mesh, &indices[os..os + oroof]),
                roof_area(&built.vertices, &built.indices[ns..ns + nroof]),
            );
            let area_rel = (a - b).abs() / a.max(1e-30);
            let meters2 = (a - b).abs() / crate::terrain_geometry::meter_scale(origin[2]).powi(2);
            if meters2 > 1. {
                area_over_1m2 += 1;
            }
            // The outline's own area, holes subtracted, is the reference.
            let truth: f64 = input[i]
                .polygons
                .iter()
                .map(|p| {
                    p.iter()
                        .enumerate()
                        .map(|(r, ring)| {
                            let a = (0..ring.len())
                                .map(|k| {
                                    let (u, v) = (ring[k], ring[(k + 1) % ring.len()]);
                                    (u[0] - origin[0]) * (v[1] - origin[2])
                                        - (v[0] - origin[0]) * (u[1] - origin[2])
                                })
                                .sum::<f64>()
                                .abs()
                                / 2.;
                            if r == 0 { a } else { -a }
                        })
                        .sum::<f64>()
                })
                .sum();
            let to_m2 = |x: f64| x / crate::terrain_geometry::meter_scale(origin[2]).powi(2);
            if to_m2((b - truth).abs()) > to_m2((a - truth).abs()) + 0.5 {
                worse_than_packed += 1;
                if worse_than_packed <= 0 {
                    eprintln!(
                        "WORSE {key} {}: packed {:.1} m2, compact {:.1} m2, outline {:.1} m2, rings {:?}",
                        old["globalId"],
                        to_m2(a),
                        to_m2(b),
                        to_m2(truth),
                        input[i]
                            .polygons
                            .iter()
                            .map(|p| p.iter().map(Vec::len).collect::<Vec<_>>())
                            .collect::<Vec<_>>()
                    );
                }
            }
            if area_rel > 0.01 && meters2 > 0.5 {
                area_mismatch += 1;
                if area_mismatch <= 5 {
                    eprintln!(
                        "{key} {}: roof area {a:e} vs {b:e} outline {truth:e}, rings {:?}",
                        old["globalId"],
                        input[i]
                            .polygons
                            .iter()
                            .map(|p| p.iter().map(Vec::len).collect::<Vec<_>>())
                            .collect::<Vec<_>>()
                    );
                }
            }
            max_area_rel = max_area_rel.max(area_rel);
            if oroof != nroof {
                roof_mismatch += 1;
            }
            if oc - oroof != nc - nroof {
                topology_mismatch += 1;
                continue;
            }
            // Walls keep their vertex order, so compare them one to one.
            for k in 0..oc - oroof {
                let (vi, vj) = (
                    indices[os + oroof + k] as usize * 28,
                    built.indices[ns + nroof + k] as usize * 28,
                );
                let f = |buf: &[u8], at: usize| {
                    f32::from_le_bytes(buf[at..at + 4].try_into().unwrap()) as f64
                };
                let scale = crate::terrain_geometry::meter_scale(origin[2] + f(&mesh, vi + 8));
                let dx = (f(&mesh, vi) - f(&built.vertices, vj))
                    .abs()
                    .max((f(&mesh, vi + 8) - f(&built.vertices, vj + 8)).abs());
                max_xz_m = max_xz_m.max(dx / scale);
                let y = f(&mesh, vi + 4);
                if y.abs() > 0. {
                    max_y_rel = max_y_rel.max((y - f(&built.vertices, vj + 4)).abs() / y.abs());
                }
            }
        }
        // The runtime's admission checks on each instance box.
        for raw in built.instances.chunks_exact(56) {
            let f = |n: usize| f32::from_le_bytes(raw[n * 4..n * 4 + 4].try_into().unwrap());
            if !(f(0) < f(2) && f(1) < f(3) && (0..4).all(|i| f(i + 4) < f(i + 8))) {
                invalid_boxes += 1;
            }
        }
        if instances.len() == built.instances.len() {
            let scale = crate::terrain_geometry::meter_scale(origin[2]);
            for (a, b) in instances
                .chunks_exact(56)
                .zip(built.instances.chunks_exact(56))
            {
                for k in 0..4 {
                    let f = |buf: &[u8]| {
                        f32::from_le_bytes(buf[k * 4..k * 4 + 4].try_into().unwrap()) as f64
                    };
                    max_instance = max_instance.max((f(a) - f(b)).abs() / scale);
                }
            }
        }
    }
    if let Some(dir) = rebuild {
        rewrite_pages(dir, &updated)?;
    }
    println!(
        "{}",
        json!({
            "chunks": resources.len(), "buildings": buildings, "failedChunks": failed,
            "packedBytes": old_bytes, "compactBytes": new_bytes, "compactRawBytes": raw_bytes,
            "packedBytesPerBuilding": old_bytes as f64 / buildings as f64,
            "compactBytesPerBuilding": new_bytes as f64 / buildings as f64,
            "wallCountMismatch": topology_mismatch, "roofCountMismatch": roof_mismatch, "roofAreaOver1%And0.5m2": area_mismatch, "roofAreaDiffOver1m2": area_over_1m2, "roofWorseThanPackedBy0.5m2": worse_than_packed,
            "attributeMismatches": attribute_mismatch,
            "maxWallOffsetMeters": max_xz_m, "maxWallHeightRelative": max_y_rel,
            "maxRoofAreaRelative": max_area_rel, "maxInstanceBoundsMeters": max_instance,
            "invalidInstanceBoxes": invalid_boxes, "nativeDecodeBuildMs": decode_time.as_secs_f64() * 1000.,
        })
    );
    Ok(())
}

/// Points node pages at the rebuilt chunk files, then refreshes every page
/// digest from the leaves up to the manifest roots.
fn rewrite_pages(dir: &Path, updated: &BTreeMap<String, Value>) -> Result<()> {
    let mut pages = Vec::new();
    let mut stack = vec![dir.join("nodes")];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "json") {
                let page: Value = serde_json::from_slice(&fs::read(&path)?)?;
                pages.push((page["z"].as_u64().context("Page zoom")?, path, page));
            }
        }
    }
    pages.sort_by(|a, b| b.0.cmp(&a.0));
    // The copy is served as its own dataset, named by its folder.
    let dataset_id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("Dataset folder name")?
        .to_owned();
    let mut digests: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let refresh = |children: &mut Value, digests: &BTreeMap<String, (usize, String)>| {
        for child in children.as_array_mut().into_iter().flatten() {
            if let Some((bytes, sha)) = digests.get(child["key"].as_str().unwrap_or("")) {
                child["pageBytes"] = json!(bytes);
                child["pageSha256"] = json!(sha);
            }
        }
    };
    for (_, path, mut page) in pages {
        for r in page["overview"].as_array_mut().into_iter().flatten() {
            if let Some(new) = updated.get(r["key"].as_str().unwrap_or("")) {
                for (field, value) in new.as_object().unwrap() {
                    r[field] = value.clone();
                }
            }
        }
        refresh(&mut page["children"], &digests);
        if page.get("datasetId").is_some() {
            page["datasetId"] = json!(dataset_id);
        }
        let bytes = serde_json::to_vec(&page)?;
        fs::write(&path, &bytes)?;
        digests.insert(
            page["key"].as_str().context("Page key")?.to_owned(),
            (bytes.len(), sha(&bytes)),
        );
    }
    let manifest_path = dir.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    refresh(&mut manifest["roots"], &digests);
    manifest["datasetId"] = json!(dataset_id);
    fs::write(manifest_path, serde_json::to_vec(&manifest)?)?;
    Ok(())
}

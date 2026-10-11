use crate::{common::*, osm};
use anyhow::{Context, Result, ensure};
use geo::orient::Direction;
use geo::{
    Area, BooleanOps, BoundingRect, Centroid, Coord, Geometry, Intersects, LineString,
    MultiPolygon, Orient, Polygon, TriangulateEarcut,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::Path,
};
const MAX_BYTES: usize = 4 * 1024 * 1024;
#[derive(Clone)]
pub struct Record {
    pub properties: Value,
    pub geometry: MultiPolygon<f64>,
    pub bounds: [f64; 4],
    pub center: [f64; 2],
    pub estimated: usize,
}
pub fn meters(raw: &Value) -> Option<f64> {
    let raw = raw.as_str()?;
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^\s*(\d+(?:\.\d+)?)\s*(m|meters?|metres?|ft|feet)?\s*$").unwrap()
    });
    let c = re.captures(raw)?;
    let mut v = c[1].parse::<f64>().ok()?;
    if c.get(2)
        .is_some_and(|v| ["ft", "feet"].contains(&v.as_str().to_lowercase().as_str()))
    {
        v *= 0.3048;
    }
    v.is_finite().then_some(v)
}
pub fn height(properties: &Value) -> Value {
    let registered = properties["height_m"]
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.);
    let levels = properties["building_levels_raw"]
        .as_str()
        .filter(|s| s.parse::<f64>().is_ok() && s.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| *v > 0. && *v <= 150.);
    let (h, source) = if let Some(h) = registered {
        (h, "OSM height")
    } else if let Some(n) = levels {
        (n * 3., "building:levels")
    } else {
        (1.5, "unknown")
    };
    let parsed = meters(&properties["min_height_raw"]);
    let minimum = parsed
        .filter(|v| source != "unknown" && *v < h)
        .unwrap_or(0.);
    json!({"height":if source=="unknown"{None}else{Some(round(h,3))},"renderHeight":h,"source":source,"levels":levels,"minHeight":minimum,"minHeightRaw":properties["min_height_raw"],"minHeightIgnored":!properties["min_height_raw"].is_null()&&(source=="unknown"||parsed.is_none_or(|v|v>=h))})
}
pub fn polygon_from(value: &Value) -> Result<MultiPolygon<f64>> {
    let g: geojson::Geometry = serde_json::from_value(value.clone())?;
    let geometry: Geometry<f64> = (&g).try_into()?;
    let polygon = match geometry {
        Geometry::Polygon(p) => MultiPolygon(vec![p]),
        Geometry::MultiPolygon(p) => p,
        _ => anyhow::bail!("Expected polygon"),
    };
    let valid = polygon.union(&MultiPolygon(vec![]));
    ensure!(valid.unsigned_area().is_finite(), "Non-finite polygon");
    Ok(valid)
}
pub fn project(geometry: &MultiPolygon<f64>, projection: Projection) -> MultiPolygon<f64> {
    MultiPolygon(
        geometry
            .0
            .iter()
            .map(|p| {
                let ring = |r: &LineString<f64>| {
                    LineString(
                        r.0.iter()
                            .map(|c| {
                                let [x, z] = projection.local(c.x, c.y);
                                Coord { x, y: z }
                            })
                            .collect(),
                    )
                };
                Polygon::new(ring(p.exterior()), p.interiors().iter().map(ring).collect())
                    .orient(Direction::Default)
            })
            .collect(),
    )
}
fn bounds(geometry: &MultiPolygon<f64>) -> Result<[f64; 4]> {
    let r = geometry.bounding_rect().context("Empty geometry")?;
    Ok([r.min().x, r.min().y, r.max().x, r.max().y])
}
fn estimated(geometry: &MultiPolygon<f64>) -> usize {
    geometry
        .0
        .iter()
        .map(|p| {
            let n = p.exterior().0.len().saturating_sub(1)
                + p.interiors()
                    .iter()
                    .map(|r| r.0.len().saturating_sub(1))
                    .sum::<usize>();
            (n + 2 * p.interiors().len()).saturating_sub(2) * 120 + n * 240
        })
        .sum()
}
pub fn records(
    source: &Path,
    boundary: &MultiPolygon<f64>,
    projection: Projection,
) -> Result<(Vec<Record>, Value)> {
    let bbox = boundary.bounding_rect().context("Empty boundary")?;
    let mut counts = json!({"registered":0,"estimated":0,"unknown":0,"minHeightIgnored":0,"excludedBuildingPartsNationwide":0});
    let mut records = Vec::new();
    let mut stream = BufReader::new(fs::File::open(source)?).lines();
    ensure!(
        stream
            .next()
            .transpose()?
            .context("Empty feature file")?
            .contains("FeatureCollection"),
        "Expected line-oriented FeatureCollection"
    );
    for line in stream {
        let line = line?;
        let text = line.trim().trim_end_matches(',');
        if text == "]}" {
            break;
        }
        if text.is_empty() {
            continue;
        }
        let f: Value = serde_json::from_str(text)?;
        let props = &f["properties"];
        if props["building_part"].as_str().is_some_and(|v| v != "no") {
            counts["excludedBuildingPartsNationwide"] =
                json!(counts["excludedBuildingPartsNationwide"].as_u64().unwrap() + 1);
            continue;
        }
        // Cheap geographic bounds avoid expensive topology work for other cities.
        let g: geojson::Geometry = serde_json::from_value(f["geometry"].clone())?;
        let raw: Geometry<f64> = (&g).try_into()?;
        if raw.bounding_rect().is_none_or(|r| !r.intersects(&bbox)) {
            continue;
        }
        let geometry = polygon_from(&f["geometry"])?;
        let Some(center) = geometry.centroid() else {
            continue;
        };
        if !boundary.intersects(&center) {
            continue;
        }
        let geometry = project(&geometry, projection);
        if geometry.unsigned_area() < 0.01 {
            continue;
        }
        let h = height(props);
        let key = match h["source"].as_str().unwrap() {
            "OSM height" => "registered",
            "building:levels" => "estimated",
            _ => "unknown",
        };
        counts[key] = json!(counts[key].as_u64().unwrap() + 1);
        if h["minHeightIgnored"] == true {
            counts["minHeightIgnored"] = json!(counts["minHeightIgnored"].as_u64().unwrap() + 1);
        }
        let mut properties = h;
        properties["globalId"] = props["building_id"].clone();
        properties["name"] = props["name"].clone();
        let local_center = projection.local(center.x(), center.y());
        records.push(Record {
            bounds: bounds(&geometry)?,
            estimated: estimated(&geometry),
            geometry,
            properties,
            center: local_center,
        });
    }
    Ok((records, counts))
}
pub fn mesh(record: &Record, id: usize, ground: Option<&Grid>) -> Result<Vec<f32>> {
    let h = record.properties["renderHeight"]
        .as_f64()
        .context("Render height")?;
    let base = record.properties["minHeight"].as_f64().unwrap_or(0.);
    let color = if record.properties["source"] == "unknown" {
        [0.72, 0.77, 0.79]
    } else {
        [0.88, 0.90, 0.91]
    };
    let sample =
        |p: Coord<f64>| -> Result<f64> { ground.map_or(Ok(0.), |g| g.sample(p.x, p.y, true)) };
    let mut mesh = Vec::with_capacity(record.estimated / 4);
    for polygon in &record.geometry.0 {
        for t in polygon.earcut_triangles() {
            let coordinates = [t.v1(), t.v2(), t.v3()];
            let mut points = [[0.; 3]; 3];
            for (i, p) in coordinates.into_iter().enumerate() {
                points[i] = [p.x as f32, (sample(p)? + h) as f32, p.y as f32];
            }
            let a = std::array::from_fn::<_, 3, _>(|i| points[1][i] - points[0][i]);
            let b = std::array::from_fn::<_, 3, _>(|i| points[2][i] - points[0][i]);
            let mut n = normalize([
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]);
            if !n.iter().all(|v| v.is_finite()) {
                continue;
            }
            if n[1] < 0. {
                n = n.map(|v| -v);
            }
            for p in points {
                mesh.extend(p);
                mesh.extend(n);
                mesh.extend(color);
                mesh.push(id as f32);
            }
        }
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            for edge in ring.0.windows(2) {
                let [a, b] = [edge[0], edge[1]];
                let dx = b.x - a.x;
                let dz = b.y - a.y;
                let len = dx.hypot(dz);
                if len < 0.001 {
                    continue;
                }
                let n = [(dz / len) as f32, 0., (-dx / len) as f32];
                let ga = sample(a)?;
                let gb = sample(b)?;
                for (p, y) in [
                    (a, ga + base),
                    (b, gb + base),
                    (b, gb + h),
                    (a, ga + base),
                    (b, gb + h),
                    (a, ga + h),
                ] {
                    mesh.extend([p.x as f32, y as f32, p.y as f32]);
                    mesh.extend(n);
                    mesh.extend(color);
                    mesh.push(id as f32);
                }
            }
        }
    }
    ensure!(
        !mesh.is_empty() && mesh.len() % 30 == 0 && mesh.iter().all(|v| v.is_finite()),
        "Invalid building mesh"
    );
    Ok(mesh)
}
fn split(
    mut records: Vec<Record>,
    key: String,
    depth: usize,
    out: &mut Vec<(String, Vec<Record>)>,
) {
    if records.len() <= 900 && records.iter().map(|r| r.estimated).sum::<usize>() <= MAX_BYTES {
        records.sort_by(|a, b| {
            a.properties["globalId"]
                .as_str()
                .cmp(&b.properties["globalId"].as_str())
        });
        out.push((key, records));
        return;
    }
    if records.len() > 1 && depth < 12 {
        let min = std::array::from_fn::<_, 2, _>(|i| {
            records
                .iter()
                .map(|r| r.center[i])
                .fold(f64::INFINITY, f64::min)
        });
        let max = std::array::from_fn::<_, 2, _>(|i| {
            records
                .iter()
                .map(|r| r.center[i])
                .fold(f64::NEG_INFINITY, f64::max)
        });
        let middle = [(min[0] + max[0]) / 2., (min[1] + max[1]) / 2.];
        let mut quadrants: BTreeMap<usize, Vec<Record>> = BTreeMap::new();
        for r in records.iter() {
            quadrants
                .entry(
                    usize::from(r.center[0] >= middle[0])
                        + 2 * usize::from(r.center[1] >= middle[1]),
                )
                .or_default()
                .push(r.clone());
        }
        if quadrants.len() > 1 {
            for (i, group) in quadrants {
                split(group, format!("{key}-q{i}"), depth + 1, out);
            }
            return;
        }
    }
    records.sort_by(|a, b| {
        a.properties["globalId"]
            .as_str()
            .cmp(&b.properties["globalId"].as_str())
    });
    let mut chunk = Vec::new();
    let mut bytes = 0;
    let mut i = 0;
    for r in records {
        if !chunk.is_empty() && (chunk.len() >= 900 || bytes + r.estimated > MAX_BYTES) {
            out.push((format!("{key}-c{i}"), std::mem::take(&mut chunk)));
            i += 1;
            bytes = 0;
        }
        bytes += r.estimated;
        chunk.push(r);
    }
    if !chunk.is_empty() {
        out.push((format!("{key}-c{i}"), chunk));
    }
}
fn union_bounds(records: &[Value]) -> [f64; 4] {
    [
        records
            .iter()
            .map(|r| r["bounds"][0].as_f64().unwrap())
            .fold(f64::INFINITY, f64::min),
        records
            .iter()
            .map(|r| r["bounds"][1].as_f64().unwrap())
            .fold(f64::INFINITY, f64::min),
        records
            .iter()
            .map(|r| r["bounds"][2].as_f64().unwrap())
            .fold(f64::NEG_INFINITY, f64::max),
        records
            .iter()
            .map(|r| r["bounds"][3].as_f64().unwrap())
            .fold(f64::NEG_INFINITY, f64::max),
    ]
}
fn tile(out: &Path, key: &str, records: &[Record], ground: &Grid) -> Result<Vec<Value>> {
    let mut values = Vec::new();
    let mut metadata = Vec::new();
    for (i, r) in records.iter().enumerate() {
        values.extend(mesh(r, i + 1, Some(ground))?);
        let mut m = r.properties.clone();
        m["id"] = json!(i + 1);
        m["bounds"] = json!(r.bounds.map(|v| round(v, 3)));
        let elevation = ground.sample(r.center[0], r.center[1], true)?;
        m["groundElevation"] = json!(round(elevation, 3));
        m["baseHeight"] = json!(round(elevation + m["minHeight"].as_f64().unwrap(), 3));
        metadata.push(m);
    }
    let max_floats = MAX_BYTES / 120 * 30;
    let parts = values.len().div_ceil(max_floats);
    let mut tiles = Vec::new();
    for (i, v) in values.chunks(max_floats).enumerate() {
        let key = if parts == 1 {
            key.into()
        } else {
            format!("{key}-mesh{i}")
        };
        let ids: HashSet<usize> = v.chunks_exact(10).map(|v| v[9] as usize).collect();
        let buildings: Vec<_> = metadata
            .iter()
            .filter(|m| ids.contains(&(m["id"].as_u64().unwrap() as usize)))
            .cloned()
            .collect();
        let raw = float_bytes(v);
        let compressed = gzip(&raw, 9)?;
        let doc = json!({"origin":ground.projection.origin(),"key":key,"vertexCount":v.len()/10,"buildings":buildings});
        let meta = serde_json::to_vec(&doc)?;
        let meta_compressed = gzip(&meta, 9)?;
        write(out.join(format!("{key}.bin.gz")), &compressed)?;
        write(out.join(format!("{key}.json.gz")), &meta_compressed)?;
        tiles.push(json!({"key":key,"bounds":union_bounds(&buildings),"url":format!("data/buildings/{key}.bin.gz"),"metadataUrl":format!("data/buildings/{key}.json.gz"),"byteLength":raw.len(),"compressedByteLength":compressed.len(),"vertexCount":v.len()/10,"buildingCount":buildings.len(),"sha256":sha(&compressed),"uncompressedSha256":sha(&raw),"metadataSha256":sha(&meta),"metadataCompressedSha256":sha(&meta_compressed),"metadataByteLength":meta.len(),"metadataCompressedByteLength":meta_compressed.len()}));
    }
    Ok(tiles)
}
pub fn seoul(source: &Path, pbf: &Path, out: &Path) -> Result<()> {
    let boundary = osm::boundary(pbf)?;
    let geometry = if boundary.0.len() == 1 {
        geojson::Geometry::from(&boundary.0[0])
    } else {
        geojson::Geometry::from(&boundary)
    };
    let feature = json!({"type":"Feature","geometry":geometry,"properties":{"name":"서울특별시","osmRelationId":2297418,"snapshot":"2026-10-09","source":"© OpenStreetMap contributors / Geofabrik","license":"ODbL 1.0"}});
    write_json(out.join("boundary.geojson"), &feature)?;
    let ground = Grid::load(out, true)?;
    ensure!(
        ground.projection.origin() == Projection::seoul().origin(),
        "Wrong building/ground origin"
    );
    let (records, counts) = records(source, &boundary, ground.projection)?;
    let total = records.len();
    let mut cells: BTreeMap<(i32, i32), Vec<Record>> = BTreeMap::new();
    for record in records {
        cells
            .entry((
                (record.center[0] / 1000.).floor() as i32,
                (record.center[1] / 1000.).floor() as i32,
            ))
            .or_default()
            .push(record);
    }
    let mut groups = Vec::new();
    for ((x, z), records) in cells {
        split(records, format!("{x}_{z}"), 0, &mut groups);
    }
    let mut tiles = Vec::new();
    for (index, (key, records)) in groups.iter().enumerate() {
        for mut t in tile(&out.join("buildings"), key, records, &ground)? {
            t["gpuId"] = json!(2000 + tiles.len());
            tiles.push(t);
        }
        if index % 100 == 0 {
            println!("Building tiles {index}/{}", groups.len());
        }
    }
    let sum = |field: &str| {
        tiles
            .iter()
            .map(|t| t[field].as_u64().unwrap())
            .sum::<u64>()
    };
    let total_bounds = bounds(&boundary)?;
    let catalog = json!({"version":"beta_2","origin":ground.projection.origin(),"snapshot":"2026-10-09","totalBuildings":total,"counts":counts,"bounds":total_bounds,"boundaryUrl":"data/boundary.geojson","osmBoundaryRelationId":2297418,"membershipPolicy":"Repaired footprint centroid covered by the Seoul administrative relation 2297418","buildingPartsIncluded":false,"cellSizeMeters":1000,"maxTileBuildings":900,"maxTileBytes":MAX_BYTES,"source":"© OpenStreetMap contributors / Geofabrik","license":"ODbL 1.0","sourceUrl":"https://download.geofabrik.de/asia/south-korea.html","heightPolicy":"OSM height tag; otherwise valid building:levels × 3 m; otherwise 1.5 m unknown-height display marker. These are not official surveyed heights.","groundPolicy":"Per-vertex fine 30m triangle interpolation; same diagonal as displayed fine terrain (NW-SW-NE / NE-SW-SE). Estimated ground, not surveyed DTM.","boundarySha256":sha(&fs::read(out.join("boundary.geojson"))?),"groundGridSha256":sha(&fs::read(out.join("ground-grid.bin"))?),"groundGridMetadataSha256":sha(&fs::read(out.join("ground-grid.json"))?),"totalVertexCount":sum("vertexCount"),"totalByteLength":sum("byteLength"),"totalCompressedByteLength":sum("compressedByteLength"),"totalMetadataByteLength":sum("metadataByteLength"),"totalMetadataCompressedByteLength":sum("metadataCompressedByteLength"),"metadataCompression":"gzip files","tiles":tiles,"generator":"wgpu-map-data Rust / Earcut"});
    write_json(out.join("buildings-catalog.json"), &catalog)?;
    println!("{} buildings, {} tiles", total, tiles.len());
    Ok(())
}
pub fn local(source: &Path, out: &Path) -> Result<()> {
    let p = Projection::local();
    let [w, s, e, n] = p.bounds(1400.);
    let boundary = MultiPolygon(vec![Polygon::new(
        LineString::from(vec![(w, s), (e, s), (e, n), (w, n), (w, s)]),
        vec![],
    )]);
    let (records, _) = records(source, &boundary, p)?;
    let clip = MultiPolygon(vec![Polygon::new(
        LineString::from(vec![
            (-1100., -1100.),
            (1100., -1100.),
            (1100., 1100.),
            (-1100., 1100.),
            (-1100., -1100.),
        ]),
        vec![],
    )]);
    let mut mesh_values = Vec::new();
    let mut buildings = Vec::new();
    let mut counts = json!({"registered":0,"estimated":0,"unknown":0});
    for mut r in records {
        r.geometry = r.geometry.intersection(&clip);
        if r.geometry.unsigned_area() < 2. {
            continue;
        }
        r.bounds = bounds(&r.geometry)?;
        let id = buildings.len() + 1;
        let start = mesh_values.len();
        mesh_values.extend(mesh(&r, id, None)?);
        if mesh_values.len() == start {
            continue;
        }
        let kind = match r.properties["source"].as_str().unwrap() {
            "OSM height" => "registered",
            "building:levels" => "estimated",
            _ => "unknown",
        };
        counts[kind] = json!(counts[kind].as_u64().unwrap() + 1);
        let polygons: Vec<_> = r
            .geometry
            .0
            .iter()
            .map(|p| {
                std::iter::once(p.exterior())
                    .chain(p.interiors())
                    .map(|r| {
                        r.0.iter()
                            .map(|p| [round(p.x, 2), round(p.y, 2)])
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        buildings.push(json!({"id":id,"source_id":r.properties["globalId"],"name":r.properties["name"],"kind":kind,"height":r.properties["height"],"levels":r.properties["levels"],"bounds":r.bounds.map(|v|round(v,2)),"polygons":polygons,"source":if kind=="registered"{Some("OSM height")}else if kind=="estimated"{Some("levels × 3.0m")}else{None}}));
    }
    write(out.join("scene.bin"), float_bytes(&mesh_values))?;
    write_json(
        out.join("local.json"),
        &json!({"title":"기준역 주변","center":{"lon":p.lon,"lat":p.lat,"osm_station_id":0u64},"extent_m":1100,"snapshot":"2026-10-09","floor_height_m":3.,"buildings":buildings,"counts":counts,"vertices":mesh_values.len()/10,"mercator_units_per_meter":p.scale,"source":"© OpenStreetMap contributors / Geofabrik","license":"ODbL 1.0","projection":"Normalized Web Mercator; X east, Y up, Z south. Flat ground."}),
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn height_policies_and_invalid_minima() {
        assert_eq!(
            height(&json!({"height_m":10,"min_height_raw":"5 ft"}))["minHeight"],
            json!(1.524)
        );
        assert_eq!(
            height(&json!({"building_levels_raw":"3"}))["renderHeight"],
            9.
        );
        assert_eq!(
            height(&json!({"building_levels_raw":"151"}))["height"],
            Value::Null
        );
        assert_eq!(
            height(&json!({"height_m":10,"min_height_raw":"20m"}))["minHeightIgnored"],
            true
        );
        assert!(meters(&json!("-2m")).is_none());
    }
    #[test]
    fn courtyard_roofs_exclude_holes_and_footings_follow_triangles() {
        let polygon = Polygon::new(
            LineString::from(vec![(-1., -1.), (1., -1.), (1., 1.), (-1., 1.), (-1., -1.)]),
            vec![LineString::from(vec![
                (-0.5, -0.5),
                (-0.5, 0.5),
                (0.5, 0.5),
                (0.5, -0.5),
                (-0.5, -0.5),
            ])],
        )
        .orient(Direction::Default);
        let geometry = MultiPolygon(vec![polygon]);
        let record = Record {
            estimated: estimated(&geometry),
            geometry,
            properties: height(&json!({"height_m":10})),
            bounds: [-1., -1., 1., 1.],
            center: [0., 0.],
        };
        let ground = Grid {
            size: 2,
            step: 2.,
            extent: 1.,
            values: vec![0., 0., 0., 8.],
            projection: Projection::seoul(),
        };
        let mesh = mesh(&record, 1, Some(&ground)).unwrap();
        let area: f64 = mesh
            .chunks_exact(30)
            .filter(|t| t[4] > 0.)
            .map(|t| {
                ((t[10] - t[0]) * (t[22] - t[2]) - (t[20] - t[0]) * (t[12] - t[2])).abs() as f64
                    / 2.
            })
            .sum();
        assert!((area - 3.).abs() < 1e-6);
        for v in mesh.chunks_exact(10) {
            let h = ground.sample(v[0] as f64, v[2] as f64, true).unwrap();
            assert!((v[1] as f64 - h).abs() < 1e-6 || (v[1] as f64 - h - 10.).abs() < 1e-6);
        }
    }
    #[test]
    fn coincident_records_keep_tile_count_bounded() {
        let mut output = Vec::new();
        let r = Record {
            geometry: MultiPolygon(vec![]),
            bounds: [0., 0., 1., 1.],
            center: [0., 0.],
            estimated: 120,
            properties: json!({"globalId":"way/1"}),
        };
        split(vec![r; 1801], "a".into(), 0, &mut output);
        assert_eq!(output.len(), 3);
        assert!(output.iter().all(|(_, r)| r.len() <= 900));
    }
}

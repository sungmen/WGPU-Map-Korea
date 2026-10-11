use crate::{common::*, osm};
use anyhow::{Context, Result, ensure};
use osmpbfreader::OsmObj;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
pub fn canonical(line: u8, name: &str) -> String {
    let name = name.trim();
    let replacement = match (line, name) {
        (1 | 4, "서울역") => "서울",
        (2, "을지3가") => "을지로3가",
        (2, "을지4가") => "을지로4가",
        (2, "구로디지털") => "구로디지털단지",
        (4, "미아삼거리") => "미아사거리",
        (4, "총신대입구(이수)") => "총신대입구",
        (4, "당고개역") => "당고개",
        (5, "애오게") => "애오개",
        (5, "동대문운동장") => "동대문역사문화공원",
        (5, "둔촌") => "둔촌동",
        (6, "DMC") => "디지털미디어시티",
        (7, "총신대입구" | "총신대입구(이수)") => "이수",
        (7, "숭실대") => "숭실대입구",
        (7, "신대방") => "신대방삼거리",
        (7, "광명") => "광명사거리",
        _ => name,
    };
    replacement.into()
}
pub fn rows(path: &Path) -> Result<Vec<BTreeMap<String, String>>> {
    let raw = fs::read(path)?;
    let text = if let Ok(s) = std::str::from_utf8(&raw) {
        s.trim_start_matches('\u{feff}').to_owned()
    } else {
        let (s, _, bad) = encoding_rs::EUC_KR.decode(&raw);
        ensure!(!bad, "Invalid CP949 CSV");
        s.into_owned()
    };
    let mut reader = csv::Reader::from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    reader
        .records()
        .map(|r| {
            let r = r?;
            Ok(headers
                .iter()
                .zip(r.iter())
                .map(|(k, v)| (k.trim().into(), v.trim().into()))
                .collect())
        })
        .collect()
}
#[derive(Clone)]
struct PathSegment {
    line: u8,
    way: i64,
    points: Vec<[f64; 2]>,
}
fn distance(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = d[0] * d[0] + d[1] * d[1];
    let t = if len > 0. {
        ((point[0] - a[0]) * d[0] + (point[1] - a[1]) * d[1]) / len
    } else {
        0.
    }
    .clamp(0., 1.);
    (point[0] - a[0] - d[0] * t).hypot(point[1] - a[1] - d[1] * t)
}
fn corridor(point: [f64; 2], line: u8, paths: &[PathSegment]) -> f64 {
    paths
        .iter()
        .filter(|p| p.line == line)
        .flat_map(|p| p.points.windows(2))
        .map(|p| distance(point, p[0], p[1]))
        .fold(f64::INFINITY, f64::min)
}
pub fn clip_segment(a: [f64; 2], b: [f64; 2], extent: f64) -> Option<([f64; 2], [f64; 2])> {
    let dx = b[0] - a[0];
    let dz = b[1] - a[1];
    let mut low: f64 = 0.;
    let mut high: f64 = 1.;
    for (p, q) in [
        (-dx, a[0] + extent),
        (dx, extent - a[0]),
        (-dz, a[1] + extent),
        (dz, extent - a[1]),
    ] {
        if p == 0. {
            if q < 0. {
                return None;
            }
        } else if p < 0. {
            low = low.max(q / p);
        } else {
            high = high.min(q / p);
        }
        if low > high {
            return None;
        }
    }
    Some((
        [a[0] + dx * low, a[1] + dz * low],
        [a[0] + dx * high, a[1] + dz * high],
    ))
}
fn clipped(points: &[[f64; 2]], extent: f64) -> Vec<Vec<[f64; 2]>> {
    let mut result = Vec::new();
    let mut current = Vec::new();
    for edge in points.windows(2) {
        if let Some((a, b)) = clip_segment(edge[0], edge[1], extent) {
            if current
                .last()
                .is_some_and(|p: &[f64; 2]| (p[0] - a[0]).hypot(p[1] - a[1]) > 1e-6)
            {
                result.push(std::mem::take(&mut current));
            }
            if current.is_empty() {
                current.push(a);
            }
            current.push(b);
        } else if !current.is_empty() {
            result.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}
fn length(points: &[[f64; 2]]) -> f64 {
    points
        .windows(2)
        .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
        .sum()
}
fn densify(points: &[[f64; 2]], step: f64) -> Vec<[f64; 2]> {
    let len = length(points);
    let count = (len / step).ceil().max(1.) as usize;
    let mut result = Vec::new();
    let mut segment = 0;
    let mut used = 0.;
    for i in 0..=count {
        let target = len * i as f64 / count as f64;
        while segment + 2 < points.len() {
            let edge = (points[segment + 1][0] - points[segment][0])
                .hypot(points[segment + 1][1] - points[segment][1]);
            if used + edge >= target {
                break;
            }
            used += edge;
            segment += 1;
        }
        let a = points[segment];
        let b = points[segment + 1];
        let edge = (b[0] - a[0]).hypot(b[1] - a[1]);
        let t = if edge > 0. {
            ((target - used) / edge).clamp(0., 1.)
        } else {
            0.
        };
        result.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    result
}
const COLORS: [[f32; 3]; 8] = [
    [0.22, 0.35, 0.90],
    [0.15, 0.78, 0.37],
    [1., 0.55, 0.20],
    [0.20, 0.75, 1.],
    [0.72, 0.42, 1.],
    [0.85, 0.55, 0.26],
    [0.66, 0.74, 0.20],
    [1., 0.38, 0.62],
];
fn triangle(
    mesh: &mut Vec<f32>,
    points: [[f64; 3]; 3],
    normal: [f64; 3],
    color: [f32; 3],
    id: f32,
) {
    for p in points {
        mesh.extend(p.map(|v| v as f32));
        mesh.extend(normal.map(|v| v as f32));
        mesh.extend(color);
        mesh.push(id);
    }
}
fn tube(mesh: &mut Vec<f32>, a: [f64; 3], b: [f64; 3], sides: usize, color: [f32; 3], id: f32) {
    let dx = b[0] - a[0];
    let dz = b[2] - a[2];
    let len = dx.hypot(dz);
    if len < 0.01 {
        return;
    }
    let nx = -dz / len;
    let nz = dx / len;
    let ring = |p: [f64; 3], i: usize| {
        let angle = i as f64 * std::f64::consts::TAU / sides as f64;
        [
            p[0] + nx * 3.5 * angle.cos(),
            p[1] + 3.5 * angle.sin(),
            p[2] + nz * 3.5 * angle.cos(),
        ]
    };
    for i in 0..sides {
        let j = (i + 1) % sides;
        let angle = (i as f64 + 0.5) * std::f64::consts::TAU / sides as f64;
        let n = [nx * angle.cos(), angle.sin(), nz * angle.cos()];
        triangle(mesh, [ring(a, i), ring(b, i), ring(b, j)], n, color, id);
        triangle(mesh, [ring(a, i), ring(b, j), ring(a, j)], n, color, id);
    }
}
fn rail(point: [f64; 2], stations: &[Value], line: u8) -> Result<f64> {
    let mut values: Vec<_> = stations
        .iter()
        .filter(|s| s["line"] == line)
        .map(|s| {
            let x = s["x"].as_f64().unwrap();
            let z = s["z"].as_f64().unwrap();
            (
                (point[0] - x).hypot(point[1] - z),
                s["rail_elevation_m"].as_f64().unwrap(),
            )
        })
        .collect();
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    ensure!(values.len() >= 2, "Not enough station anchors");
    if values[0].0 < 1e-6 {
        return Ok(values[0].1);
    }
    let w0 = 1. / values[0].0.max(1.);
    let w1 = 1. / values[1].0.max(1.);
    Ok((values[0].1 * w0 + values[1].1 * w1) / (w0 + w1))
}
pub fn generate(source: &Path, pbf: &Path, out: &Path, seoul: bool) -> Result<()> {
    let p = if seoul {
        Projection::seoul()
    } else {
        Projection::local()
    };
    let extent = if seoul { 23040. } else { 1800. };
    let grid = if seoul {
        Some(Grid::load(out, true)?)
    } else {
        None
    };
    let (objects, ways) = osm::route_objects(pbf, !seoul)?;
    let mut paths = Vec::new();
    for (id, line) in ways {
        let Some(OsmObj::Way(w)) = objects.get(&osmpbfreader::OsmId::Way(osmpbfreader::WayId(id)))
        else {
            continue;
        };
        if !w
            .tags
            .get("railway")
            .is_some_and(|v| v == "subway" || seoul && v == "light_rail")
        {
            continue;
        }
        let points: Vec<_> = osm::coordinates(w, &objects)?
            .into_iter()
            .map(|v| p.local(v[0], v[1]))
            .collect();
        for points in clipped(&points, extent) {
            if length(&points) >= 1. {
                paths.push(PathSegment {
                    line,
                    way: id,
                    points,
                });
            }
        }
    }
    let coordinates = rows(&source.join("station-coordinates.csv"))?;
    let depths = rows(&source.join("station-depth.csv"))?;
    let keyed =
        |rows: Vec<BTreeMap<String, String>>| -> BTreeMap<(u8, String), BTreeMap<String, String>> {
            rows.into_iter()
                .filter_map(|r| {
                    let line = r.get("호선")?.parse().ok()?;
                    Some(((line, canonical(line, r.get("역명")?)), r))
                })
                .collect()
        };
    let coordinates = keyed(coordinates);
    let depths = keyed(depths);
    let mut nodes = Vec::new();
    if seoul {
        osm::visit(pbf, |obj| {
            if let OsmObj::Node(n) = obj {
                let tags = &n.tags;
                if tags.get("railway").map(|v| v.as_str()) != Some("station") {
                    return Ok(());
                }
                let subway = tags.get("station").is_some_and(|v| v == "subway")
                    || tags.get("subway").is_some_and(|v| v == "yes");
                let network = ["network", "network:en", "operator", "operator:en"]
                    .iter()
                    .filter_map(|key| tags.get(*key))
                    .map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let metro = [
                    "서울교통공사",
                    "Seoul Metro",
                    "수도권 전철",
                    "Seoul Metropolitan Subway",
                ]
                .iter()
                .any(|v| network.contains(v));
                if !subway
                    && (!metro
                        || tags.get("station").is_some_and(|v| v == "train")
                        || tags.get("train").is_some_and(|v| v == "yes"))
                {
                    return Ok(());
                }
                let [x, z] = p.local(n.lon(), n.lat());
                if x.abs().max(z.abs()) <= extent {
                    nodes.push(n);
                }
            }
            Ok(())
        })?;
    }
    let mut stations = Vec::new();
    let mut omissions = Vec::new();
    let mut corrections = Vec::new();
    let mut aliases = Vec::new();
    let keys: std::collections::BTreeSet<_> =
        coordinates.keys().chain(depths.keys()).cloned().collect();
    let origin_ground = depths
        .get(&(5, "기준 지역".into()))
        .and_then(|r| r.get("지반고"))
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(100.3);
    for (line, name) in keys {
        if !(1..=8).contains(&line) || !seoul && line != 5 {
            continue;
        }
        let row = coordinates.get(&(line, name.clone()));
        let Some(depth_row) = depths.get(&(line, name.clone())) else {
            omissions.push(
                json!({"line":line,"name":name,"reason":"official_station_depth_unavailable"}),
            );
            continue;
        };
        let original = row
            .map(|r| -> Result<[f64; 2]> {
                Ok([
                    r.get("경도").context("Longitude column")?.parse()?,
                    r.get("위도").context("Latitude column")?.parse()?,
                ])
            })
            .transpose()?;
        let mut candidates: Vec<_> = nodes
            .iter()
            .filter_map(|n| {
                let names = [
                    "name:ko",
                    "name",
                    "official_name:ko",
                    "official_name",
                    "alt_name:ko",
                    "alt_name",
                    "old_name:ko",
                    "old_name",
                ]
                .iter()
                .filter_map(|k| n.tags.get(*k))
                .flat_map(|v| v.split(';'));
                if !names.into_iter().any(|v| canonical(line, v) == name) {
                    return None;
                }
                let local = p.local(n.lon(), n.lat());
                let distance = corridor(local, line, &paths);
                if distance > 300. {
                    return None;
                }
                let ref_match = n.tags.get("ref").is_some_and(|v| {
                    regex::Regex::new(&format!(r"^{line}\d{{2}}(?:\D|$)"))
                        .unwrap()
                        .is_match(v)
                });
                Some((!ref_match, distance, n.id.0, n))
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let candidate = candidates.first().map(|v| v.3);
        let position = candidate.map(|n| [n.lon(), n.lat()]).or(original);
        let Some([lon, lat]) = position else {
            omissions.push(json!({"line":line,"name":name,"reason":"station_coordinates_unavailable_or_unverified"}));
            continue;
        };
        let [x, z] = p.local(lon, lat);
        if x.abs().max(z.abs()) > extent
            || seoul && candidate.is_none() && corridor([x, z], line, &paths) > 300.
        {
            omissions.push(json!({"line":line,"name":name,"reason":"station_coordinate_not_verified_near_same_line_path"}));
            continue;
        }
        let depth: f64 = depth_row
            .get("선로기준정거장깊이")
            .context("Station depth")?
            .parse()?;
        ensure!(depth.is_finite(), "Invalid station depth");
        let rail = if let Some(g) = &grid {
            g.sample(x, z, false)? - depth
        } else {
            depth_row
                .get("레일면고")
                .context("Rail height")?
                .parse::<f64>()?
                - 100.3
        };
        let displacement = original.map(|v| {
            let a = p.local(v[0], v[1]);
            round((a[0] - x).hypot(a[1] - z), 1)
        });
        if displacement.is_some_and(|v| v > 350.) {
            corrections.push(json!({"line":line,"name":name,"original_coordinates":original,"coordinates":[lon,lat],"displacement_m":displacement,"osm_node_id":candidate.map(|n|n.id.0)}));
        }
        let raw_names: Vec<_> = row
            .into_iter()
            .chain(std::iter::once(depth_row))
            .filter_map(|r| r.get("역명"))
            .filter(|n| **n != name)
            .collect();
        if !raw_names.is_empty() {
            aliases.push(json!({"line":line,"name":name,"raw_names":raw_names}));
        }
        stations.push(json!({"name":name,"line":line,"lon":lon,"lat":lat,"x":x,"z":z,"depth_m":depth,"rail_elevation_m":rail,"display_height_m":if seoul{rail}else{depth_row["레일면고"].parse::<f64>()?-origin_ground},"coordinate_source":if candidate.is_some(){"OpenStreetMap subway station node; exact/explicit-alias name and same-line path corridor"}else{"Official coordinate CSV; same-line path corridor verified; no matching OSM subway node"},"osm_node_id":candidate.map(|n|n.id.0),"osm_station_name":candidate.and_then(|n|n.tags.get("name:ko").or(n.tags.get("name"))).map(|v|v.as_str()),"coordinate_csv_name":row.and_then(|r|r.get("역명")),"depth_csv_name":depth_row["역명"],"coordinate_displacement_m":displacement}));
    }
    let mut mesh = Vec::new();
    let mut lengths: BTreeMap<u8, f64> = BTreeMap::new();
    let mut features = Vec::new();
    if !seoul {
        stations.sort_by(|a, b| {
            a["x"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["x"].as_f64().unwrap())
        });
    }
    for path in &paths {
        if stations.iter().filter(|s| s["line"] == path.line).count() < 2 {
            continue;
        }
        let points = densify(&path.points, if seoul { 80. } else { 20. });
        let height = |point: [f64; 2]| -> Result<f64> {
            if seoul {
                rail(point, &stations, path.line)
            } else {
                let pair = stations
                    .windows(2)
                    .min_by(|a, b| {
                        let dist = |pair: &[Value]| {
                            distance(
                                point,
                                [
                                    pair[0]["x"].as_f64().unwrap(),
                                    pair[0]["z"].as_f64().unwrap(),
                                ],
                                [
                                    pair[1]["x"].as_f64().unwrap(),
                                    pair[1]["z"].as_f64().unwrap(),
                                ],
                            )
                        };
                        dist(a).total_cmp(&dist(b))
                    })
                    .context("Station pair")?;
                let a = [
                    pair[0]["x"].as_f64().unwrap(),
                    pair[0]["z"].as_f64().unwrap(),
                ];
                let b = [
                    pair[1]["x"].as_f64().unwrap(),
                    pair[1]["z"].as_f64().unwrap(),
                ];
                let dx = b[0] - a[0];
                let dz = b[1] - a[1];
                let t = (((point[0] - a[0]) * dx + (point[1] - a[1]) * dz) / (dx * dx + dz * dz))
                    .clamp(0., 1.);
                Ok(pair[0]["display_height_m"].as_f64().unwrap() * (1. - t)
                    + pair[1]["display_height_m"].as_f64().unwrap() * t)
            }
        };
        let points: Vec<_> = points
            .into_iter()
            .map(|v| Ok([v[0], height(v)?, v[1]]))
            .collect::<Result<_>>()?;
        for edge in points.windows(2) {
            tube(
                &mut mesh,
                edge[0],
                edge[1],
                if seoul { 6 } else { 12 },
                if seoul {
                    COLORS[path.line as usize - 1]
                } else {
                    [0.68, 0.38, 0.98]
                },
                if seoul { 0. } else { 1. },
            );
        }
        *lengths.entry(path.line).or_default() += length(&path.points);
        features.push(
            json!({"osm_way_id":path.way,"points_local_m":points,"length_m":length(&path.points)}),
        );
    }
    if !seoul {
        for s in &stations {
            let point = |i: usize, j: usize| {
                let phi = std::f64::consts::PI * i as f64 / 8.;
                let theta = std::f64::consts::TAU * j as f64 / 16.;
                let n = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
                (
                    [
                        s["x"].as_f64().unwrap() + 10. * n[0],
                        s["display_height_m"].as_f64().unwrap() + 10. * n[1],
                        s["z"].as_f64().unwrap() + 10. * n[2],
                    ],
                    n,
                )
            };
            for i in 0..8 {
                for j in 0..16 {
                    let (a, n) = point(i, j);
                    let (b, _) = point(i + 1, j);
                    let (c, _) = point(i + 1, j + 1);
                    let (d, _) = point(i, j + 1);
                    triangle(&mut mesh, [a, b, c], n, [0.95, 0.78, 1.], 1.);
                    triangle(&mut mesh, [a, c, d], n, [0.95, 0.78, 1.], 1.);
                }
            }
        }
    }
    ensure!(
        !mesh.is_empty() && mesh.len() % 30 == 0 && mesh.iter().all(|v| v.is_finite()),
        "Invalid subway mesh"
    );
    let bytes = float_bytes(&mesh);
    let compressed = gzip(&bytes, 9)?;
    let mut metadata = json!({"name":"수도권 전철 5호선","origin":p.origin(),"extent_m":extent,"vertexCount":mesh.len()/10,"vertex_count":mesh.len()/10,"byteLength":bytes.len(),"paths":if seoul{json!(features.len())}else{json!(features)},"stations":stations,"lines":lengths.iter().map(|(line,len)|json!({"line":line,"color":COLORS[*line as usize-1],"length_m":len.round()})).collect::<Vec<_>>(),"height_method":if seoul{"Copernicus estimated ground minus official station depth, inverse-distance interpolation between two closest same-line stations. Display approximation; no surveyed tunnel elevations."}else{"Official station rail elevations; interpolated between stations. Flat ground display datum at the reference station."},"scope":"OSM Seoul subway routes 1–8 inside the terrain square; other operators and extensions may be missing.","omissions":omissions,"coordinate_corrections":corrections,"name_aliases_used":aliases,"coordinates_policy":"Prefer exact/explicit-alias OSM subway station names within 300 m of that line path; numeric station codes disambiguate same-name stations.","interpolation_limitations":"Nearest anchors can be nonadjacent or on different branches. This is not a surveyed rail profile.","mesh_step_m":if seoul{80}else{20},"tube_sides":if seoul{6}else{12},"tube_radius_m":3.5,"tube_width_is_display_only":true,"compressedByteLength":compressed.len(),"sha256":sha(&compressed),"sources":["https://download.geofabrik.de/asia/south-korea.html","https://www.data.go.kr/data/15071319/fileData.do","https://www.data.go.kr/data/15099316/fileData.do"]});
    if seoul {
        metadata["groundGridSha256"] = json!(sha(&fs::read(out.join("ground-grid.bin"))?));
        write(out.join("subway.bin.gz"), compressed)?;
    } else {
        write(out.join("subway.bin"), bytes)?;
    }
    write_json(out.join("subway.json"), &metadata)?;
    println!(
        "Subway: {} paths, {} stations",
        features.len(),
        stations.len()
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_are_line_specific() {
        assert_eq!(canonical(5, "애오게"), "애오개");
        assert_eq!(canonical(7, "총신대입구"), "이수");
        assert_eq!(canonical(4, "총신대입구(이수)"), "총신대입구");
    }
    #[test]
    fn line_clip_retains_boundary_and_rejects_outside() {
        let (a, b) = clip_segment([-2., 0.], [2., 0.], 1.).unwrap();
        assert_eq!(a, [-1., 0.]);
        assert_eq!(b, [1., 0.]);
        assert!(clip_segment([-2., 2.], [2., 2.], 1.).is_none());
    }
    #[test]
    fn densification_preserves_endpoints_and_path_length() {
        let p = [[0., 0.], [100., 0.], [100., 100.]];
        let points = densify(&p, 20.);
        assert_eq!(points.len(), 11);
        assert_eq!(points[0], p[0]);
        assert_eq!(points[10], p[2]);
    }
    #[test]
    fn depth_interpolation_requires_two_same_line_anchors() {
        let stations = vec![
            json!({"line":1,"x":0.,"z":0.,"rail_elevation_m":-10.}),
            json!({"line":1,"x":10.,"z":0.,"rail_elevation_m":-20.}),
            json!({"line":2,"x":5.,"z":0.,"rail_elevation_m":-200.}),
        ];
        assert_eq!(rail([5., 0.], &stations, 1).unwrap(), -15.);
        assert!(rail([5., 0.], &stations, 2).is_err());
    }
}

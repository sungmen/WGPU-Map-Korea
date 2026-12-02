use anyhow::{Result, ensure};
use osmpbfreader::{NodeId, OsmId, OsmPbfReader, Relation, Tags, WayId};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

type Routes = BTreeSet<String>;
type Coordinate = [f64; 2];
const OSM_SHA256: &str = "70007aa979f8e362ca609fdc2d6302164c2f1379f11c8fc5fd39a7a2e79d3c17";

struct RouteInfo {
    network: &'static str,
    mode: String,
    names: BTreeSet<String>,
    color: Option<String>,
    relations: usize,
}

#[derive(Clone)]
struct Station {
    name: String,
    position: Coordinate,
    routes: Routes,
    osm_type: &'static str,
    id: i64,
    priority: u8,
}

fn tag<'a>(tags: &'a Tags, key: &str) -> &'a str {
    tags.get(key).map_or("", |v| v.as_str())
}

fn name(tags: &Tags) -> &str {
    let local = tag(tags, "name:ko").trim();
    if local.is_empty() {
        tag(tags, "name").trim()
    } else {
        local
    }
}

fn network(tags: &Tags) -> Option<&'static str> {
    for key in ["network:ko", "network"] {
        for item in tag(tags, key).split(';') {
            match item.trim() {
                "수도권 전철" | "인천 도시철도" | "인천도시철도" => {
                    return Some("수도권 전철");
                }
                "부산 도시철도" | "부산도시철도" => return Some("부산 도시철도"),
                "대구 도시철도" | "대구도시철도" => return Some("대구 도시철도"),
                "대전 도시철도" | "대전도시철도" => return Some("대전 도시철도"),
                "광주 도시철도" | "광주도시철도" => return Some("광주 도시철도"),
                _ => {}
            }
        }
    }
    name(tags)
        .starts_with("우이신설선")
        .then_some("수도권 전철")
}

fn open(tags: &Tags) -> bool {
    ![
        "construction",
        "proposed",
        "disused",
        "abandoned",
        "demolished",
    ]
    .iter()
    .any(|key| {
        matches!(
            tag(tags, key),
            "yes" | "subway" | "light_rail" | "rail" | "monorail"
        )
    }) && !matches!(
        tag(tags, "state"),
        "construction" | "proposed" | "disused" | "abandoned" | "in_progress" | "closed"
    )
}

fn select(relation: &Relation) -> Option<(&'static str, &str, String, String)> {
    let tags = &relation.tags;
    let mode = tag(tags, "route");
    if !tags.contains("type", "route") || !open(tags) {
        return None;
    }
    let area = network(tags)?;
    let line_name = name(tags).split([':', '：']).next()?.trim();
    if line_name.is_empty() {
        return None;
    }
    match mode {
        "subway" | "light_rail" => {}
        "monorail" if matches!(line_name, "부산 도시철도 4호선" | "대구 도시철도 3호선") =>
            {}
        "train" if tags.contains("service", "commuter") => {}
        _ => return None,
    }
    let reference = match line_name {
        "의정부경전철" => "U",
        _ => tag(tags, "ref"),
    }
    .trim();
    let key = format!(
        "{area}:{}",
        if reference.is_empty() {
            line_name
        } else {
            reference
        }
    );
    Some((area, mode, key, line_name.to_owned()))
}

fn roles_match_station(role: &str) -> bool {
    matches!(
        role,
        "stop"
            | "stop_entry_only"
            | "stop_exit_only"
            | "station"
            | "halt"
            | "platform"
            | "platform_entry_only"
            | "platform_exit_only"
    )
}

fn as_color(raw: &str) -> Option<String> {
    (raw.len() == 7 && raw.starts_with('#') && raw[1..].bytes().all(|c| c.is_ascii_hexdigit()))
        .then_some(raw.to_owned())
}

fn label(info: &RouteInfo) -> &str {
    info.names
        .iter()
        .min_by_key(|text| (text.chars().count(), text.len()))
        .map(String::as_str)
        .unwrap_or_default()
}

fn summaries(routes: &Routes, definitions: &BTreeMap<String, RouteInfo>) -> Vec<Value> {
    routes.iter().map(|key| {
        let info = &definitions[key];
        json!({"id":key,"name":label(info),"network":info.network,"mode":info.mode,"color":info.color})
    }).collect()
}

fn feature(kind: &str, geometry_type: &str, coordinates: Value, tag: Value) -> Value {
    let mut properties = tag.as_object().unwrap().clone();
    properties.insert("kind".into(), json!(kind));
    json!({"type":"Feature","geometry":{"type":geometry_type,"coordinates":coordinates},"properties":properties})
}

fn compare_distance(a: Coordinate, b: Coordinate) -> f64 {
    let dx = (a[0] - b[0]) * 111_320.0 * a[1].to_radians().cos();
    let dy = (a[1] - b[1]) * 111_320.0;
    dx * dx + dy * dy
}

fn station_key(name: &str) -> String {
    name.trim()
        .trim_end_matches('역')
        .chars()
        .filter(|x| !x.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

pub fn export(input: &Path, output: &Path) -> Result<()> {
    let source_sha = crate::country::digest_file(input)?;
    ensure!(
        source_sha == OSM_SHA256,
        "Expected the verified 2026-10-09 Korea OSM snapshot"
    );
    let mut definitions = BTreeMap::new();
    let mut route_ways = BTreeMap::<WayId, Routes>::new();
    let mut station_ways = BTreeMap::<WayId, Routes>::new();
    let mut station_nodes = BTreeMap::<NodeId, Routes>::new();
    let mut relation_counts = BTreeMap::<String, usize>::new();
    let mut accepted = 0;
    let mut named_station_relations = 0;
    for relation in OsmPbfReader::new(File::open(input)?).iter_relations() {
        let relation = relation?;
        let Some((area, mode, key, line_name)) = select(&relation) else {
            continue;
        };
        accepted += 1;
        *relation_counts.entry(mode.to_owned()).or_default() += 1;
        let entry = definitions.entry(key.clone()).or_insert_with(|| RouteInfo {
            network: area,
            mode: mode.to_owned(),
            names: BTreeSet::new(),
            color: as_color(tag(&relation.tags, "colour"))
                .or_else(|| as_color(tag(&relation.tags, "color"))),
            relations: 0,
        });
        entry.names.insert(line_name);
        entry.relations += 1;
        let mut has_stops = false;
        for member in relation.refs {
            let stop = roles_match_station(&member.role);
            match member.member {
                OsmId::Way(id) if stop => {
                    station_ways.entry(id).or_default().insert(key.clone());
                    has_stops = true;
                }
                OsmId::Node(id) if stop || member.role.is_empty() => {
                    station_nodes.entry(id).or_default().insert(key.clone());
                    has_stops = true;
                }
                OsmId::Way(id) => {
                    route_ways.entry(id).or_default().insert(key.clone());
                }
                _ => {}
            }
        }
        if has_stops {
            named_station_relations += 1;
        }
    }

    let mut rail_geometry = BTreeMap::new();
    let mut platform_geometry = BTreeMap::new();
    let mut need_nodes: HashSet<NodeId> = station_nodes.keys().copied().collect();
    let mut excluded_rail_ways = BTreeMap::<String, usize>::new();
    for way in OsmPbfReader::new(File::open(input)?).iter_ways() {
        let way = way?;
        if route_ways.contains_key(&way.id) {
            let rail = tag(&way.tags, "railway");
            if matches!(rail, "subway" | "light_rail" | "rail" | "monorail")
                && open(&way.tags)
                && way.nodes.len() >= 2
            {
                need_nodes.extend(way.nodes.iter().copied());
                rail_geometry.insert(way.id, (way.nodes.clone(), rail.to_owned()));
            } else {
                *excluded_rail_ways.entry(rail.to_owned()).or_default() += 1;
            }
        }
        if station_ways.contains_key(&way.id)
            && !name(&way.tags).is_empty()
            && open(&way.tags)
            && !way.nodes.is_empty()
        {
            need_nodes.extend(way.nodes.iter().copied());
            platform_geometry.insert(way.id, (way.nodes, name(&way.tags).to_owned()));
        }
    }

    let mut coordinates = HashMap::with_capacity(need_nodes.len());
    let mut stations = Vec::new();
    for node in OsmPbfReader::new(File::open(input)?).iter_nodes() {
        let node = node?;
        if !need_nodes.contains(&node.id) {
            continue;
        }
        let position = [node.lon(), node.lat()];
        coordinates.insert(node.id, position);
        let Some(routes) = station_nodes.get(&node.id) else {
            continue;
        };
        let title = name(&node.tags);
        let primary = matches!(tag(&node.tags, "railway"), "station" | "halt")
            || tag(&node.tags, "public_transport") == "station";
        if !title.is_empty() && open(&node.tags) {
            stations.push(Station {
                name: title.to_owned(),
                position,
                routes: routes.clone(),
                osm_type: "node",
                id: node.id.0,
                priority: if primary { 0 } else { 1 },
            });
        }
    }
    for (id, (nodes, title)) in &platform_geometry {
        // Route platform ways carry station names when the directional stop node does not.
        let slice = if nodes.len() > 1 && nodes.first() == nodes.last() {
            &nodes[..nodes.len() - 1]
        } else {
            &nodes[..]
        };
        let Some(points) = slice
            .iter()
            .map(|id| coordinates.get(id))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let sum = points
            .iter()
            .fold([0., 0.], |s, p| [s[0] + p[0], s[1] + p[1]]);
        let position = [sum[0] / points.len() as f64, sum[1] / points.len() as f64];
        stations.push(Station {
            name: title.clone(),
            position,
            routes: station_ways[id].clone(),
            osm_type: "way",
            id: id.0,
            priority: 2,
        });
    }

    let mut features = Vec::new();
    let mut missing_rail_coordinates = 0usize;
    let mut line_network_counts = BTreeMap::<&str, usize>::new();
    for (id, (nodes, railway)) in &rail_geometry {
        let Some(points) = nodes
            .iter()
            .map(|id| coordinates.get(id))
            .collect::<Option<Vec<_>>>()
        else {
            missing_rail_coordinates += 1;
            continue;
        };
        if points.windows(2).all(|p| p[0] == p[1]) {
            continue;
        }
        let routes = &route_ways[id];
        let first = &definitions[routes.first().unwrap()];
        let summary = summaries(routes, &definitions);
        *line_network_counts.entry(first.network).or_default() += 1;
        features.push(feature(
            "line",
            "LineString",
            json!(points),
            json!({
                "name":label(first),"network":first.network,"mode":first.mode,"color":first.color,
                "osm_id":id.0,"osm_type":"way","railway":railway,"routes":summary
            }),
        ));
    }
    let line_count = features.len();
    let raw_station_count = stations.len();

    stations.sort_by_key(|s| (s.priority, s.id));
    let mut clusters = BTreeMap::<String, Vec<Station>>::new();
    for station in stations {
        let key = station_key(&station.name);
        let group = clusters.entry(key).or_default();
        if let Some(representative) = group
            .iter_mut()
            .find(|other| compare_distance(station.position, other.position) <= 400.0 * 400.0)
        {
            representative.routes.extend(station.routes);
        } else {
            group.push(station);
        }
    }
    let mut station_network_counts = BTreeMap::<&str, usize>::new();
    for station in clusters.values().flatten() {
        let first = &definitions[station.routes.first().unwrap()];
        *station_network_counts.entry(first.network).or_default() += 1;
        features.push(feature("station","Point",json!(station.position),json!({
            "name":station.name,"network":first.network,"mode":first.mode,"color":first.color,
            "osm_id":station.id,"osm_type":station.osm_type,"routes":summaries(&station.routes,&definitions)
        })));
    }
    let stats = json!({
        "relations":accepted,"relations_by_osm_mode":relation_counts,
        "relations_with_stop_members":named_station_relations,
        "route_groups":definitions.len(),"line_features":line_count,
        "station_features":features.len()-line_count,"raw_named_station_candidates":raw_station_count,
        "lines_by_network":line_network_counts,"stations_by_network":station_network_counts,
        "excluded_member_ways":excluded_rail_ways,"missing_rail_coordinates":missing_rail_coordinates,
        "candidate_rail_way_refs":route_ways.len(),"candidate_platform_way_refs":station_ways.len(),
        "candidate_station_node_refs":station_nodes.len()
    });
    let route_groups:Vec<Value> = definitions.iter().map(|(id,route)|json!({
        "id":id,"name":label(route),"network":route.network,"mode":route.mode,"relations":route.relations,
        "color":route.color
    })).collect();
    let collection = json!({
        "type":"FeatureCollection",
        "source":{"name":"OpenStreetMap via Geofabrik South Korea","snapshot":"2026-10-09",
            "file":"south-korea-261009.osm.pbf","replication_timestamp":"2026-10-09T20:21:04Z",
            "sha256":source_sha,
            "url":"https://download.geofabrik.de/asia/south-korea.html",
            "attribution":"© OpenStreetMap contributors, Geofabrik",
            "license":"ODbL 1.0","license_url":"https://opendatacommons.org/licenses/odbl/1-0/",
            "height":"None. Planimetric WGS 84 coordinates only."},
        "coverage":{"criteria":"Operating urban networks inferred from OpenStreetMap route and track tags. Subway/light rail, metropolitan commuter train where network and service tags agree, Busan line 4 and Daegu line 3 route=monorail. Named route stops/platforms are represented where mapped, clustered by normalized name within 400m. Unverified lines and station names remain subject to snapshot limitations.",
            "stats":stats, "route_groups":route_groups},
        "features":features
    });
    ensure!(definitions.len() == 36, "Expected all 36 OSM route groups");
    if let Some(directory) = output.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(directory)?;
    }
    let temp = output.with_extension("geojson.tmp");
    let mut file = BufWriter::new(File::create(&temp)?);
    serde_json::to_writer(&mut file, &collection)?;
    file.write_all(b"\n")?;
    file.flush()?;
    fs::rename(temp, output)?;
    println!("{}", serde_json::to_string_pretty(&stats)?);
    Ok(())
}

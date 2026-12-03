use crate::{
    country::{KOREA_OSM_SHA256, digest_file},
    osm::{self, Objects},
};
use anyhow::{Result, ensure};
use geo::{InteriorPoint, LineString, Point, Polygon};
use osmpbfreader::{OsmId, OsmObj, OsmPbfReader, Tags};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

fn tag<'a>(tags: &'a Tags, key: &str) -> &'a str {
    tags.get(key).map_or("", |value| value.as_str())
}

fn category(tags: &Tags) -> Option<&'static str> {
    if matches!(tag(tags, "access"), "private" | "no")
        || [
            "construction",
            "proposed",
            "disused",
            "abandoned",
            "demolished",
        ]
        .iter()
        .any(|key| !matches!(tag(tags, key), "" | "no"))
    {
        return None;
    }
    match tag(tags, "leisure") {
        "park" => return Some("공원"),
        "garden" => return Some("정원"),
        "nature_reserve" => return Some("자연보호구역"),
        "stadium" | "sports_centre" => return Some("체육시설"),
        _ => {}
    }
    match tag(tags, "amenity") {
        "hospital" => return Some("병원"),
        "clinic" | "doctors" => return Some("의원"),
        "library" => return Some("도서관"),
        "theatre" | "arts_centre" => return Some("공연·문화시설"),
        "community_centre" => return Some("주민시설"),
        "townhall" => return Some("관공서"),
        "university" | "college" => return Some("대학교"),
        "school" => return Some("학교"),
        _ => {}
    }
    match tag(tags, "tourism") {
        "museum" => return Some("박물관"),
        "gallery" => return Some("미술관"),
        "zoo" => return Some("동물원"),
        "aquarium" => return Some("수족관"),
        "theme_park" => return Some("테마파크"),
        "attraction" | "viewpoint" => return Some("관광 명소"),
        _ => {}
    }
    match tag(tags, "healthcare") {
        "hospital" => return Some("병원"),
        "clinic" | "doctor" => return Some("의원"),
        _ => {}
    }
    if matches!(
        tag(tags, "historic"),
        "monument" | "memorial" | "archaeological_site" | "castle" | "fort"
    ) {
        return Some("문화유산·기념물");
    }
    match tag(tags, "natural") {
        "peak" => Some("산봉우리"),
        "beach" => Some("해변"),
        _ => None,
    }
}

fn name(tags: &Tags) -> &str {
    let korean = tag(tags, "name:ko").trim();
    if korean.is_empty() {
        tag(tags, "name").trim()
    } else {
        korean
    }
}

fn named_category(tags: &Tags) -> Option<&'static str> {
    let title = name(tags);
    if title.is_empty() || !title.chars().any(char::is_alphabetic) {
        return None;
    }
    category(tags)
}

fn point(obj: &OsmObj, dependencies: &Objects) -> Option<Point<f64>> {
    match obj {
        OsmObj::Node(node) => Some(Point::new(node.lon(), node.lat())),
        OsmObj::Way(way) if way.nodes.len() >= 4 && way.nodes.first() == way.nodes.last() => {
            let coords = osm::coordinates(way, dependencies).ok()?;
            let exterior = LineString::from(
                coords
                    .into_iter()
                    .map(|[lng, lat]| (lng, lat))
                    .collect::<Vec<_>>(),
            );
            Polygon::new(exterior, vec![]).interior_point()
        }
        OsmObj::Relation(relation) => osm::relation_polygon(relation, dependencies)
            .ok()?
            .interior_point(),
        _ => None,
    }
}

fn normalized(text: &str, max_chars: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

fn record(obj: &OsmObj, point: Point<f64>, category: &str) -> (String, Value) {
    let object_type = match obj {
        OsmObj::Node(_) => "node",
        OsmObj::Way(_) => "way",
        OsmObj::Relation(_) => "relation",
    };
    let tags = obj.tags();
    let id = format!("{object_type}/{}", obj.id().inner_id());
    let mut labels = vec![category];
    for key in [
        "addr:province",
        "addr:city",
        "addr:district",
        "addr:county",
        "addr:suburb",
    ] {
        let value = tag(tags, key).trim();
        if !value.is_empty() && !labels.contains(&value) {
            labels.push(value);
        }
    }
    let details = normalized(&labels.join(" · "), 180);
    let rounding = |value: f64| (value * 1e6).round() / 1e6;
    (
        id.clone(),
        json!([
            "poi",
            id,
            normalized(name(tags), 180),
            rounding(point.x()),
            rounding(point.y()),
            details
        ]),
    )
}

pub fn export(pbf: &Path, out: &Path) -> Result<()> {
    let source_sha = digest_file(pbf)?;
    ensure!(
        source_sha == KOREA_OSM_SHA256,
        "Expected the verified 2026-10-09 Korea OSM snapshot"
    );

    let mut areas = Vec::new();
    let mut needed_ways = HashSet::new();
    let mut needed_nodes = HashSet::new();
    let mut dependencies = BTreeMap::new();
    for relation in OsmPbfReader::new(File::open(pbf)?).iter_relations() {
        let relation = relation?;
        if tag(&relation.tags, "type") == "multipolygon" && named_category(&relation.tags).is_some()
        {
            for member in &relation.refs {
                if let OsmId::Way(id) = member.member {
                    needed_ways.insert(id);
                }
            }
            areas.push(OsmObj::Relation(relation));
        }
    }
    for way in OsmPbfReader::new(File::open(pbf)?).iter_ways() {
        let way = way?;
        let selected = way.nodes.len() >= 4
            && way.nodes.first() == way.nodes.last()
            && named_category(&way.tags).is_some();
        let needed = needed_ways.contains(&way.id);
        if selected || needed {
            needed_nodes.extend(way.nodes.iter().copied());
            if selected {
                areas.push(OsmObj::Way(way.clone()));
            }
            if needed {
                dependencies.insert(OsmId::Way(way.id), OsmObj::Way(way));
            }
        }
    }

    let mut records = BTreeMap::new();
    let mut counts = BTreeMap::<&str, usize>::new();
    for node in OsmPbfReader::new(File::open(pbf)?).iter_nodes() {
        let node = node?;
        let needed = needed_nodes.contains(&node.id);
        let category = named_category(&node.tags);
        if let Some(category) = category {
            let coordinates = Point::new(node.lon(), node.lat());
            let (id, record) = record(&OsmObj::Node(node.clone()), coordinates, category);
            records.insert(id, record);
            *counts.entry(category).or_default() += 1;
        }
        if needed {
            dependencies.insert(OsmId::Node(node.id), OsmObj::Node(node));
        }
    }
    let mut skipped = 0;
    for area in areas {
        let category = named_category(area.tags()).expect("selected POI area");
        if let Some(coordinates) = point(&area, &dependencies) {
            let (id, record) = record(&area, coordinates, category);
            records.insert(id, record);
            *counts.entry(category).or_default() += 1;
        } else {
            skipped += 1;
        }
    }
    ensure!(!records.is_empty(), "POI extraction produced no records");
    if let Some(directory) = out.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(directory)?;
    }
    let temp = out.with_extension(format!("json.{}.tmp", std::process::id()));
    let result = (|| -> Result<()> {
        let mut file = BufWriter::new(File::create(&temp)?);
        let data = json!({"version": 1, "sourceSha256": source_sha, "records": records.into_values().collect::<Vec<_>>()});
        serde_json::to_writer(&mut file, &data)?;
        file.write_all(b"\n")?;
        file.flush()?;
        fs::rename(&temp, out)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    println!("POI category counts: {}", serde_json::to_string(&counts)?);
    println!("Skipped {skipped} POI areas without representative coordinates");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use osmpbfreader::{Node, NodeId, Way, WayId};

    #[test]
    fn named_public_area_uses_osm_geometry_and_keeps_only_search_fields() {
        let nodes: Objects = [
            (1, 1_270_000_000, 370_000_000),
            (2, 1_271_000_000, 370_000_000),
            (3, 1_270_000_000, 371_000_000),
        ]
        .into_iter()
        .map(|(id, lng, lat)| {
            let id = NodeId(id);
            (
                OsmId::Node(id),
                OsmObj::Node(Node {
                    id,
                    tags: Tags::new(),
                    decimicro_lon: lng,
                    decimicro_lat: lat,
                }),
            )
        })
        .collect();
        let mut tags: Tags = [
            ("leisure", "park"),
            ("name", "Sample Park"),
            ("name:ko", "  샘플  공원  "),
            ("addr:city", "서울"),
            ("phone", "+82 00 0000"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
        let category = named_category(&tags).unwrap();
        let area = OsmObj::Way(Way {
            id: WayId(11),
            nodes: [1, 2, 3, 1].into_iter().map(NodeId).collect(),
            tags: tags.clone(),
        });
        let location = point(&area, &nodes).unwrap();
        assert!(location.x() > 127. && location.y() > 37. && location.x() + location.y() < 164.1);
        let (_, row) = record(&area, location, category);
        assert_eq!(row.as_array().unwrap().len(), 6);
        assert_eq!(
            (
                row[0].as_str(),
                row[1].as_str(),
                row[2].as_str(),
                row[5].as_str()
            ),
            (
                Some("poi"),
                Some("way/11"),
                Some("샘플 공원"),
                Some("공원 · 서울")
            )
        );
        tags.insert("access".into(), "private".into());
        assert_eq!(named_category(&tags), None);
        tags.remove("access");
        tags.insert("disused".into(), "yes".into());
        assert_eq!(named_category(&tags), None);
    }
}

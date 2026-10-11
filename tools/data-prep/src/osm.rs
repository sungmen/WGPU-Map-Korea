use anyhow::{Context, Result, bail, ensure};
use geo::{BooleanOps, Intersects, LineString, MultiPolygon, Polygon};
use osmpbfreader::{NodeId, OsmId, OsmObj, OsmPbfReader, Way};
use std::{collections::BTreeMap, fs, path::Path};
pub type Objects = BTreeMap<OsmId, OsmObj>;
pub fn selected(path: &Path, predicate: impl FnMut(&OsmObj) -> bool) -> Result<Objects> {
    Ok(OsmPbfReader::new(fs::File::open(path)?).get_objs_and_deps(predicate)?)
}
pub fn coordinates(way: &Way, objects: &Objects) -> Result<Vec<[f64; 2]>> {
    way.nodes
        .iter()
        .map(|id| {
            let OsmObj::Node(n) = objects.get(&OsmId::Node(*id)).context("Missing OSM node")?
            else {
                bail!("Invalid node type")
            };
            Ok([n.lon(), n.lat()])
        })
        .collect()
}
pub fn stitch(mut paths: Vec<Vec<NodeId>>) -> Result<Vec<Vec<NodeId>>> {
    let mut rings = Vec::new();
    while let Some(mut path) = paths.pop() {
        ensure!(path.len() >= 2, "Empty relation member");
        while path.first() != path.last() {
            let tail = *path.last().unwrap();
            let i = paths
                .iter()
                .position(|p| p.first() == Some(&tail) || p.last() == Some(&tail))
                .context("Open multipolygon ring")?;
            let mut next = paths.swap_remove(i);
            if next.last() == Some(&tail) {
                next.reverse();
            }
            path.extend_from_slice(&next[1..]);
        }
        ensure!(path.len() >= 4, "Degenerate ring");
        rings.push(path);
    }
    Ok(rings)
}
pub fn relation_polygon(
    relation: &osmpbfreader::Relation,
    objects: &Objects,
) -> Result<MultiPolygon<f64>> {
    let mut outer = Vec::new();
    let mut inner = Vec::new();
    for member in &relation.refs {
        if let OsmId::Way(id) = member.member {
            let OsmObj::Way(w) = objects.get(&OsmId::Way(id)).context("Missing member way")? else {
                bail!("Not a way")
            };
            if member.role == "inner" {
                inner.push(w.nodes.clone());
            } else if member.role == "outer" || member.role.is_empty() {
                outer.push(w.nodes.clone());
            }
        }
    }
    let convert = |ids: Vec<NodeId>| -> Result<Polygon<f64>> {
        let coords: Vec<_> = ids
            .iter()
            .map(|id| {
                let OsmObj::Node(n) = objects
                    .get(&OsmId::Node(*id))
                    .context("Missing relation node")?
                else {
                    bail!("Invalid relation node")
                };
                Ok((n.lon(), n.lat()))
            })
            .collect::<Result<_>>()?;
        Ok(Polygon::new(LineString::from(coords), vec![]))
    };
    let shells = stitch(outer)?
        .into_iter()
        .map(convert)
        .collect::<Result<Vec<_>>>()?;
    let holes = stitch(inner)?
        .into_iter()
        .map(convert)
        .collect::<Result<Vec<_>>>()?;
    subtract_holes(shells, holes)
}
fn subtract_holes(
    shells: Vec<Polygon<f64>>,
    holes: Vec<Polygon<f64>>,
) -> Result<MultiPolygon<f64>> {
    ensure!(!shells.is_empty(), "Empty multipolygon");
    let polygon = MultiPolygon(shells).union(&MultiPolygon(vec![]));
    ensure!(
        holes.iter().all(|hole| polygon.intersects(hole)),
        "Hole outside outer ring"
    );
    // Boolean subtraction also repairs holes touching an outer boundary.
    Ok(polygon.difference(&MultiPolygon(holes)))
}
pub fn boundary(path: &Path) -> Result<MultiPolygon<f64>> {
    let objects = selected(path, |o| matches!(o,OsmObj::Relation(r)if r.id.0==2297418))?;
    let OsmObj::Relation(r) = objects
        .get(&OsmId::Relation(osmpbfreader::RelationId(2297418)))
        .context("Seoul relation absent")?
    else {
        bail!("Invalid relation")
    };
    ensure!(
        r.tags.get("boundary").map(|v| v.as_str()) == Some("administrative")
            && r.tags.get("ISO3166-2").map(|v| v.as_str()) == Some("KR-11"),
        "Unexpected Seoul boundary tags"
    );
    relation_polygon(r, &objects)
}
pub fn visit(path: &Path, mut f: impl FnMut(OsmObj) -> Result<()>) -> Result<()> {
    for obj in OsmPbfReader::new(fs::File::open(path)?).iter() {
        f(obj?)?;
    }
    Ok(())
}
pub fn route_objects(path: &Path, line5: bool) -> Result<(Objects, BTreeMap<i64, u8>)> {
    let relations = selected(
        path,
        |o| matches!(o,OsmObj::Relation(r)if r.tags.get("route").map(|v|v.as_str())==Some("subway")&&r.tags.get("ref").and_then(|v|v.parse::<u8>().ok()).is_some_and(|n|(1..=8).contains(&n)&&(!line5||n==5))&&r.tags.get("name").is_some_and(|n|["서울","Seoul","수도권"].iter().any(|s|n.contains(s)))),
    )?;
    let mut ways = BTreeMap::new();
    for obj in relations.values() {
        if let OsmObj::Relation(r) = obj {
            let Some(line) = r.tags.get("ref").and_then(|v| v.parse::<u8>().ok()) else {
                continue;
            };
            for member in &r.refs {
                if let OsmId::Way(id) = member.member {
                    ways.entry(id.0).or_insert(line);
                }
            }
        }
    }
    Ok((relations, ways))
}
pub fn building_objects(path: &Path) -> Result<Objects> {
    selected(path, |o| {
        let t = o.tags();
        let building = t.get("building").is_some_and(|v| v != "no");
        let part = t.get("building:part").is_some_and(|v| v != "no");
        (o.is_relation() || o.is_way()) && (building || part)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relation_joins_reversed_members_and_rejects_open_ring() {
        let n = |values: &[i64]| values.iter().copied().map(NodeId).collect();
        let rings = stitch(vec![n(&[1, 2, 3]), n(&[1, 4, 3])]).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].first(), rings[0].last());
        assert!(stitch(vec![n(&[1, 2, 3])]).is_err());
    }
    #[test]
    fn boundary_touching_courtyard_is_repaired_without_losing_building() {
        use geo::Area;
        let outer = Polygon::new(
            LineString::from(vec![(0., 0.), (10., 0.), (10., 10.), (0., 10.), (0., 0.)]),
            vec![],
        );
        let inner = Polygon::new(
            LineString::from(vec![(0., 5.), (2., 3.), (2., 7.), (0., 5.)]),
            vec![],
        );
        let result = subtract_holes(vec![outer], vec![inner]).unwrap();
        assert!((result.unsigned_area() - 96.).abs() < 1e-10);
    }
}

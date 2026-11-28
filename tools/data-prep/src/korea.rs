//! Version 2 national pipeline. SQLite owns country-sized object/ID sets;
//! memory owns one OSM building, four DSM cells and one output shard at a time.
pub mod footprints;
use crate::{buildings, common::*, osm, terrain::Raster};
use anyhow::{Context, Result, bail, ensure};
use geo::{
    Area, BoundingRect, Centroid, Coord, LineString, MultiPolygon, Polygon, TriangulateEarcut,
};
use osmpbfreader::{OsmId, OsmObj, OsmPbfReader};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const ROOT_Z: u32 = 7;
const LEAF_Z: u32 = 13;
const GRID: usize = 129;
const HALO: usize = 8;
const MAX_CHUNK: usize = 4 * 1024 * 1024;
const MAX_BUILDINGS: usize = 900;
const REPRESENTATIVES: usize = 8192;
const MAX_OBJECT_BYTES: usize = 16 * 1024 * 1024;
const CIRCUMFERENCE: f64 = 2.0 * std::f64::consts::PI * 6371008.8;
#[cfg(unix)]
pub(crate) fn peak_resident_bytes() -> Option<u64> {
    // getrusage reads this process' resource counters; no process inspection or
    // sysctl permissions are required. Darwin returns bytes; Linux returns KiB.
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    let usage = unsafe { usage.assume_init() };
    #[cfg(target_os = "macos")]
    let multiplier = 1u64;
    #[cfg(not(target_os = "macos"))]
    let multiplier = 1024u64;
    Some((usage.ru_maxrss as u64).saturating_mul(multiplier))
}
#[cfg(not(unix))]
pub(crate) fn peak_resident_bytes() -> Option<u64> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Key {
    z: u32,
    x: u32,
    y: u32,
}
impl Key {
    fn name(self) -> String {
        format!("{}/{}/{}", self.z, self.x, self.y)
    }
    fn origin(self) -> [f64; 3] {
        let n = (1u32 << self.z) as f64;
        [self.x as f64 / n, 0., self.y as f64 / n]
    }
    fn bounds(self) -> [f64; 4] {
        let [x, _, y] = self.origin();
        let step = 1. / (1u32 << self.z) as f64;
        [x, y, x + step, y + step]
    }
    fn parent(self) -> Self {
        Self {
            z: self.z - 1,
            x: self.x / 2,
            y: self.y / 2,
        }
    }
    fn children(self) -> [Self; 4] {
        std::array::from_fn(|i| Self {
            z: self.z + 1,
            x: self.x * 2 + (i % 2) as u32,
            y: self.y * 2 + (i / 2) as u32,
        })
    }
}
fn mercator(lon: f64, lat: f64) -> [f64; 2] {
    [
        (lon + 180.) / 360.,
        (1. - (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.)
            .tan()
            .ln()
            / std::f64::consts::PI)
            / 2.,
    ]
}
fn latitude(y: f64) -> f64 {
    (std::f64::consts::PI * (1. - 2. * y)).sinh().atan()
}
pub(crate) fn meter_scale(y: f64) -> f64 {
    1. / (CIRCUMFERENCE * latitude(y).cos())
}
fn leaf_at(x: f64, y: f64) -> Key {
    Key {
        z: LEAF_Z,
        x: (x * 8192.).floor().clamp(0., 8191.) as u32,
        y: (y * 8192.).floor().clamp(0., 8191.) as u32,
    }
}
fn digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn building(obj: &OsmObj) -> bool {
    (obj.is_way() || obj.is_relation())
        && obj.tags().get("building").is_some_and(|v| v != "no")
        && obj.tags().get("building:part").is_none_or(|v| v == "no")
}
fn db_open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA temp_store=FILE; PRAGMA cache_size=-32768;
        CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS objects(kind INTEGER NOT NULL,id INTEGER NOT NULL,data BLOB NOT NULL,building INTEGER NOT NULL,PRIMARY KEY(kind,id)) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS objects_selected ON objects(building,kind,id);
        CREATE TABLE IF NOT EXISTS needed_ways(id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS needed_nodes(id INTEGER PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS buildings(gid TEXT PRIMARY KEY,x INTEGER NOT NULL,y INTEGER NOT NULL,west REAL,north REAL,east REAL,south REAL,height REAL,area REAL,geometry BLOB,properties BLOB,detail_keys TEXT,terrain_keys TEXT,source_key TEXT);
        CREATE INDEX IF NOT EXISTS buildings_leaf ON buildings(x,y,gid);
        CREATE TABLE IF NOT EXISTS failures(gid TEXT PRIMARY KEY,reason TEXT NOT NULL);")?;
    ensure!(
        db.query_row("PRAGMA temp_store", [], |r| r.get::<_, u32>(0))? == 1,
        "SQLite disk temporary storage unavailable"
    );
    Ok(db)
}
fn save_object(db: &Connection, obj: &OsmObj, selected: bool) -> Result<()> {
    let kind = match obj {
        OsmObj::Node(_) => 0,
        OsmObj::Way(_) => 1,
        OsmObj::Relation(_) => 2,
    };
    let bytes = serde_json::to_vec(obj)?;
    ensure!(
        bytes.len() <= MAX_OBJECT_BYTES,
        "OSM object exceeds 16 MiB bounded-record limit"
    );
    db.prepare_cached("INSERT OR REPLACE INTO objects VALUES(?1,?2,?3,?4)")?
        .execute(params![
            kind,
            obj.id().inner_id(),
            bytes,
            u32::from(selected)
        ])?;
    Ok(())
}
fn source_visit(path: &Path, mut f: impl FnMut(OsmObj) -> Result<()>) -> Result<()> {
    // iter() is intentionally serial; par_iter()/get_objs_and_deps() retain
    // country-sized pending/dependency collections behind their convenience API.
    for object in OsmPbfReader::new(fs::File::open(path)?).iter() {
        f(object?)?;
    }
    Ok(())
}
fn extract(db: &mut Connection, pbf: &Path, source_hash: &str, resume: bool) -> Result<()> {
    let previous: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key='source'", [], |r| {
            r.get(0)
        })
        .optional()?;
    let ready: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key='extracted'", [], |r| {
            r.get(0)
        })
        .optional()?;
    if resume && previous.as_deref() == Some(source_hash) && ready.as_deref() == Some("1") {
        println!("Reusing verified disk extraction index");
        return Ok(());
    }
    db.execute_batch("DELETE FROM objects;DELETE FROM needed_nodes;DELETE FROM needed_ways;DELETE FROM buildings;DELETE FROM failures;DELETE FROM meta;")?;
    db.execute("INSERT INTO meta VALUES('source',?1)", [source_hash])?;
    println!("OSM pass 1/3: selected ways/relations and disk dependency IDs");
    let transaction = db.transaction()?;
    let mut excluded_parts = 0u64;
    source_visit(pbf, |obj| {
        if (obj.is_way() || obj.is_relation())
            && obj.tags().get("building:part").is_some_and(|v| v != "no")
        {
            excluded_parts += 1;
        }
        if building(&obj) {
            save_object(&transaction, &obj, true)?;
            match obj {
                OsmObj::Way(way) => {
                    for id in way.nodes {
                        transaction
                            .prepare_cached("INSERT OR IGNORE INTO needed_nodes VALUES(?1)")?
                            .execute([id.0])?;
                    }
                }
                OsmObj::Relation(relation) => {
                    for member in relation.refs {
                        if let OsmId::Way(id) = member.member {
                            transaction
                                .prepare_cached("INSERT OR IGNORE INTO needed_ways VALUES(?1)")?
                                .execute([id.0])?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    transaction.execute(
        "INSERT INTO meta VALUES('excluded_parts',?1)",
        [excluded_parts.to_string()],
    )?;
    transaction.commit()?;
    println!("OSM pass 2/3: relation member ways and their disk node IDs");
    let transaction = db.transaction()?;
    source_visit(pbf, |obj| {
        if let OsmObj::Way(way) = &obj {
            let needed = transaction
                .prepare_cached("SELECT 1 FROM needed_ways WHERE id=?1")?
                .exists([way.id.0])?;
            if needed {
                save_object(&transaction, &obj, building(&obj))?;
                for id in &way.nodes {
                    transaction
                        .prepare_cached("INSERT OR IGNORE INTO needed_nodes VALUES(?1)")?
                        .execute([id.0])?;
                }
            }
        }
        Ok(())
    })?;
    transaction.commit()?;
    println!("OSM pass 3/3: required nodes only");
    let transaction = db.transaction()?;
    source_visit(pbf, |obj| {
        if let OsmObj::Node(node) = &obj
            && transaction
                .prepare_cached("SELECT 1 FROM needed_nodes WHERE id=?1")?
                .exists([node.id.0])?
        {
            save_object(&transaction, &obj, false)?;
        }
        Ok(())
    })?;
    transaction.execute("INSERT INTO meta VALUES('extracted','1')", [])?;
    transaction.commit()?;
    Ok(())
}
fn object(db: &Connection, kind: u32, id: i64) -> Result<OsmObj> {
    let bytes: Vec<u8> = db
        .prepare_cached("SELECT data FROM objects WHERE kind=?1 AND id=?2")?
        .query_row(params![kind, id], |r| r.get(0))
        .with_context(|| format!("Missing dependency {kind}/{id}"))?;
    ensure!(bytes.len() <= MAX_OBJECT_BYTES, "Oversized dependency");
    Ok(serde_json::from_slice(&bytes)?)
}
fn geometry(db: &Connection, obj: &OsmObj) -> Result<MultiPolygon<f64>> {
    let mut objects = osm::Objects::new();
    let mut retained_bytes = serde_json::to_vec(obj)?.len();
    let mut add_way = |way: osmpbfreader::Way| -> Result<()> {
        ensure!(
            way.nodes.len() <= 100_000,
            "Way dependency exceeds bounded single-building limit"
        );
        retained_bytes = retained_bytes
            .checked_add(
                serde_json::to_vec(&way)?.len()
                    + way.nodes.capacity() * std::mem::size_of::<osmpbfreader::NodeId>(),
            )
            .context("Dependency byte overflow")?;
        ensure!(
            objects.len() < 200_000 && retained_bytes <= 64 * 1024 * 1024,
            "Building dependencies exceed bounded 64 MiB/200000-object limit"
        );
        for id in &way.nodes {
            if !objects.contains_key(&OsmId::Node(*id)) {
                let bytes =
                    db.prepare_cached("SELECT length(data) FROM objects WHERE kind=0 AND id=?1")?
                        .query_row([id.0], |r| r.get::<_, i64>(0))? as usize;
                retained_bytes = retained_bytes
                    .checked_add(bytes + 256)
                    .context("Dependency byte overflow")?;
                ensure!(
                    objects.len() < 200_000 && retained_bytes <= 64 * 1024 * 1024,
                    "Building dependencies exceed bounded 64 MiB/200000-object limit"
                );
                let node = object(db, 0, id.0)?;
                objects.insert(node.id(), node);
            }
        }
        ensure!(
            objects.len() < 200_000 && retained_bytes <= 64 * 1024 * 1024,
            "Building dependencies exceed bounded 64 MiB/200000-object limit"
        );
        objects.insert(OsmId::Way(way.id), OsmObj::Way(way));
        Ok(())
    };
    match obj {
        OsmObj::Way(way) => {
            ensure!(
                way.nodes.len() >= 4 && way.nodes.first() == way.nodes.last(),
                "Open building way"
            );
            add_way(way.clone())?;
            let coordinates = osm::coordinates(way, &objects)?;
            Ok(MultiPolygon(vec![Polygon::new(
                LineString::from(
                    coordinates
                        .into_iter()
                        .map(|p| (p[0], p[1]))
                        .collect::<Vec<_>>(),
                ),
                vec![],
            )]))
        }
        OsmObj::Relation(relation) => {
            ensure!(
                relation.refs.len() <= 10_000,
                "Relation dependency exceeds bounded single-building limit"
            );
            ensure!(
                !relation
                    .refs
                    .iter()
                    .any(|m| matches!(m.member, OsmId::Relation(_))),
                "Nested building relation unsupported"
            );
            for member in &relation.refs {
                if let OsmId::Way(id) = member.member {
                    let OsmObj::Way(way) = object(db, 1, id.0)? else {
                        bail!("Invalid member way")
                    };
                    add_way(way)?;
                }
            }
            osm::relation_polygon(relation, &objects)
        }
        _ => bail!("Building is not way/relation"),
    }
}
fn project_geometry(geometry: &MultiPolygon<f64>) -> MultiPolygon<f64> {
    MultiPolygon(
        geometry
            .0
            .iter()
            .map(|p| {
                let ring = |r: &LineString<f64>| {
                    LineString(
                        r.0.iter()
                            .map(|c| {
                                let [x, y] = mercator(c.x, c.y);
                                Coord { x, y }
                            })
                            .collect(),
                    )
                };
                Polygon::new(ring(p.exterior()), p.interiors().iter().map(ring).collect())
            })
            .collect(),
    )
}
fn normalize_buildings(db: &mut Connection, subset: &[f64], resume: bool) -> Result<()> {
    let subset_key = serde_json::to_string(subset)?;
    let previous: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key='normalized'", [], |r| {
            r.get(0)
        })
        .optional()?;
    if resume && previous.as_deref() == Some(&subset_key) {
        return Ok(());
    }
    db.execute_batch(
        "DELETE FROM buildings;DELETE FROM failures;DELETE FROM meta WHERE key='normalized'",
    )?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let mut cursor = (-1i64, -1i64);
    let mut count = 0usize;
    loop {
        let next:Option<(i64,i64)>=db.query_row("SELECT kind,id FROM objects WHERE building=1 AND (kind,id)>(?1,?2) ORDER BY kind,id LIMIT 1",params![cursor.0,cursor.1],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((kind, id)) = next else { break };
        cursor = (kind, id);
        let gid = format!("{}/{id}", if kind == 1 { "way" } else { "relation" });
        let result = (|| -> Result<()> {
            let obj = object(db, kind as u32, id)?;
            let geo = geometry(db, &obj)?;
            let center = geo.centroid().context("Empty footprint")?;
            if !(subset.is_empty()
                || (center.x() >= subset[0]
                    && center.x() <= subset[2]
                    && center.y() >= subset[1]
                    && center.y() <= subset[3]))
            {
                return Ok(());
            }
            let geo = project_geometry(&geo);
            let rect = geo.bounding_rect().context("Missing footprint bounds")?;
            ensure!(
                geo.unsigned_area().is_finite() && geo.unsigned_area() > 1e-18,
                "Degenerate footprint"
            );
            let [x, y] = mercator(center.x(), center.y());
            let key = leaf_at(x, y);
            let mut properties = buildings::height(
                &json!({"height_m":obj.tags().get("height").and_then(|h|buildings::meters(&json!(h.as_str()))),"building_levels_raw":obj.tags().get("building:levels").map(|v|v.as_str()),"min_height_raw":obj.tags().get("min_height").map(|v|v.as_str())}),
            );
            properties["globalId"] = json!(gid);
            properties["name"] = json!(
                obj.tags()
                    .get("name:ko")
                    .or(obj.tags().get("name"))
                    .map(|v| v.as_str())
            );
            let scale = meter_scale(y);
            let area = geo.unsigned_area() / (scale * scale);
            let geometry = serde_json::to_vec(&geojson::Geometry::from(&geo))?;
            ensure!(
                geometry.len() <= MAX_OBJECT_BYTES,
                "Oversized normalized footprint"
            );
            db.execute("INSERT INTO buildings(gid,x,y,west,north,east,south,height,area,geometry,properties)VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",params![gid,key.x,key.y,rect.min().x,rect.min().y,rect.max().x,rect.max().y,properties["renderHeight"].as_f64(),area,geometry,serde_json::to_vec(&properties)?])?;
            count += 1;
            Ok(())
        })();
        if let Err(error) = result {
            db.execute(
                "INSERT INTO failures VALUES(?1,?2)",
                params![gid, error.to_string()],
            )?;
        }
        if count > 0 && count.is_multiple_of(100_000) {
            println!("Normalized {count} buildings");
        }
    }
    db.execute("INSERT INTO meta VALUES('normalized',?1)", [subset_key])?;
    db.execute_batch("COMMIT")?;
    println!("Normalized {count} canonical building IDs");
    Ok(())
}

/// Decoded DSM cache has a hard four-cell limit (~198 MiB). Missing cells and
/// NaN values propagate validity; they never become fabricated zero terrain.
struct Dsm {
    rasters: Vec<Raster>,
    loaded: BTreeMap<usize, Vec<f32>>,
    lru: VecDeque<usize>,
    nodata: Vec<Option<f32>>,
    west: f64,
    north: f64,
    step: f64,
    columns: usize,
    cells: Vec<Option<usize>>,
}
impl Dsm {
    fn open(folder: &Path) -> Result<Self> {
        let mut paths = fs::read_dir(folder)?
            .map(|e| e.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        paths.retain(|p| p.extension().is_some_and(|e| e == "tif"));
        paths.sort();
        let rasters = paths
            .iter()
            .map(|p| Raster::inspect(p))
            .collect::<Result<Vec<_>>>()?;
        let nodata = paths
            .iter()
            .map(|p| -> Result<Option<f32>> {
                let mut decoder =
                    tiff::decoder::Decoder::new(std::io::BufReader::new(fs::File::open(p)?))?;
                Ok(decoder
                    .get_tag_ascii_string(tiff::tags::Tag::Unknown(42113))
                    .ok()
                    .and_then(|v| v.trim_matches('\0').parse().ok()))
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(!rasters.is_empty(), "No retained DSM rasters");
        let west = rasters.iter().map(|r| r.west).fold(f64::INFINITY, f64::min);
        let north = rasters
            .iter()
            .map(|r| r.north)
            .fold(f64::NEG_INFINITY, f64::max);
        let step = rasters[0].step;
        let side = step * 3600.;
        let columns = rasters
            .iter()
            .map(|r| ((r.west - west) / side).round() as usize + 1)
            .max()
            .unwrap();
        let rows = rasters
            .iter()
            .map(|r| ((north - r.north) / side).round() as usize + 1)
            .max()
            .unwrap();
        let mut cells = vec![None; columns * rows];
        for (index, raster) in rasters.iter().enumerate() {
            let col = (raster.west - west) / side;
            let row = (north - raster.north) / side;
            ensure!(
                (raster.step - step).abs() < 1e-12
                    && (col - col.round()).abs() < 1e-8
                    && (row - row.round()).abs() < 1e-8,
                "DSM cells are not aligned to a shared pixel-center lattice"
            );
            cells[row.round() as usize * columns + col.round() as usize] = Some(index);
        }
        Ok(Self {
            rasters,
            loaded: BTreeMap::new(),
            lru: VecDeque::new(),
            nodata,
            west,
            north,
            step,
            columns,
            cells,
        })
    }
    fn pixel(&mut self, lon: f64, lat: f64) -> Result<Option<f32>> {
        let col = ((lon - self.west) / (self.step * 3600.)).floor();
        let row = ((self.north - lat) / (self.step * 3600.)).floor();
        if col < 0. || row < 0. || col >= self.columns as f64 {
            return Ok(None);
        }
        let Some(index) = self
            .cells
            .get(row as usize * self.columns + col as usize)
            .copied()
            .flatten()
        else {
            return Ok(None);
        };
        let raster = &self.rasters[index];
        let width = raster.width;
        let x = ((lon - raster.west) / raster.step).floor() as usize;
        let y = ((raster.north - lat) / raster.step).floor() as usize;
        if !self.loaded.contains_key(&index) {
            while self.loaded.len() >= 4 {
                let evicted = self.lru.pop_front().context("DSM cache order")?;
                self.loaded.remove(&evicted);
            }
            let mut decoder = tiff::decoder::Decoder::new(std::io::BufReader::new(
                fs::File::open(&self.rasters[index].path)?,
            ))?;
            let tiff::decoder::DecodingResult::F32(values) = decoder.read_image()? else {
                bail!("Expected Float32 DSM")
            };
            ensure!(
                values.len() == self.rasters[index].width * self.rasters[index].height,
                "Incomplete DSM cell"
            );
            self.loaded.insert(index, values);
        }
        self.lru.retain(|i| *i != index);
        self.lru.push_back(index);
        Ok(self.loaded[&index]
            .get(y * width + x)
            .copied()
            .filter(|v| v.is_finite() && self.nodata[index] != Some(*v)))
    }
    fn sample_lnglat(&mut self, lon: f64, lat: f64) -> Result<Option<f32>> {
        let step = self.step;
        // PixelIsPoint and PixelIsArea are already normalized by Raster::inspect
        // to one west/north pixel-edge origin, so interpolation must use that
        // lattice rather than an assumed half-arcsecond longitude origin.
        let snap = |v: f64| {
            if (v - v.round()).abs() < 1e-7 {
                v.round()
            } else {
                v
            }
        };
        let c = snap((lon - self.west) / step - 0.5);
        let r = snap((self.north - lat) / step - 0.5);
        let a = c.floor();
        let b = r.floor();
        let fx = c - a;
        let fz = r - b;
        let mut value = 0.;
        for (dc, dr, weight) in [
            (0., 0., (1. - fx) * (1. - fz)),
            (1., 0., fx * (1. - fz)),
            (0., 1., (1. - fx) * fz),
            (1., 1., fx * fz),
        ] {
            if weight < 1e-12 {
                continue;
            }
            let Some(v) = self.pixel(
                self.west + (a + dc + 0.5) * step,
                self.north - (b + dr + 0.5) * step,
            )?
            else {
                return Ok(None);
            };
            value += v as f64 * weight;
        }
        Ok(Some(value as f32))
    }
}
#[derive(Clone)]
struct Ground {
    key: Key,
    values: Vec<f32>,
    valid: Vec<u8>,
}
impl Ground {
    fn empty(key: Key) -> Self {
        Self {
            key,
            values: vec![0.; GRID * GRID],
            valid: vec![0; GRID * GRID],
        }
    }
    fn sample(&self, x: f64, y: f64) -> Option<f64> {
        let [ox, _, oy] = self.key.origin();
        let side = 1. / (1u32 << self.key.z) as f64;
        let c = (x - ox) / side * 128.;
        let r = (y - oy) / side * 128.;
        if c < -1e-6 || r < -1e-6 || c > 128. + 1e-6 || r > 128. + 1e-6 {
            return None;
        }
        let a = (c.clamp(0., 128.).floor() as usize).min(127);
        let b = (r.clamp(0., 128.).floor() as usize).min(127);
        let fx = c - a as f64;
        let fz = r - b as f64;
        let ids = if fx + fz <= 1. {
            [b * GRID + a, b * GRID + a + 1, (b + 1) * GRID + a]
        } else {
            [(b + 1) * GRID + a + 1, (b + 1) * GRID + a, b * GRID + a + 1]
        };
        if ids.iter().any(|i| self.valid[*i] == 0) {
            return None;
        }
        let v = ids.map(|i| self.values[i] as f64);
        Some(if fx + fz <= 1. {
            v[0] + (v[1] - v[0]) * fx + (v[2] - v[0]) * fz
        } else {
            v[0] + (v[1] - v[0]) * (1. - fx) + (v[2] - v[0]) * (1. - fz)
        })
    }
}
fn valid_filter(raw: &[f32], valid: &[u8], size: usize) -> (Vec<f32>, Vec<u8>) {
    let morph = |input: &[f32], mask: &[u8], minimum: bool| {
        let mut out = vec![0.; input.len()];
        let mut valid = vec![0; input.len()];
        for row in 2..size - 2 {
            for col in 2..size - 2 {
                let mut value = if minimum {
                    f32::INFINITY
                } else {
                    f32::NEG_INFINITY
                };
                let mut ok = true;
                for r in row - 2..=row + 2 {
                    for c in col - 2..=col + 2 {
                        let i = r * size + c;
                        if mask[i] == 0 {
                            ok = false;
                        } else {
                            value = if minimum {
                                value.min(input[i])
                            } else {
                                value.max(input[i])
                            };
                        }
                    }
                }
                if ok {
                    out[row * size + col] = value;
                    valid[row * size + col] = 1;
                }
            }
        }
        (out, valid)
    };
    let (eroded, mask) = morph(raw, valid, true);
    let (opened, mask) = morph(&eroded, &mask, false);
    let mut out = vec![0.; raw.len()];
    let mut result = vec![0; raw.len()];
    for row in 5..size - 5 {
        for col in 5..size - 5 {
            let mut sum = 0.;
            let mut ok = true;
            for r in row - 1..=row + 1 {
                for c in col - 1..=col + 1 {
                    let i = r * size + c;
                    if mask[i] == 0 {
                        ok = false;
                    }
                    sum +=
                        opened[i] * if r == row { 2. } else { 1. } * if c == col { 2. } else { 1. };
                }
            }
            let i = row * size + col;
            if ok && valid[i] != 0 {
                out[i] = (sum / 16.).min(raw[i]);
                result[i] = 1;
            }
        }
    }
    (out, result)
}
fn leaf_ground(dsm: &mut Dsm, key: Key) -> Result<Ground> {
    let size = GRID + HALO * 2;
    let [ox, _, oy] = key.origin();
    let step = 2f64.powi(-20);
    let mut raw = vec![0.; size * size];
    let mut mask = vec![0; size * size];
    for r in 0..size {
        let lat = latitude(oy + (r as f64 - HALO as f64) * step).to_degrees();
        for c in 0..size {
            if let Some(v) =
                dsm.sample_lnglat((ox + (c as f64 - HALO as f64) * step) * 360. - 180., lat)?
            {
                raw[r * size + c] = v;
                mask[r * size + c] = 1;
            }
        }
    }
    let (filtered, valid) = valid_filter(&raw, &mask, size);
    let mut ground = Ground::empty(key);
    for r in 0..GRID {
        let scale = meter_scale(oy + r as f64 * step);
        for c in 0..GRID {
            let source = (r + HALO) * size + c + HALO;
            let i = r * GRID + c;
            ground.valid[i] = valid[source];
            ground.values[i] = (filtered[source] as f64 * scale) as f32;
        }
    }
    Ok(ground)
}
fn parent_ground(key: Key, children: &[Ground; 4]) -> Ground {
    let mut ground = Ground::empty(key);
    for r in 0..GRID {
        for c in 0..GRID {
            let child = usize::from(c > 64) + 2 * usize::from(r > 64);
            let cc = if c > 64 { (c - 64) * 2 } else { c * 2 };
            let rr = if r > 64 { (r - 64) * 2 } else { r * 2 };
            let i = rr * GRID + cc;
            ground.values[r * GRID + c] = children[child].values[i];
            ground.valid[r * GRID + c] = children[child].valid[i];
        }
    }
    ground
}
fn ground_path(out: &Path, key: Key, suffix: &str) -> PathBuf {
    out.join(format!("ground/{}.{}", key.name(), suffix))
}
fn save_ground(out: &Path, ground: &Ground) -> Result<()> {
    write(
        ground_path(out, ground.key, "bin"),
        float_bytes(&ground.values),
    )?;
    write(ground_path(out, ground.key, "valid"), &ground.valid)
}
fn load_ground(out: &Path, key: Key) -> Result<Ground> {
    let bytes = fs::read(ground_path(out, key, "bin"))?;
    let valid = fs::read(ground_path(out, key, "valid"))?;
    ensure!(
        bytes.len() == GRID * GRID * 4 && valid.len() == GRID * GRID,
        "Ground dimensions"
    );
    Ok(Ground {
        key,
        values: bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect(),
        valid,
    })
}
pub(crate) struct GroundCache<'a> {
    out: &'a Path,
    loaded: BTreeMap<Key, Ground>,
    lru: VecDeque<Key>,
}
impl<'a> GroundCache<'a> {
    pub(crate) fn new(out: &'a Path) -> Self {
        Self {
            out,
            loaded: BTreeMap::new(),
            lru: VecDeque::new(),
        }
    }
    pub(crate) fn sample(&mut self, x: f64, y: f64) -> Result<Option<f64>> {
        self.sample_at_z(x, y, LEAF_Z)
    }
    pub(crate) fn sample_at_z(&mut self, x: f64, y: f64, z: u32) -> Result<Option<f64>> {
        let n = (1u32 << z) as f64;
        let key = Key {
            z,
            x: (x * n).floor().clamp(0., n - 1.) as u32,
            y: (y * n).floor().clamp(0., n - 1.) as u32,
        };
        if !self.loaded.contains_key(&key) {
            if !ground_path(self.out, key, "bin").exists() {
                return Ok(None);
            }
            while self.loaded.len() >= 4 {
                if let Some(key) = self.lru.pop_front() {
                    self.loaded.remove(&key);
                }
            }
            self.loaded.insert(key, load_ground(self.out, key)?);
        }
        self.lru.retain(|k| *k != key);
        self.lru.push_back(key);
        Ok(self.loaded[&key].sample(x, y))
    }
}
fn packed_vertex(out: &mut Vec<u8>, p: [f32; 3], color: [f32; 3], id: u32) {
    for value in p.into_iter().chain(color) {
        out.extend(value.to_le_bytes());
    }
    out.extend(id.to_le_bytes());
}
fn terrain_mesh(ground: &Ground) -> (Vec<u8>, Vec<u32>) {
    let mut vertices = Vec::with_capacity((GRID * GRID + GRID * 8) * 28);
    let mut indices = Vec::with_capacity(128 * 128 * 6 + 128 * 4 * 6);
    let side = 1. / (1u32 << ground.key.z) as f64;
    for r in 0..GRID {
        for c in 0..GRID {
            let y = ground.values[r * GRID + c];
            let physical = y as f64 / meter_scale(ground.key.origin()[2] + r as f64 / 128. * side);
            let t = (physical / 1800.).clamp(0., 1.) as f32;
            packed_vertex(
                &mut vertices,
                [
                    (c as f64 / 128. * side) as f32,
                    y,
                    (r as f64 / 128. * side) as f32,
                ],
                [0.30 + 0.28 * t, 0.49 + 0.10 * t, 0.34 + 0.15 * t],
                0,
            );
        }
    }
    for r in 0..128 {
        for c in 0..128 {
            let nw = (r * GRID + c) as u32;
            let sw = nw + GRID as u32;
            let ne = nw + 1;
            let se = sw + 1;
            for tri in [[nw, sw, ne], [ne, sw, se]] {
                if tri.iter().all(|i| ground.valid[*i as usize] != 0) {
                    indices.extend(tri);
                }
            }
        }
    }
    // Skirts only close rendered edges. Ground samplers above ignore skirt Y.
    let skirt_meters = (side / meter_scale(ground.key.origin()[2]) / 128. * 2.).max(60.);
    for edge in 0..4 {
        for i in 0..128 {
            let (a, b) = match edge {
                0 => (i, i + 1),
                1 => (i * GRID + 128, (i + 1) * GRID + 128),
                2 => (128 * GRID + i, 128 * GRID + i + 1),
                _ => (i * GRID, (i + 1) * GRID),
            };
            if ground.valid[a] == 0 || ground.valid[b] == 0 {
                continue;
            }
            let start = (vertices.len() / 28) as u32;
            for index in [a, b] {
                let c = index % GRID;
                let r = index / GRID;
                let world_y = ground.key.origin()[2] + r as f64 / 128. * side;
                packed_vertex(
                    &mut vertices,
                    [
                        (c as f64 / 128. * side) as f32,
                        ground.values[index] - (skirt_meters * meter_scale(world_y)) as f32,
                        (r as f64 / 128. * side) as f32,
                    ],
                    [0.28, 0.40, 0.29],
                    0,
                );
            }
            indices.extend([a as u32, b as u32, start, start, b as u32, start + 1]);
        }
    }
    (vertices, indices)
}
fn payload(out: &Path, url: &str, raw: &[u8]) -> Result<Value> {
    let compressed = gzip(raw, 6)?;
    write(out.join(url), &compressed)?;
    Ok(
        json!({"url":url,"byteLength":raw.len(),"compressedByteLength":compressed.len(),"sha256":sha(&compressed),"uncompressedSha256":sha(raw)}),
    )
}
fn terrain_resource(out: &Path, ground: &Ground) -> Result<Value> {
    if !ground.valid.contains(&1) {
        return Ok(Value::Null);
    }
    let key = ground.key.name();
    let (vertices, indices) = terrain_mesh(ground);
    if indices.is_empty() {
        return Ok(Value::Null);
    }
    let index_bytes: Vec<u8> = indices.iter().flat_map(|v| v.to_le_bytes()).collect();
    let vertex = payload(out, &format!("terrain/{key}.vertices.bin.gz"), &vertices)?;
    let index = payload(out, &format!("terrain/{key}.indices.bin.gz"), &index_bytes)?;
    let grid = payload(
        out,
        &format!("terrain/{key}.ground.bin.gz"),
        &float_bytes(&ground.values),
    )?;
    let valid = payload(out, &format!("terrain/{key}.valid.bin.gz"), &ground.valid)?;
    let cpu = vertices.len() + index_bytes.len() + ground.values.len() * 4 + ground.valid.len();
    let gpu = vertices.len() + index_bytes.len();
    let transient = cpu * 4
        + 2 * (vertex["compressedByteLength"].as_u64().unwrap() as usize
            + index["compressedByteLength"].as_u64().unwrap() as usize
            + grid["compressedByteLength"].as_u64().unwrap() as usize
            + valid["compressedByteLength"].as_u64().unwrap() as usize);
    Ok(
        json!({"key":format!("terrain:{key}"),"origin":ground.key.origin(),"bounds":ground.key.bounds(),"vertices":vertex,"indices":index,"ground":grid,"validity":valid,"gridSize":GRID,"vertexStride":28,"vertexCount":vertices.len()/28,"indexCount":indices.len(),"cpuBytes":cpu,"gpuBytes":gpu,"transientBytes":transient,"work":indices.len()}),
    )
}

#[derive(Clone)]
struct Building {
    gid: String,
    bounds: [f64; 4],
    geometry: Vec<u8>,
    properties: Value,
    detail_keys: Vec<String>,
    terrain_keys: Vec<String>,
    source_key: String,
    area: f64,
}
fn row_building(row: &rusqlite::Row<'_>) -> rusqlite::Result<Building> {
    let properties: Vec<u8> = row.get(6)?;
    let json_error = |error: serde_json::Error| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Blob, Box::new(error))
    };
    Ok(Building {
        gid: row.get(0)?,
        bounds: [row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?],
        geometry: row.get(5)?,
        properties: serde_json::from_slice(&properties).map_err(json_error)?,
        detail_keys: serde_json::from_str(
            &row.get::<_, Option<String>>(7)?
                .unwrap_or_else(|| "[]".into()),
        )
        .map_err(json_error)?,
        terrain_keys: serde_json::from_str(
            &row.get::<_, Option<String>>(8)?
                .unwrap_or_else(|| "[]".into()),
        )
        .map_err(json_error)?,
        source_key: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
        area: row.get(10)?,
    })
}
const BUILDING_COLUMNS: &str =
    "gid,west,north,east,south,geometry,properties,detail_keys,terrain_keys,source_key,area";
fn dependencies(bounds: [f64; 4]) -> Vec<String> {
    let a = leaf_at(bounds[0], bounds[1]);
    let b = leaf_at(bounds[2], bounds[3]);
    let mut keys = Vec::new();
    for y in a.y..=b.y {
        for x in a.x..=b.x {
            keys.push(format!("terrain:13/{x}/{y}"));
        }
    }
    keys
}
fn detail_mesh(
    building: &Building,
    key: Key,
    feature: u32,
    cache: &mut GroundCache<'_>,
) -> Result<Vec<u8>> {
    let geometry = buildings::polygon_from(&serde_json::from_slice(&building.geometry)?)?;
    let [ox, _, oy] = key.origin();
    let roof = building.properties["renderHeight"]
        .as_f64()
        .context("Roof")?;
    let floor = building.properties["minHeight"].as_f64().context("Floor")?;
    let color = if building.properties["source"] == "unknown" {
        [0.72, 0.77, 0.79]
    } else {
        [0.88, 0.90, 0.91]
    };
    let mut bytes = Vec::new();
    for polygon in geometry.0 {
        for triangle in polygon.earcut_triangles() {
            for p in [triangle.v1(), triangle.v2(), triangle.v3()] {
                let ground = cache
                    .sample(p.x, p.y)?
                    .context("Missing ground at roof vertex")?;
                packed_vertex(
                    &mut bytes,
                    [
                        (p.x - ox) as f32,
                        (ground + roof * meter_scale(p.y)) as f32,
                        (p.y - oy) as f32,
                    ],
                    color,
                    feature,
                );
            }
        }
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            for edge in ring.0.windows(2) {
                let [a, b] = [edge[0], edge[1]];
                if (a.x - b.x).hypot(a.y - b.y) < 1e-12 {
                    continue;
                }
                let ga = cache
                    .sample(a.x, a.y)?
                    .context("Missing ground at wall vertex")?;
                let gb = cache
                    .sample(b.x, b.y)?
                    .context("Missing ground at wall vertex")?;
                for (p, ground, height) in [
                    (a, ga, floor),
                    (b, gb, floor),
                    (b, gb, roof),
                    (a, ga, floor),
                    (b, gb, roof),
                    (a, ga, roof),
                ] {
                    packed_vertex(
                        &mut bytes,
                        [
                            (p.x - ox) as f32,
                            (ground + height * meter_scale(p.y)) as f32,
                            (p.y - oy) as f32,
                        ],
                        color,
                        feature,
                    );
                }
            }
        }
    }
    ensure!(
        !bytes.is_empty() && bytes.len().is_multiple_of(84),
        "Invalid detail mesh"
    );
    ensure!(
        bytes.chunks_exact(28).all(|v| v[..24]
            .chunks_exact(4)
            .all(|b| f32::from_le_bytes(b.try_into().unwrap()).is_finite())),
        "Detailed coordinates overflow Float32 representation"
    );
    Ok(bytes)
}
fn local_metadata(building: &Building, key: Key, id: u32) -> Value {
    let [ox, _, oy] = key.origin();
    let [w, n, e, s] = building.bounds;
    let mut value = building.properties.clone();
    value["id"] = json!(id);
    value["globalId"] = json!(building.gid);
    value["bounds"] = json!([w - ox, n - oy, e - ox, s - oy]);
    value["center"] = json!([(w + e) / 2. - ox, (n + s) / 2. - oy]);
    value["areaMeters2"] = json!(building.area);
    value["heightMeters"] = building.properties["renderHeight"].clone();
    value["detailPieceKeys"] = json!(building.detail_keys);
    value["terrainKeys"] = json!(building.terrain_keys);
    value["sourceKey"] = json!(building.source_key);
    value
}
fn detailed_leaf(db: &Connection, out: &Path, key: Key) -> Result<Vec<Value>> {
    let mut cursor = String::new();
    let mut cache = GroundCache::new(out);
    let mut results = Vec::new();
    let mut raw = Vec::new();
    let mut records = Vec::new();
    let mut shard = 0usize;
    let mut metadata_size = 0usize;
    let save = |raw: &mut Vec<u8>,
                records: &mut Vec<Building>,
                shard: &mut usize,
                results: &mut Vec<Value>|
     -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let source = format!("detail:{}:{}", key.name(), *shard);
        let stem = format!("buildings/{}-{}", key.name(), *shard);
        let max_bytes = MAX_CHUNK / 84 * 84;
        let pieces = raw.len().div_ceil(max_bytes);
        let piece_keys: Vec<String> = (0..pieces)
            .map(|i| {
                if pieces == 1 {
                    source.clone()
                } else {
                    format!("{source}:piece{i}")
                }
            })
            .collect();
        for record in records.iter_mut() {
            record.source_key = source.clone();
            record.detail_keys = piece_keys.clone();
            record.terrain_keys = dependencies(record.bounds);
            ensure!(
                record.terrain_keys.len() <= 1024,
                "Building terrain dependencies exceed bounded single-object limit"
            );
            db.execute(
                "UPDATE buildings SET detail_keys=?1,terrain_keys=?2,source_key=?3 WHERE gid=?4",
                params![
                    serde_json::to_string(&piece_keys)?,
                    serde_json::to_string(&record.terrain_keys)?,
                    source,
                    record.gid
                ],
            )?;
        }
        for (part, chunk) in raw.chunks(max_bytes).enumerate() {
            let part_stem = if pieces == 1 {
                stem.clone()
            } else {
                format!("{stem}-piece{part}")
            };
            let ids: BTreeSet<u32> = chunk
                .chunks_exact(28)
                .map(|v| u32::from_le_bytes(v[24..28].try_into().unwrap()))
                .collect();
            let metadata: Vec<_> = records
                .iter()
                .enumerate()
                .filter(|(i, _)| ids.contains(&((*i + 1) as u32)))
                .map(|(i, b)| local_metadata(b, key, (i + 1) as u32))
                .collect();
            let document = json!({"formatVersion":2,"key":piece_keys[part],"origin":key.origin(),"buildings":metadata});
            let metadata_bytes = serde_json::to_vec(&document)?;
            ensure!(
                metadata_bytes.len() <= MAX_CHUNK,
                "Detailed metadata exceeds 4 MiB"
            );
            let mesh = payload(out, &format!("{part_stem}.bin.gz"), chunk)?;
            let meta = payload(out, &format!("{part_stem}.json.gz"), &metadata_bytes)?;
            let terrain_keys: Vec<String> = records
                .iter()
                .flat_map(|r| r.terrain_keys.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let bounds = union_bounds(records);
            // CPU owner includes packed mesh, feature-range index and parsed
            // metadata. Decode/import reservation additionally covers both
            // network bytes and temporary normal accumulation.
            let cpu = chunk.len() * 2 + meta["byteLength"].as_u64().unwrap() as usize * 3;
            let transient = (chunk.len() + metadata_bytes.len()) * 4
                + 2 * (mesh["compressedByteLength"].as_u64().unwrap() as usize
                    + meta["compressedByteLength"].as_u64().unwrap() as usize);
            results.push(json!({"key":piece_keys[part],"sourceKey":source,"origin":key.origin(),"bounds":bounds,"mesh":mesh,"metadata":meta,"terrainKeys":terrain_keys,"vertexStride":28,"vertexCount":chunk.len()/28,"buildingCount":metadata.len(),"cpuBytes":cpu,"gpuBytes":chunk.len(),"transientBytes":transient,"work":chunk.len()/28}));
        }
        raw.clear();
        records.clear();
        *shard += 1;
        Ok(())
    };
    loop {
        let sql = format!(
            "SELECT {BUILDING_COLUMNS} FROM buildings WHERE x=?1 AND y=?2 AND gid>?3 ORDER BY gid LIMIT 1"
        );
        let next = db
            .prepare_cached(&sql)?
            .query_row(params![key.x, key.y, cursor], row_building)
            .optional()?;
        let Some(mut record) = next else { break };
        cursor = record.gid.clone();
        // A single oversized building is streamed into triangle-aligned pieces;
        // all pieces retain its canonical ID and completion group.
        let mesh = match detail_mesh(&record, key, (records.len() + 1) as u32, &mut cache) {
            Ok(mesh) => mesh,
            Err(error) => {
                db.execute(
                    "INSERT OR REPLACE INTO failures VALUES(?1,?2)",
                    params![record.gid, error.to_string()],
                )?;
                continue;
            }
        };
        // Triangulation consumed the geometry. Keeping geometry blobs across
        // 900 records would defeat the packed-mesh shard memory limit.
        record.geometry = Vec::new();
        let terrain_keys = dependencies(record.bounds);
        let estimate = serde_json::to_vec(&record.properties)?.len()
            + terrain_keys.iter().map(|v| v.len() + 4).sum::<usize>()
            + 512
            + mesh.len().div_ceil(MAX_CHUNK / 84 * 84) * 64;
        if terrain_keys.len() > 1024 || estimate > MAX_CHUNK - 65536 {
            db.execute(
                "INSERT OR REPLACE INTO failures VALUES(?1,?2)",
                params![
                    record.gid,
                    "Building completion metadata exceeds bounded single-object limit"
                ],
            )?;
            continue;
        }
        if !records.is_empty()
            && (records.len() >= MAX_BUILDINGS
                || raw.len() + mesh.len() > MAX_CHUNK
                || metadata_size + estimate > MAX_CHUNK - 65536)
        {
            save(&mut raw, &mut records, &mut shard, &mut results)?;
            metadata_size = 0;
            // Feature slot changed after flushing; patch the already generated
            // wire IDs without regenerating geographic triangulation.
            let mut mesh = mesh;
            for vertex in mesh.chunks_exact_mut(28) {
                vertex[24..28].copy_from_slice(&1u32.to_le_bytes());
            }
            raw.extend(mesh);
        } else {
            raw.extend(mesh);
        }
        records.push(record);
        metadata_size += estimate;
        if raw.len() > MAX_CHUNK {
            save(&mut raw, &mut records, &mut shard, &mut results)?;
            metadata_size = 0;
        }
    }
    save(&mut raw, &mut records, &mut shard, &mut results)?;
    Ok(results)
}
fn union_bounds(records: &[Building]) -> [f64; 4] {
    [
        records
            .iter()
            .map(|r| r.bounds[0])
            .fold(f64::INFINITY, f64::min),
        records
            .iter()
            .map(|r| r.bounds[1])
            .fold(f64::INFINITY, f64::min),
        records
            .iter()
            .map(|r| r.bounds[2])
            .fold(f64::NEG_INFINITY, f64::max),
        records
            .iter()
            .map(|r| r.bounds[3])
            .fold(f64::NEG_INFINITY, f64::max),
    ]
}
fn overview_node(db: &Connection, out: &Path, key: Key) -> Result<Vec<Value>> {
    let shift = LEAF_Z - key.z;
    let minx = key.x << shift;
    let miny = key.y << shift;
    let maxx = (key.x + 1) << shift;
    // Disk partition quotas prevent high-rise cities from replacing every
    // representative in rural/outer screen regions. Each region has a stable
    // ranking, followed by screen-space quotas in the Rust runtime.
    let bins = (1u32 << shift).min(8);
    let span = (maxx - minx) / bins;
    let regions: Vec<_> = (0..bins)
        .flat_map(|row| {
            (0..bins).map(move |col| {
                (
                    minx + col * span,
                    minx + (col + 1) * span,
                    miny + row * span,
                    miny + (row + 1) * span,
                )
            })
        })
        .collect();
    let selected_columns = BUILDING_COLUMNS.replace("geometry,", "X'' AS geometry,");
    let sql = format!(
        "SELECT {selected_columns} FROM buildings WHERE x>=?1 AND x<?2 AND y>=?3 AND y<?4 ORDER BY height DESC,area DESC,gid LIMIT ?5"
    );
    let mut statement = db.prepare(&sql)?;
    let mut cache = GroundCache::new(out);
    let mut records = Vec::new();
    let mut bytes = Vec::new();
    let mut slots = BTreeMap::new();
    let mut results = Vec::new();
    let mut chunk = 0usize;
    let mut metadata_size = 0usize;
    let save = |records: &mut Vec<Value>,
                bytes: &mut Vec<u8>,
                slots: &mut BTreeMap<String, u32>,
                chunk: &mut usize,
                results: &mut Vec<Value>|
     -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let resource = format!("overview:{}:{}", key.name(), *chunk);
        let stem = format!("overview/{}-{}", key.name(), *chunk);
        let meta_bytes = serde_json::to_vec(
            &json!({"formatVersion":2,"key":resource,"origin":key.origin(),"buildings":records,"sourceSlots":slots}),
        )?;
        ensure!(
            meta_bytes.len() <= MAX_CHUNK,
            "Overview metadata exceeds 4 MiB"
        );
        let instances = payload(out, &format!("{stem}.bin.gz"), bytes)?;
        let metadata = payload(out, &format!("{stem}.json.gz"), &meta_bytes)?;
        let cpu = bytes.len() * 2 + meta_bytes.len() * 3;
        let transient = (bytes.len() + meta_bytes.len()) * 4
            + 2 * (instances["compressedByteLength"].as_u64().unwrap() as usize
                + metadata["compressedByteLength"].as_u64().unwrap() as usize);
        results.push(json!({"key":resource,"origin":key.origin(),"bounds":key.bounds(),"instances":instances,"metadata":metadata,"instanceStride":56,"instanceCount":records.len(),"cpuBytes":cpu,"gpuBytes":bytes.len(),"transientBytes":transient,"work":records.len()*36}));
        records.clear();
        bytes.clear();
        slots.clear();
        *chunk += 1;
        Ok(())
    };
    for (minx, maxx, miny, maxy) in regions {
        let rows = statement.query_map(
            params![
                minx,
                maxx,
                miny,
                maxy,
                if key.z == LEAF_Z {
                    100_000_000i64
                } else {
                    (REPRESENTATIVES / (bins * bins) as usize) as i64
                }
            ],
            row_building,
        )?;
        for row in rows {
            let record = row?;
            let [w, n, e, s] = record.bounds;
            let [ox, _, oy] = key.origin();
            let source = if record.source_key.is_empty() {
                format!("unavailable:{}", record.gid)
            } else {
                record.source_key.clone()
            };
            let estimated_metadata =
                serde_json::to_vec(&local_metadata(&record, key, 1))?.len() + 128;
            ensure!(
                estimated_metadata < MAX_CHUNK - 262144,
                "Single overview metadata record exceeds bounded chunk"
            );
            if !bytes.is_empty()
                && (bytes.len() + 56 > MAX_CHUNK
                    || records.len() >= 4096
                    || metadata_size + estimated_metadata > MAX_CHUNK - 262144
                    || (!slots.contains_key(&source) && slots.len() >= 1023))
            {
                save(
                    &mut records,
                    &mut bytes,
                    &mut slots,
                    &mut chunk,
                    &mut results,
                )?;
                metadata_size = 0;
            }
            let mut floors = [0.; 4];
            let mut roofs = [0.; 4];
            let mut valid = true;
            let minimum = record.properties["minHeight"].as_f64().unwrap_or(0.);
            let roof = record.properties["renderHeight"].as_f64().unwrap_or(1.5);
            for (i, (x, y)) in [(w, n), (w, s), (e, n), (e, s)].into_iter().enumerate() {
                let Some(ground) = cache.sample_at_z(x, y, key.z)? else {
                    valid = false;
                    break;
                };
                floors[i] = (ground + minimum * meter_scale(y)) as f32;
                roofs[i] = (ground + roof * meter_scale(y)) as f32;
            }
            if !valid {
                db.execute(
                    "INSERT OR REPLACE INTO failures VALUES(?1,?2)",
                    params![
                        format!("overview:{}:{}", key.name(), record.gid),
                        "NoData at overview corner for selected terrain LOD"
                    ],
                )?;
                continue;
            }
            let bounds = [
                (w - ox) as f32,
                (n - oy) as f32,
                (e - ox) as f32,
                (s - oy) as f32,
            ];
            if !bounds
                .iter()
                .chain(floors.iter())
                .chain(roofs.iter())
                .all(|v| v.is_finite())
                || bounds[0] >= bounds[2]
                || bounds[1] >= bounds[3]
                || (0..4).any(|i| floors[i] >= roofs[i])
            {
                db.execute(
                    "INSERT OR REPLACE INTO failures VALUES(?1,?2)",
                    params![
                        format!("overview:{}:{}", key.name(), record.gid),
                        "Overview bounds/height lose Float32 representation"
                    ],
                )?;
                continue;
            }
            let next = (slots.len() + 1) as u32;
            let slot = *slots.entry(source).or_insert(next);
            for value in bounds.into_iter().chain(floors).chain(roofs) {
                bytes.extend(value.to_le_bytes());
            }
            bytes.extend(if record.properties["source"] == "unknown" {
                [184, 196, 201, 255]
            } else {
                [224, 230, 232, 255]
            });
            bytes.extend(slot.to_le_bytes());
            let mut metadata = local_metadata(&record, key, (records.len() + 1) as u32);
            metadata["sourceSlot"] = json!(slot);
            metadata_size += estimated_metadata;
            records.push(metadata);
        }
    }
    save(
        &mut records,
        &mut bytes,
        &mut slots,
        &mut chunk,
        &mut results,
    )?;
    Ok(results)
}

fn node_stub(page: &Value, page_bytes: &[u8]) -> Value {
    let resources = page["overview"]
        .as_array()
        .into_iter()
        .flatten()
        .chain((!page["terrain"].is_null()).then_some(&page["terrain"]));
    let mut cpu = 0u64;
    let mut gpu = 0u64;
    let mut work = 0u64;
    let mut transient = 0u64;
    for resource in resources {
        cpu += resource["cpuBytes"].as_u64().unwrap_or(0);
        gpu += resource["gpuBytes"].as_u64().unwrap_or(0);
        work += resource["work"].as_u64().unwrap_or(0);
        transient = transient.max(resource["transientBytes"].as_u64().unwrap_or(0));
    }
    json!({"key":page["key"],"origin":page["origin"],"bounds":page["bounds"],"url":format!("nodes/{}.json",page["key"].as_str().unwrap()),"pageBytes":page_bytes.len(),"pageSha256":sha(page_bytes),"estimatedCpuBytes":cpu,"estimatedGpuBytes":gpu,"transientBytes":transient,"work":work})
}
fn leaves(dsm: &Dsm, db: &Connection, subset: &[f64]) -> Result<BTreeSet<Key>> {
    let mut leaves = BTreeSet::new();
    for raster in &dsm.rasters {
        let west = raster.west;
        let north = raster.north;
        let east = west + raster.width as f64 * raster.step;
        let south = north - raster.height as f64 * raster.step;
        let (west, south, east, north) = if subset.is_empty() {
            (west, south, east, north)
        } else {
            (
                west.max(subset[0]),
                south.max(subset[1]),
                east.min(subset[2]),
                north.min(subset[3]),
            )
        };
        if west >= east || south >= north {
            continue;
        }
        let [wx, ny] = mercator(west, north);
        let [ex, sy] = mercator(east, south);
        let a = leaf_at(wx, ny);
        let b = leaf_at(ex, sy);
        // One extra leaf protects subset-edge footprints and fine-grid halos.
        for y in a.y.saturating_sub(1)..=(b.y + 1).min(8191) {
            for x in a.x.saturating_sub(1)..=(b.x + 1).min(8191) {
                leaves.insert(Key { z: LEAF_Z, x, y });
            }
        }
    }
    let mut statement = db.prepare("SELECT DISTINCT x,y FROM buildings")?;
    for key in statement.query_map([], |r| {
        Ok(Key {
            z: LEAF_Z,
            x: r.get(0)?,
            y: r.get(1)?,
        })
    })? {
        leaves.insert(key?);
    }
    ensure!(
        leaves.len() <= 100_000,
        "Retained leaf scope exceeds bounded extraction coverage"
    );
    Ok(leaves)
}
fn tree_keys(leaves: &BTreeSet<Key>) -> BTreeSet<Key> {
    let mut result = leaves.clone();
    let mut parents = BTreeSet::new();
    for leaf in leaves {
        let mut key = *leaf;
        while key.z > ROOT_Z {
            key = key.parent();
            parents.insert(key);
        }
    }
    result.extend(parents.iter());
    for parent in parents {
        result.extend(parent.children());
    }
    result
}
fn morton(key: Key) -> u64 {
    let mut result = 0u64;
    for bit in 0..key.z {
        result |= (((key.x >> bit) & 1) as u64) << (2 * bit);
        result |= (((key.y >> bit) & 1) as u64) << (2 * bit + 1);
    }
    result
}
fn source_provenance(data: &Path, pbf: &Path) -> Result<Value> {
    let mut paths = fs::read_dir(data.join("raw/elevation"))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.retain(|p| p.extension().is_some_and(|e| e == "tif"));
    paths.sort();
    let validate = |path: &Path| -> Result<Value> {
        let bytes = fs::metadata(path)?.len();
        let hash = digest(path)?;
        let receipt_path = path.with_file_name(format!(
            "{}.receipt.json",
            path.file_name().unwrap().to_string_lossy()
        ));
        if receipt_path.is_file() {
            let receipt = read_json(receipt_path)?;
            ensure!(
                receipt["bytes"].as_u64() == Some(bytes)
                    && receipt["sha256"].as_str() == Some(&hash),
                "Retained source hash/size differs from download receipt: {}",
                path.display()
            );
        }
        Ok(json!({"file":path.file_name().unwrap().to_string_lossy(),"bytes":bytes,"sha256":hash}))
    };
    let mut files = vec![validate(pbf)?];
    for path in paths {
        files.push(validate(&path)?);
    }
    Ok(
        json!({"snapshot":"2026-10-09","files":files,"osm":{"source":"© OpenStreetMap contributors / Geofabrik","license":"ODbL 1.0","url":"https://download.geofabrik.de/asia/south-korea.html"},"elevation":{"sourceUrl":SOURCE_URL,"attribution":ATTRIBUTION,"verticalDatum":"EGM2008","heightType":HEIGHT_TYPE}}),
    )
}
pub fn generate(
    data: &Path,
    out: &Path,
    resume: bool,
    subset: &[f64],
    subway_source: Option<&Path>,
) -> Result<()> {
    ensure!(
        subset.is_empty()
            || (subset.len() == 4
                && subset.iter().all(|v| v.is_finite())
                && subset[0] < subset[2]
                && subset[1] < subset[3]),
        "Expected valid west,south,east,north bounds"
    );
    let dataset_id = out
        .file_name()
        .and_then(|v| v.to_str())
        .context("Dataset directory name")?;
    ensure!(
        !dataset_id.is_empty()
            && dataset_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "Dataset ID must use letters/numbers/hyphens/underscores"
    );
    let subway = subway_source
        .map(crate::korea_subway::Source::open)
        .transpose()?;
    if subway.is_none() {
        crate::korea_subway::require_clean_output(out)?;
    }
    fs::create_dir_all(out)?;
    // An interrupted regeneration never advertises a partly completed dataset.
    if out.join("manifest.json").exists() {
        fs::rename(
            out.join("manifest.json"),
            out.join("manifest.previous.json"),
        )?;
    }
    let pbf = data.join("raw/osm/south-korea-261009.osm.pbf");
    let provenance = source_provenance(data, &pbf)?;
    let hash = provenance["files"][0]["sha256"]
        .as_str()
        .context("PBF source hash")?;
    write_json(out.join("sources.json"), &provenance)?;
    let mut db = db_open(&out.join("index.sqlite"))?;
    extract(&mut db, &pbf, hash, resume)?;
    normalize_buildings(&mut db, subset, resume)?;
    let mut dsm = Dsm::open(&data.join("raw/elevation"))?;
    let leaves = leaves(&dsm, &db, subset)?;
    let keys = tree_keys(&leaves);
    println!(
        "{} retained leaves, {} hierarchy pages",
        leaves.len(),
        keys.len()
    );
    let mut processed = 0usize;
    let mut ordered_leaves: Vec<Key> = keys.iter().copied().filter(|k| k.z == LEAF_Z).collect();
    ordered_leaves.sort_by_key(|k| morton(*k));
    for key in &ordered_leaves {
        let ground = if leaves.contains(key) {
            leaf_ground(&mut dsm, *key)?
        } else {
            Ground::empty(*key)
        };
        save_ground(out, &ground)?;
        processed += 1;
        if processed.is_multiple_of(100) {
            println!(
                "Fine ground {processed}/{}",
                keys.iter().filter(|k| k.z == LEAF_Z).count()
            );
        }
    }
    // Release all ~198 MiB of decoded source cells before mesh/overview stages.
    drop(dsm);
    for z in (ROOT_Z..LEAF_Z).rev() {
        for key in keys.iter().filter(|k| k.z == z) {
            let children = key.children();
            let grids = children.map(|child| {
                if keys.contains(&child) {
                    load_ground(out, child)
                } else {
                    Ok(Ground::empty(child))
                }
            });
            let [a, b, c, d] = grids;
            let grids = [a?, b?, c?, d?];
            save_ground(out, &parent_ground(*key, &grids))?;
        }
    }
    // All detailed completion groups must be known before writing overview
    // metadata, including representatives in distant parent nodes.
    processed = 0;
    for key in leaves.iter() {
        let details = detailed_leaf(&db, out, *key)?;
        write_json(
            out.join(format!("detail-pages/{}.json", key.name())),
            &json!(details),
        )?;
        processed += 1;
        if processed.is_multiple_of(100) {
            println!("Detailed leaves {processed}/{}", leaves.len());
        }
    }
    let mut stubs = BTreeMap::new();
    let mut total_overview = 0u64;
    let mut total_terrain_work = 0u64;
    for z in (ROOT_Z..=LEAF_Z).rev() {
        for key in keys.iter().filter(|k| k.z == z) {
            let ground = load_ground(out, *key)?;
            let terrain = terrain_resource(out, &ground)?;
            let overview = overview_node(&db, out, *key)?;
            total_overview += overview
                .iter()
                .map(|r| r["instanceCount"].as_u64().unwrap_or(0))
                .sum::<u64>();
            total_terrain_work += terrain["work"].as_u64().unwrap_or(0);
            let children: Vec<Value> =
                if key.z < LEAF_Z && key.children().iter().all(|k| keys.contains(k)) {
                    key.children()
                        .iter()
                        .map(|k| stubs.get(k).cloned().unwrap_or(Value::Null))
                        .collect()
                } else {
                    vec![]
                };
            let details = if key.z == LEAF_Z
                && out
                    .join(format!("detail-pages/{}.json", key.name()))
                    .exists()
            {
                read_json(out.join(format!("detail-pages/{}.json", key.name())))?
            } else {
                json!([])
            };
            let page = json!({"formatVersion":2,"datasetId":dataset_id,"key":key.name(),"z":key.z,"x":key.x,"y":key.y,"origin":key.origin(),"bounds":key.bounds(),"children":children,"geometricErrorMeters":(1./(1u32<<key.z)as f64)/128./meter_scale(key.origin()[2]),"terrain":terrain,"overview":overview,"details":details});
            let page_bytes = serde_json::to_vec(&page)?;
            write(out.join(format!("nodes/{}.json", key.name())), &page_bytes)?;
            stubs.insert(*key, node_stub(&page, &page_bytes));
        }
        println!("Completed hierarchy level {z}");
    }
    let count = db.query_row("SELECT count(*) FROM buildings", [], |r| r.get::<_, i64>(0))? as u64;
    let detailed = db.query_row(
        "SELECT count(*) FROM buildings WHERE source_key IS NOT NULL",
        [],
        |r| r.get::<_, i64>(0),
    )? as u64;
    let mut failures = BTreeMap::<String, u64>::new();
    let mut statement =
        db.prepare("SELECT reason,count(*) FROM failures GROUP BY reason ORDER BY reason")?;
    for pair in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (reason, count) = pair?;
        failures.insert(reason, count as u64);
    }
    let mut height_counts = BTreeMap::<String, u64>::new();
    let mut statement=db.prepare("SELECT json_extract(CAST(properties AS TEXT),'$.source'),count(*) FROM buildings GROUP BY 1")?;
    for pair in statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (source, count) = pair?;
        height_counts.insert(source, count as u64);
    }
    let excluded_parts: String = db
        .query_row(
            "SELECT value FROM meta WHERE key='excluded_parts'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "0".into());
    let quality = json!({"formatVersion":2,"canonicalBuildings":count,"detailedCanonicalBuildings":detailed,"excludedBuildingParts":excluded_parts.parse::<u64>()?,"heightSources":height_counts,"skipReasons":failures,"hierarchyNodes":keys.len(),"retainedLeafNodes":leaves.len(),"overviewInstancesAllLevels":total_overview,"terrainSubmittedIndicesAllLevels":total_terrain_work,"preprocessingBounds":subset,"boundedMemory":{"dsmDecodedCells":4,"sqliteCacheMiB":32,"singleDependencyLimitMiB":64,"maxOverviewChunkBytes":MAX_CHUNK,"maxDetailPieceBytes":MAX_CHUNK,"maxDetailCanonicalBuildings":MAX_BUILDINGS},"accuracy":"Public OSM footprints/heights and filtered Copernicus DSM; no surveyed bare-earth DTM or official height guarantee."});
    let mut quality = quality;
    quality["preprocessingPeakResidentBytes"] = json!(peak_resident_bytes());
    write_json(out.join("quality.json"), &quality)?;
    let roots: Vec<Value> = stubs
        .iter()
        .filter(|(k, _)| k.z == ROOT_Z)
        .map(|(_, v)| v.clone())
        .collect();
    let bounds = [
        roots
            .iter()
            .map(|r| r["bounds"][0].as_f64().unwrap())
            .fold(f64::INFINITY, f64::min),
        roots
            .iter()
            .map(|r| r["bounds"][1].as_f64().unwrap())
            .fold(f64::INFINITY, f64::min),
        roots
            .iter()
            .map(|r| r["bounds"][2].as_f64().unwrap())
            .fold(f64::NEG_INFINITY, f64::max),
        roots
            .iter()
            .map(|r| r["bounds"][3].as_f64().unwrap())
            .fold(f64::NEG_INFINITY, f64::max),
    ];
    let geographic = if subset.is_empty() {
        vec![124.3188, 32.36076, 132.3386, 38.64966]
    } else {
        subset.to_vec()
    };
    let manifest = json!({"formatVersion":2,"version":"beta_3","datasetId":dataset_id,"snapshot":"2026-10-09","rootZoom":ROOT_Z,"leafZoom":LEAF_Z,"bounds":bounds,"geographicBounds":geographic,"roots":roots,"sourcesUrl":"sources.json","qualityUrl":"quality.json","canonicalBuildings":count,"grid":{"size":GRID,"fineMercatorStep":2f64.powi(-20),"haloSamples":HALO,"diagonal":"NW-SW-NE / NE-SW-SE","validity":"u8 row-major; zero means missing DSM; missing triangles are omitted","skirts":"depth-writing edge skirts; excluded from ground sampler"},"coordinates":"XYZ tile-relative normalized Web Mercator; origin f64[x,0,y], X east/Y up/Z south; altitude scaled per vertex latitude","mesh":{"stride":28,"format":"little-endian xyz f32[3],rgb f32[3],featureId u32"},"instances":{"stride":56,"format":"little-endian bounds f32[4],floor f32[4],roof f32[4] NW/SW/NE/SE,rgba u8[4],sourceSlot u32"},"heightPolicy":"OSM height; else building:levels*3m; else unknown 1.5m marker","detailMinZoom":14.3,"attribution":ATTRIBUTION});
    let mut manifest = manifest;
    crate::korea_subway::write_layer(out, subway, &mut manifest)?;
    write_json(out.join("manifest.pending.json"), &manifest)?;
    fs::rename(out.join("manifest.pending.json"), out.join("manifest.json"))?;
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
    println!(
        "{count} canonical buildings, {detailed} detailed; dataset {}",
        out.display()
    );
    if let Some(bytes) = peak_resident_bytes() {
        println!(
            "Preprocessing peak resident memory: {bytes} bytes ({:.2} MiB)",
            bytes as f64 / 1048576.
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latitude_altitude_and_tile_relative_precision() {
        let [x, y] = mercator(126.531, 33.499);
        let key = leaf_at(x, y);
        let [ox, _, oy] = key.origin();
        let error = ((x - ox) as f32 as f64 + ox - x).hypot((y - oy) as f32 as f64 + oy - y)
            / meter_scale(y);
        assert!(error < 0.001);
        assert!(meter_scale(mercator(127., 37.5)[1]) > meter_scale(y));
        assert!((latitude(y).to_degrees() - 33.499).abs() < 1e-10);
    }
    #[test]
    fn nodata_filter_never_fabricates_ground_or_exceeds_dsm() {
        let size = 25;
        let mut raw = vec![5.; size * size];
        let mut mask = vec![1; size * size];
        raw[12 * size + 12] = 100.;
        let (ground, valid) = valid_filter(&raw, &mask, size);
        assert_eq!(ground[12 * size + 12], 5.);
        assert_eq!(valid[12 * size + 12], 1);
        mask[12 * size + 12] = 0;
        let (_, valid) = valid_filter(&raw, &mask, size);
        assert_eq!(valid[12 * size + 12], 0);
        assert_eq!(valid[12 * size + 17], 0);
    }
    #[test]
    fn parent_shared_nodes_equal_child_ground_and_triangle_sampler() {
        let key = Key {
            z: 12,
            x: 7000,
            y: 3000,
        };
        let children = key.children().map(|key| Ground {
            key,
            values: (0..GRID * GRID).map(|i| i as f32).collect(),
            valid: vec![1; GRID * GRID],
        });
        let parent = parent_ground(key, &children);
        assert_eq!(
            parent.values[64 * GRID + 64],
            children[0].values[128 * GRID + 128]
        );
        assert_eq!(
            parent.values[65 * GRID + 65],
            children[3].values[2 * GRID + 2]
        );
        let [x, _, y] = children[0].key.origin();
        assert_eq!(children[0].sample(x, y), Some(0.));
        let mut g = Ground::empty(children[0].key);
        g.values[GRID + 1] = 8.;
        g.valid.fill(1);
        let step = 1. / (1u32 << g.key.z) as f64 / 128.;
        assert_eq!(g.sample(x + 0.5 * step, y + 0.5 * step), Some(0.));
        assert!((g.sample(x + 0.75 * step, y + 0.75 * step).unwrap() - 4.).abs() < 1e-7);
    }
    #[test]
    fn indexed_skirts_do_not_change_ground_and_missing_triangles_are_absent() {
        let key = Key {
            z: 13,
            x: 7000,
            y: 3000,
        };
        let ground = Ground {
            key,
            values: vec![1e-6; GRID * GRID],
            valid: vec![1; GRID * GRID],
        };
        let (mesh, indices) = terrain_mesh(&ground);
        assert_eq!(mesh.len() % 28, 0);
        assert!(indices.len() > 128 * 128 * 6);
        assert!(indices.iter().all(|i| (*i as usize) < mesh.len() / 28));
        assert!(
            mesh[GRID * GRID * 28..]
                .chunks_exact(28)
                .all(|v| f32::from_le_bytes(v[4..8].try_into().unwrap()) < 1e-6)
        );
        let empty = Ground::empty(key);
        assert!(terrain_mesh(&empty).1.is_empty());
    }
    #[test]
    fn all_internal_nodes_have_four_children_without_country_catalog_in_memory() {
        let leaves = BTreeSet::from([Key {
            z: 13,
            x: 7000,
            y: 3000,
        }]);
        let tree = tree_keys(&leaves);
        for parent in tree
            .iter()
            .filter(|k| k.z < 13 && k.children().iter().any(|c| tree.contains(c)))
        {
            assert!(parent.children().iter().all(|c| tree.contains(c)));
        }
        assert!(tree.len() < 30);
    }
    #[test]
    fn sqlite_index_and_chunk_local_source_slots_are_bounded() {
        let db = db_open(Path::new(":memory:")).unwrap();
        assert_eq!(
            db.query_row("PRAGMA temp_store", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            1
        );
        let detail = [Key {
            z: 13,
            x: 7000,
            y: 3000,
        }
        .bounds()];
        assert_eq!(dependencies(detail[0]).len(), 4);
        assert_eq!(std::mem::size_of::<[u8; 56]>(), 56);
    }
    #[test]
    fn pixel_is_point_lattice_preserves_linear_center_and_edge_samples() {
        let step = 1. / 3600.;
        let west = 126. - step / 2.;
        let north = 37. + step / 2.;
        let raster = Raster {
            path: PathBuf::new(),
            width: 2,
            height: 2,
            west,
            north,
            step,
        };
        let mut dsm = Dsm {
            rasters: vec![raster],
            loaded: BTreeMap::from([(0, vec![0., 1., 2., 3.])]),
            lru: VecDeque::from([0]),
            nodata: vec![None],
            west,
            north,
            step,
            columns: 1,
            cells: vec![Some(0)],
        };
        assert!(dsm.sample_lnglat(126., 37.).unwrap().unwrap().abs() < 1e-7);
        assert!((dsm.sample_lnglat(126. + step, 37. - step).unwrap().unwrap() - 3.).abs() < 1e-7);
        assert!(
            (dsm.sample_lnglat(126. + 0.25 * step, 37. - 0.75 * step)
                .unwrap()
                .unwrap()
                - 1.75)
                .abs()
                < 1e-6
        );
        dsm.nodata[0] = Some(3.);
        assert!(
            dsm.sample_lnglat(126. + 0.25 * step, 37. - 0.75 * step)
                .unwrap()
                .is_none()
        );
    }
    fn test_output(name: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        std::env::temp_dir().join(format!(
            "wgpu-korea-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }
    #[test]
    fn overview_over_1023_sources_splits_chunks_and_keeps_exact_heights() {
        use flate2::read::GzDecoder;
        let out = test_output("sources");
        fs::create_dir_all(&out).unwrap();
        let db = db_open(Path::new(":memory:")).unwrap();
        let key = Key {
            z: 13,
            x: 7000,
            y: 3000,
        };
        let [ox, _, oy] = key.origin();
        let side = 1. / 8192.;
        save_ground(
            &out,
            &Ground {
                key,
                values: vec![2e-6; GRID * GRID],
                valid: vec![1; GRID * GRID],
            },
        )
        .unwrap();
        let properties =
            serde_json::to_vec(&json!({"renderHeight":12.,"minHeight":3.,"source":"OSM height"}))
                .unwrap();
        for i in 0..1030 {
            let w = ox + side * 0.25;
            let n = oy + side * 0.25;
            let e = ox + side * 0.3;
            let s = oy + side * 0.3;
            db.execute("INSERT INTO buildings(gid,x,y,west,north,east,south,height,area,geometry,properties,detail_keys,terrain_keys,source_key)VALUES(?1,?2,?3,?4,?5,?6,?7,12,30,X'',?8,?9,?10,?11)",params![format!("way/{i}"),key.x,key.y,w,n,e,s,properties,format!("[\"detail:13/7000/3000:{i}\"]"),"[\"terrain:13/7000/3000\"]",format!("detail:13/7000/3000:{i}")]).unwrap();
        }
        let chunks = overview_node(&db, &out, key).unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks
                .iter()
                .map(|c| c["instanceCount"].as_u64().unwrap())
                .sum::<u64>(),
            1030
        );
        for chunk in chunks {
            assert!(chunk["instances"]["byteLength"].as_u64().unwrap() <= MAX_CHUNK as u64);
            assert!(chunk["metadata"]["byteLength"].as_u64().unwrap() <= MAX_CHUNK as u64);
            let compressed =
                fs::read(out.join(chunk["instances"]["url"].as_str().unwrap())).unwrap();
            let mut wire = Vec::new();
            GzDecoder::new(compressed.as_slice())
                .read_to_end(&mut wire)
                .unwrap();
            assert_eq!(wire.len() % 56, 0);
            for instance in wire.chunks_exact(56) {
                let slot = u32::from_le_bytes(instance[52..56].try_into().unwrap());
                assert!((1..=1023).contains(&slot));
                let floor = f32::from_le_bytes(instance[16..20].try_into().unwrap());
                let roof = f32::from_le_bytes(instance[32..36].try_into().unwrap());
                let physical = (roof - floor) as f64 / meter_scale(oy + side * 0.25);
                assert!((physical - 9.).abs() < 0.001);
            }
        }
        fs::remove_dir_all(out).unwrap();
    }
    #[test]
    fn isolated_validity_does_not_publish_unindexed_terrain() {
        let out = test_output("isolated");
        let key = Key {
            z: 13,
            x: 7000,
            y: 3000,
        };
        let mut ground = Ground::empty(key);
        ground.valid[50 * GRID + 50] = 1;
        assert!(terrain_resource(&out, &ground).unwrap().is_null());
        assert!(!out.exists());
    }
}

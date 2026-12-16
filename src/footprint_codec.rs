//! Compact building chunks: original 2D outlines plus a few attributes.
//!
//! A chunk stores only what cannot be derived. Roof triangles, wall quads,
//! instance boxes, bounds and index ranges are rebuilt from the outlines with
//! the same earcut and extrusion rules the data tool used for packed meshes.
//! This file is shared by the browser runtime and the data tool.
use crate::terrain_geometry::meter_scale;
use serde::Serialize;
use std::collections::BTreeMap;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// WGF1 is the first Seoul GIS trial: fixed source list, `gis/` IDs only.
/// WGF2 adds a per-chunk source table and a second flag byte, so OSM chunks
/// (`way/`, `relation/` IDs, `OSM height`, `building=apartments`) fit too.
const MAGIC_V1: &[u8; 4] = b"WGF1";
const MAGIC: &[u8; 4] = b"WGF2";
/// Outline coordinates are stored in steps of 2^-30 normalized Mercator,
/// about 3.7 cm at the equator and 3 cm in Korea.
pub const COORD_STEP: f64 = 1. / (1u64 << 30) as f64;
const UNKNOWN_COLOR: [f32; 3] = [0.72, 0.77, 0.79];
const KNOWN_COLOR: [f32; 3] = [0.88, 0.90, 0.91];
/// The WGF1 source table. WGF2 chunks carry their own.
const SOURCES: [&str; 3] = ["vworld-building-register", "building:levels", "unknown"];
const ID_PREFIXES: [&str; 3] = ["gis/", "way/", "relation/"];
const APARTMENTS: &str = "apartments";

/// One building as stored. Points are absolute normalized Mercator `[x, y]`,
/// rings without the repeated closing point, exterior first in each polygon.
#[derive(Clone, Debug, PartialEq)]
pub struct CodecBuilding {
    pub global_id: String,
    pub name: Option<String>,
    pub source: String,
    pub height: Option<f64>,
    pub levels: Option<f64>,
    pub min_height: f64,
    pub render_height: f64,
    pub area_meters2: f64,
    /// The OSM `building` value the client reads, such as `apartments`.
    pub building: Option<String>,
    /// The OSM `min_height` text and whether it was ignored. Diagnostics only.
    pub min_height_raw: Option<String>,
    pub min_height_ignored: bool,
    pub polygons: Vec<Vec<Vec<[f64; 2]>>>,
    /// Per polygon, the roof triangles as indices into its rings' points
    /// (exterior first), in drawing order. `None` rebuilds them with earcut.
    /// The encoder stores them only where earcut on the rounded outline would
    /// give different triangles, so the roof always matches the source.
    pub roofs: Vec<Option<Vec<u32>>>,
}

/// Packed buffers in the existing overview layout.
pub struct BuiltChunk {
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    pub instances: Vec<u8>,
    /// The chunk metadata document as JSON text.
    pub metadata: String,
}

/// Per-building records a decoded footprint chunk keeps, in bytes. These are
/// 64-bit sizes, which bound the browser's wasm32 ones; tests check each type.
/// The source mesh's feature record. Parsed from JSON, its array may hold up
/// to twice as many slots as buildings.
pub const RESIDENT_SOURCE_FEATURE_BYTES: usize = 64;
/// The runtime's selection candidate.
pub const RESIDENT_CANDIDATE_BYTES: usize = 224;
/// The click details the browser keeps: ID, text offset, ID string header.
pub const RESIDENT_DETAIL_BYTES: usize = 40;

/// Upper bound on the CPU memory one decoded footprint chunk keeps, which
/// is what its descriptor reserves. The browser keeps the source mesh (16-byte
/// vertices, u32 indices), the per-building records above, and strings: IDs,
/// names and sources taken from the metadata text, as UTF-16 in the browser
/// (two bytes per UTF-8 byte at most) plus one UTF-8 ID copy in the runtime.
/// Each building's metadata also holds its bounds and ranges, longer than half
/// an ID, so twice the metadata length bounds the strings. The anchored mesh
/// drawn from the source is not kept: see [`MAX_ANCHORED_CPU_BYTES`].
pub fn resident_cpu_bytes(
    vertices: usize,
    indices: usize,
    buildings: usize,
    metadata_bytes: usize,
) -> usize {
    const SOURCE_VERTEX: usize = 16;
    // Struct headers and empty-array slack for small chunks.
    const FIXED: usize = 4096;
    vertices * SOURCE_VERTEX
        + indices * 4
        + buildings
            * (2 * RESIDENT_SOURCE_FEATURE_BYTES + RESIDENT_CANDIDATE_BYTES + RESIDENT_DETAIL_BYTES)
        + metadata_bytes * 2
        + FIXED
}

/// Footprint geometry one chunk can hold, as packed 28-byte vertices plus u32
/// indices. The browser refuses a larger source mesh.
pub const MAX_FOOTPRINT_GEOMETRY_BYTES: usize = 4 * 1024 * 1024;
/// Buildings one footprint chunk can hold.
pub const MAX_FOOTPRINT_BUILDINGS: usize = 1024;
/// An anchored mesh's per-building picking record, as a 64-bit size.
pub const PICKING_FEATURE_BYTES: usize = 104;
/// Upper bound on one anchored footprint mesh. It holds a subset of its
/// source's packed vertices and indices, one picking record per building and a
/// header. The browser builds one at a time, uploads it and frees it, so the
/// runtime charges this once beside the shared anchoring workspace.
pub const MAX_ANCHORED_CPU_BYTES: usize =
    MAX_FOOTPRINT_GEOMETRY_BYTES + MAX_FOOTPRINT_BUILDINGS * PICKING_FEATURE_BYTES + 4096;

fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}
fn put_signed(out: &mut Vec<u8>, v: i64) {
    put(out, ((v << 1) ^ (v >> 63)) as u64);
}
fn put_text(out: &mut Vec<u8>, text: &str) {
    put(out, text.len() as u64);
    out.extend(text.as_bytes());
}
/// Stores a non-negative value as an integer count of `1 / scale` units and
/// refuses values that would lose precision.
fn fixed(value: f64, scale: f64) -> Result<u64, String> {
    let scaled = (value * scale).round();
    if !(0. ..=1e12).contains(&scaled) || (scaled / scale - value).abs() > 1e-9 {
        return Err(format!("Value {value} does not fit steps of 1/{scale}"));
    }
    Ok(scaled as u64)
}
/// Heights are millimetres, shifted left one bit. A set low bit means the
/// value is not a whole millimetre and its exact f64 bits follow.
fn put_height(out: &mut Vec<u8>, value: f64) -> Result<(), String> {
    match fixed(value, HEIGHT_SCALE) {
        Ok(mm) => put(out, mm << 1),
        Err(_) if value.is_finite() && value >= 0. => {
            put(out, 1);
            out.extend(value.to_le_bytes());
        }
        Err(error) => return Err(error),
    }
    Ok(())
}
/// Heights keep millimetres; levels and areas keep two decimals.
const HEIGHT_SCALE: f64 = 1000.;
const DECIMAL_SCALE: f64 = 100.;

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let value = *self.bytes.get(self.at).ok_or("Truncated compact chunk")?;
        self.at += 1;
        Ok(value)
    }
    fn get(&mut self) -> Result<u64, String> {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = self.byte()?;
            if shift > 63 {
                return Err("Invalid varint".into());
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
            shift += 7;
        }
    }
    fn signed(&mut self) -> Result<i64, String> {
        let v = self.get()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }
    fn count(&mut self, limit: usize) -> Result<usize, String> {
        let v = self.get()?;
        usize::try_from(v)
            .ok()
            .filter(|v| *v <= limit)
            .ok_or_else(|| "Compact chunk count out of range".into())
    }
    fn height(&mut self) -> Result<f64, String> {
        let v = self.get()?;
        if v & 1 == 0 {
            return Ok((v >> 1) as f64 / HEIGHT_SCALE);
        }
        let end = self
            .at
            .checked_add(8)
            .filter(|e| *e <= self.bytes.len())
            .ok_or("Truncated height")?;
        let value = f64::from_le_bytes(self.bytes[self.at..end].try_into().unwrap());
        self.at = end;
        Ok(value)
    }
    fn text(&mut self) -> Result<String, String> {
        let len = self.count(4096)?;
        let end = self.at.checked_add(len).filter(|e| *e <= self.bytes.len());
        let end = end.ok_or("Truncated compact text")?;
        let text = std::str::from_utf8(&self.bytes[self.at..end]).map_err(|e| e.to_string())?;
        self.at = end;
        Ok(text.to_owned())
    }
}

// Attribute flags.
const HAS_NAME: u8 = 1 << 2;
const HAS_HEIGHT: u8 = 1 << 3;
const HAS_LEVELS: u8 = 1 << 4;
const NUMERIC_ID: u8 = 1 << 5;
const HAS_FLOOR: u8 = 1 << 6;
const HEIGHT_IS_RENDER: u8 = 1 << 7;
// Second flag byte (WGF2). Bits 0-1 pick the numeric ID prefix.
const IS_APARTMENT: u8 = 1 << 2;
const HAS_BUILDING: u8 = 1 << 3;
const FLOOR_IGNORED: u8 = 1 << 4;
const HAS_RAW_FLOOR: u8 = 1 << 5;

/// The up to three most frequent sources of a chunk, most frequent first.
fn source_table(buildings: &[CodecBuilding]) -> Vec<&str> {
    let mut counts = BTreeMap::<&str, usize>::new();
    for b in buildings {
        *counts.entry(b.source.as_str()).or_default() += 1;
    }
    let mut table: Vec<(&str, usize)> = counts.into_iter().collect();
    table.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    table.into_iter().take(3).map(|(s, _)| s).collect()
}

/// Writes buildings column by column (attributes, then outlines) so similar
/// values sit together for gzip.
pub fn encode(origin: [f64; 3], buildings: &[CodecBuilding]) -> Result<Vec<u8>, String> {
    let (mut attributes, mut geometry) = (Vec::new(), Vec::new());
    let mut previous_id = 0i64;
    let mut cursor = [0i64; 2];
    let mut earcut = earcut::Earcut::<f64>::new();
    let sources = source_table(buildings);
    for b in buildings {
        let source = sources.iter().position(|s| *s == b.source).unwrap_or(3) as u8;
        let numeric = ID_PREFIXES.iter().enumerate().find_map(|(kind, prefix)| {
            b.global_id
                .strip_prefix(prefix)
                .and_then(|n| n.parse::<i64>().ok())
                .filter(|n| format!("{prefix}{n}") == b.global_id)
                .map(|n| (kind as u8, n))
        });
        let mut extra = numeric.map_or(0, |(kind, _)| kind);
        match b.building.as_deref() {
            Some(APARTMENTS) => extra |= IS_APARTMENT,
            Some(_) => extra |= HAS_BUILDING,
            None => {}
        }
        extra |= if b.min_height_ignored {
            FLOOR_IGNORED
        } else {
            0
        };
        extra |= if b.min_height_raw.is_some() {
            HAS_RAW_FLOOR
        } else {
            0
        };
        let mut flags = source;
        flags |= if b.name.is_some() { HAS_NAME } else { 0 };
        flags |= if numeric.is_some() { NUMERIC_ID } else { 0 };
        flags |= if b.min_height != 0. { HAS_FLOOR } else { 0 };
        flags |= if b.levels.is_some() { HAS_LEVELS } else { 0 };
        match b.height {
            Some(h) if h == b.render_height => flags |= HEIGHT_IS_RENDER,
            Some(_) => flags |= HAS_HEIGHT,
            None => {}
        }
        attributes.push(flags);
        attributes.push(extra);
        match numeric {
            Some((_, n)) => {
                put_signed(&mut attributes, n - previous_id);
                previous_id = n;
            }
            None => put_text(&mut attributes, &b.global_id),
        }
        if source == 3 {
            put_text(&mut attributes, &b.source);
        }
        if let Some(name) = &b.name {
            put_text(&mut attributes, name);
        }
        put_height(&mut attributes, b.render_height)?;
        if flags & HAS_HEIGHT != 0 {
            put_height(&mut attributes, b.height.unwrap())?;
        }
        if let Some(levels) = b.levels {
            put(&mut attributes, fixed(levels, DECIMAL_SCALE)?);
        }
        if b.min_height != 0. {
            put_height(&mut attributes, b.min_height)?;
        }
        put(&mut attributes, fixed(b.area_meters2, DECIMAL_SCALE)?);
        if extra & HAS_BUILDING != 0 {
            put_text(&mut attributes, b.building.as_deref().unwrap());
        }
        if let Some(raw) = &b.min_height_raw {
            put_text(&mut attributes, raw);
        }
        put(&mut geometry, b.polygons.len() as u64);
        for (index, polygon) in b.polygons.iter().enumerate() {
            // Round first: the decoder triangulates exactly these points.
            let mut steps = Vec::with_capacity(polygon.len());
            let mut rounded = Vec::with_capacity(polygon.len());
            for ring in polygon {
                let mut ring_steps = Vec::with_capacity(ring.len());
                let mut ring_rounded = Vec::with_capacity(ring.len());
                for p in ring {
                    let mut q = [0i64; 2];
                    for axis in 0..2 {
                        let local = (p[axis] - origin[axis * 2]) / COORD_STEP;
                        if !local.is_finite() || local.abs() > 1e15 {
                            return Err("Outline coordinate out of range".into());
                        }
                        q[axis] = local.round() as i64;
                    }
                    ring_rounded
                        .push([0, 1].map(|axis| origin[axis * 2] + q[axis] as f64 * COORD_STEP));
                    ring_steps.push(q);
                }
                steps.push(ring_steps);
                rounded.push(ring_rounded);
            }
            let explicit = match b.roofs.get(index).cloned().flatten() {
                Some(intended) if intended != roof_triangles(&rounded, &mut earcut) => {
                    Some(intended)
                }
                _ => None,
            };
            put(
                &mut geometry,
                (polygon.len() as u64) << 1 | u64::from(explicit.is_some()),
            );
            for ring in &steps {
                put(&mut geometry, ring.len() as u64);
                for q in ring {
                    for axis in 0..2 {
                        put_signed(&mut geometry, q[axis] - cursor[axis]);
                        cursor[axis] = q[axis];
                    }
                }
            }
            if let Some(triangles) = explicit {
                put(&mut geometry, triangles.len() as u64);
                for i in triangles {
                    put(&mut geometry, u64::from(i));
                }
            }
        }
    }
    let mut out = MAGIC.to_vec();
    put(&mut out, buildings.len() as u64);
    put(&mut out, sources.len() as u64);
    for source in &sources {
        put_text(&mut out, source);
    }
    put(&mut out, attributes.len() as u64);
    out.extend(attributes);
    out.extend(geometry);
    Ok(out)
}

pub fn decode(origin: [f64; 3], bytes: &[u8]) -> Result<Vec<CodecBuilding>, String> {
    let version2 = match bytes.get(..4) {
        Some(m) if m == MAGIC => true,
        Some(m) if m == MAGIC_V1 => false,
        _ => return Err("Not a compact building chunk".into()),
    };
    let mut header = Reader { bytes, at: 4 };
    let count = header.count(65_536)?;
    let sources: Vec<String> = if version2 {
        let len = header.count(3)?;
        (0..len).map(|_| header.text()).collect::<Result<_, _>>()?
    } else {
        SOURCES.map(str::to_owned).to_vec()
    };
    let attributes_len = header.count(bytes.len())?;
    let split = header.at + attributes_len;
    if split > bytes.len() {
        return Err("Truncated compact chunk".into());
    }
    let mut a = Reader {
        bytes: &bytes[..split],
        at: header.at,
    };
    let mut g = Reader { bytes, at: split };
    let mut buildings = Vec::with_capacity(count);
    let mut previous_id = 0i64;
    let mut cursor = [0i64; 2];
    for _ in 0..count {
        let flags = a.byte()?;
        let extra = if version2 { a.byte()? } else { 0 };
        let global_id = if flags & NUMERIC_ID != 0 {
            let prefix = ID_PREFIXES
                .get(usize::from(extra & 3))
                .ok_or("Unknown compact ID prefix")?;
            previous_id += a.signed()?;
            format!("{prefix}{previous_id}")
        } else {
            a.text()?
        };
        let source = match flags & 3 {
            3 => a.text()?,
            s => sources
                .get(usize::from(s))
                .ok_or("Compact source outside the chunk table")?
                .clone(),
        };
        let name = if flags & HAS_NAME != 0 {
            Some(a.text()?)
        } else {
            None
        };
        let render_height = a.height()?;
        let height = if flags & HAS_HEIGHT != 0 {
            Some(a.height()?)
        } else if flags & HEIGHT_IS_RENDER != 0 {
            Some(render_height)
        } else {
            None
        };
        let levels = if flags & HAS_LEVELS != 0 {
            Some(a.get()? as f64 / DECIMAL_SCALE)
        } else {
            None
        };
        let min_height = if flags & HAS_FLOOR != 0 {
            a.height()?
        } else {
            0.
        };
        let area_meters2 = a.get()? as f64 / DECIMAL_SCALE;
        let building = if extra & HAS_BUILDING != 0 {
            Some(a.text()?)
        } else if extra & IS_APARTMENT != 0 {
            Some(APARTMENTS.to_owned())
        } else {
            None
        };
        let min_height_raw = if extra & HAS_RAW_FLOOR != 0 {
            Some(a.text()?)
        } else {
            None
        };
        let mut polygons = Vec::with_capacity(1);
        let mut roofs = Vec::with_capacity(1);
        for _ in 0..g.count(4096)? {
            let header = g.count(8192)?;
            let mut rings = Vec::with_capacity(1);
            for _ in 0..header >> 1 {
                let points = g.count(1 << 20)?;
                if points < 3 {
                    return Err("Outline ring has fewer than three points".into());
                }
                let mut ring = Vec::with_capacity(points);
                for _ in 0..points {
                    let mut p = [0.; 2];
                    for (axis, value) in p.iter_mut().enumerate() {
                        cursor[axis] += g.signed()?;
                        *value = origin[axis * 2] + cursor[axis] as f64 * COORD_STEP;
                    }
                    ring.push(p);
                }
                rings.push(ring);
            }
            if rings.is_empty() {
                return Err("Polygon without an exterior ring".into());
            }
            roofs.push(if header & 1 == 1 {
                let points: usize = rings.iter().map(Vec::len).sum();
                let len = g.count(1 << 22)?;
                if len == 0 || len % 3 != 0 {
                    return Err("Invalid stored roof triangles".into());
                }
                let mut triangles = Vec::with_capacity(len);
                for _ in 0..len {
                    let i = g.count(points - 1)?;
                    triangles.push(i as u32);
                }
                Some(triangles)
            } else {
                None
            });
            polygons.push(rings);
        }
        if polygons.is_empty() {
            return Err("Building without an outline".into());
        }
        buildings.push(CodecBuilding {
            global_id,
            name,
            source,
            height,
            levels,
            min_height,
            render_height,
            area_meters2,
            building,
            min_height_raw,
            min_height_ignored: extra & FLOOR_IGNORED != 0,
            polygons,
            roofs,
        });
    }
    if a.at != split || g.at != bytes.len() {
        return Err("Trailing bytes in compact chunk".into());
    }
    Ok(buildings)
}

/// Roof triangles of one polygon exactly as the data tool drew them with
/// geo's earcut: last triangle first, each turned counter-clockwise. A sliver
/// that rounds to nothing keeps one zero-area triangle so it still exists.
pub fn roof_triangles(polygon: &[Vec<[f64; 2]>], earcut: &mut earcut::Earcut<f64>) -> Vec<u32> {
    let flat: Vec<[f64; 2]> = polygon.iter().flatten().copied().collect();
    let mut holes = Vec::with_capacity(polygon.len().saturating_sub(1));
    let mut at = 0;
    for ring in polygon {
        if at > 0 {
            holes.push(at);
        }
        at += ring.len();
    }
    let mut triangles = Vec::<usize>::new();
    earcut.earcut(flat.iter().copied(), &holes, &mut triangles);
    if triangles.is_empty() {
        return vec![0, 1, 2];
    }
    let mut out = Vec::with_capacity(triangles.len());
    for t in triangles.chunks_exact(3).rev() {
        let (v1, v2, v3) = (t[2], t[1], t[0]);
        let (a, b, c) = (flat[v1], flat[v2], flat[v3]);
        let cross = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let ordered = if cross < 0. {
            [v3, v2, v1]
        } else {
            [v1, v2, v3]
        };
        out.extend(ordered.map(|i| i as u32));
    }
    out
}

fn packed_vertex(out: &mut Vec<u8>, p: [f32; 3], color: [f32; 3], id: u32) {
    for value in p.into_iter().chain(color) {
        out.extend(value.to_le_bytes());
    }
    out.extend(id.to_le_bytes());
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    id: u32,
    global_id: &'a str,
    source_key: &'a str,
    source_slot: u32,
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    building: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_height_raw: Option<&'a str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    min_height_ignored: bool,
    source: &'a str,
    height: Option<f64>,
    levels: Option<f64>,
    min_height: f64,
    render_height: f64,
    height_meters: f64,
    area_meters2: f64,
    bounds: [f64; 4],
    vertex_range: [usize; 2],
    index_range: [usize; 2],
    roof_index_count: usize,
    full_work: usize,
    roof_work: usize,
    geometric_error_meters: f64,
    terrain_keys: [u8; 0],
    detail_piece_keys: [u8; 0],
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Document<'a> {
    format_version: u32,
    building_representation: &'a str,
    key: &'a str,
    origin: [f64; 3],
    buildings: Vec<Record<'a>>,
    source_slots: BTreeMap<&'a str, u32>,
}

/// Keep significant digits only, as the data tool does for metadata bounds.
fn round_sig(value: f64, digits: i32) -> f64 {
    if value == 0. || !value.is_finite() {
        return value;
    }
    let scale = 10f64.powi(digits - 1 - value.abs().log10().floor() as i32);
    (value * scale).round() / scale
}

/// Rebuilds the packed overview buffers: per building, earcut roof triangles
/// (as a prefix) and then one quad per outline edge, exactly as packed chunks.
pub fn build(
    key: &str,
    origin: [f64; 3],
    buildings: &[CodecBuilding],
) -> Result<BuiltChunk, String> {
    let [ox, _, oy] = origin;
    let mut out = BuiltChunk {
        vertices: Vec::new(),
        indices: Vec::new(),
        instances: Vec::with_capacity(buildings.len() * 56),
        metadata: String::new(),
    };
    let mut earcut = earcut::Earcut::<f64>::new();
    let mut records = Vec::with_capacity(buildings.len());
    let mut slots = BTreeMap::new();
    for (index, b) in buildings.iter().enumerate() {
        let id = index as u32 + 1;
        let (roof, floor) = (b.render_height, b.min_height);
        if !(roof.is_finite() && floor >= 0. && roof > floor) {
            return Err("Invalid extrusion height".into());
        }
        let color = if b.source == "unknown" {
            UNKNOWN_COLOR
        } else {
            KNOWN_COLOR
        };
        let vertex_start = out.vertices.len() / 28;
        let index_start = out.indices.len();
        // Each point's latitude scale is computed once and reused by its roof
        // and wall vertices; the values are the same as computing it per vertex.
        let vertex =
            |vertices: &mut Vec<u8>, p: [f64; 2], scale: f64, height: f64| -> Result<u32, String> {
                let position = [
                    (p[0] - ox) as f32,
                    (height * scale) as f32,
                    (p[1] - oy) as f32,
                ];
                if !position.iter().all(|v| v.is_finite()) {
                    return Err("Footprint position overflows Float32".into());
                }
                let at = (vertices.len() / 28) as u32;
                packed_vertex(vertices, position, color, id);
                Ok(at)
            };
        let scales: Vec<Vec<f64>> = b
            .polygons
            .iter()
            .map(|polygon| {
                polygon
                    .iter()
                    .flatten()
                    .map(|p| meter_scale(p[1]))
                    .collect()
            })
            .collect();
        for (index, polygon) in b.polygons.iter().enumerate() {
            let triangles = match b.roofs.get(index).cloned().flatten() {
                Some(stored) => stored,
                None => roof_triangles(polygon, &mut earcut),
            };
            let flat: Vec<[f64; 2]> = polygon.iter().flatten().copied().collect();
            for i in triangles {
                let p = *flat
                    .get(i as usize)
                    .ok_or("Roof triangle index out of range")?;
                let at = vertex(&mut out.vertices, p, scales[index][i as usize], roof)?;
                out.indices.push(at);
            }
        }
        let roof_count = out.indices.len() - index_start;
        for (index, polygon) in b.polygons.iter().enumerate() {
            let mut offset = 0;
            for ring in polygon {
                let scale = &scales[index][offset..offset + ring.len()];
                for (i, &a) in ring.iter().enumerate() {
                    let next = (i + 1) % ring.len();
                    let b2 = ring[next];
                    if (a[0] - b2[0]).hypot(a[1] - b2[1]) < 1e-12 {
                        continue;
                    }
                    let a0 = vertex(&mut out.vertices, a, scale[i], floor)?;
                    let b0 = vertex(&mut out.vertices, b2, scale[next], floor)?;
                    let b1 = vertex(&mut out.vertices, b2, scale[next], roof)?;
                    let a1 = vertex(&mut out.vertices, a, scale[i], roof)?;
                    out.indices.extend([a0, b0, b1, a0, b1, a1]);
                }
                offset += ring.len();
            }
        }
        let index_count = out.indices.len() - index_start;
        if roof_count == 0 {
            return Err("Empty footprint roof".into());
        }
        let vertex_count = out.vertices.len() / 28 - vertex_start;
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for p in b.polygons.iter().flatten().flatten() {
            bounds = [
                bounds[0].min(p[0]),
                bounds[1].min(p[1]),
                bounds[2].max(p[0]),
                bounds[3].max(p[1]),
            ];
        }
        // The runtime needs a box of positive size. A sliver that rounds to a
        // line keeps one step (about 3 cm) of width so it stays loadable.
        bounds[2] = bounds[2].max(bounds[0] + COORD_STEP);
        bounds[3] = bounds[3].max(bounds[1] + COORD_STEP);
        let [w, n, e, s] = bounds;
        for v in [
            (w - ox) as f32,
            (n - oy) as f32,
            (e - ox) as f32,
            (s - oy) as f32,
        ]
        .into_iter()
        .chain([n, s, n, s].map(|y| (floor * meter_scale(y)) as f32))
        .chain([n, s, n, s].map(|y| (roof * meter_scale(y)) as f32))
        {
            out.instances.extend(v.to_le_bytes());
        }
        out.instances.extend(if b.source == "unknown" {
            [184, 196, 201, 255]
        } else {
            [224, 230, 232, 255]
        });
        out.instances.extend(id.to_le_bytes());
        slots.insert(b.global_id.as_str(), id);
        records.push(Record {
            id,
            global_id: &b.global_id,
            source_key: &b.global_id,
            source_slot: id,
            name: b.name.as_deref(),
            building: b.building.as_deref(),
            min_height_raw: b.min_height_raw.as_deref(),
            min_height_ignored: b.min_height_ignored,
            source: &b.source,
            height: b.height,
            levels: b.levels,
            min_height: b.min_height,
            render_height: roof,
            height_meters: roof,
            area_meters2: b.area_meters2,
            bounds: [w - ox, n - oy, e - ox, s - oy].map(|v| round_sig(v, 9)),
            vertex_range: [vertex_start, vertex_count],
            index_range: [index_start, index_count],
            roof_index_count: roof_count,
            full_work: index_count,
            roof_work: roof_count,
            geometric_error_meters: roof - floor,
            terrain_keys: [],
            detail_piece_keys: [],
        });
    }
    let document = Document {
        format_version: 2,
        building_representation: "footprint-v3",
        key,
        origin,
        buildings: records,
        source_slots: slots,
    };
    out.metadata = serde_json::to_string(&document).map_err(|e| e.to_string())?;
    Ok(out)
}

/// One outline chunk rebuilt for the browser. Each buffer can be taken once;
/// the browser then decodes it exactly as it decodes a packed chunk.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct OutlineChunk {
    built: BuiltChunk,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl OutlineChunk {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(key: &str, origin: Vec<f64>, bytes: &[u8]) -> Result<OutlineChunk, String> {
        let origin: [f64; 3] = origin
            .try_into()
            .map_err(|_| "Outline chunk origin needs three values".to_string())?;
        let built = build(key, origin, &decode(origin, bytes)?)?;
        Ok(Self { built })
    }
    pub fn take_vertices(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.built.vertices)
    }
    pub fn take_indices(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.built.indices)
    }
    pub fn take_instances(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.built.instances)
    }
    pub fn take_metadata(&mut self) -> String {
        std::mem::take(&mut self.built.metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, side: f64) -> Vec<[f64; 2]> {
        vec![[x, y], [x + side, y], [x + side, y + side], [x, y + side]]
    }
    fn building(id: &str, polygons: Vec<Vec<Vec<[f64; 2]>>>) -> CodecBuilding {
        CodecBuilding {
            global_id: id.into(),
            name: Some("시청".into()),
            source: "vworld-building-register".into(),
            height: Some(12.5),
            levels: Some(4.),
            min_height: 0.,
            render_height: 12.5,
            area_meters2: 196.9,
            building: None,
            min_height_raw: None,
            min_height_ignored: false,
            polygons,
            roofs: Vec::new(),
        }
    }

    #[test]
    fn outlines_and_attributes_survive_a_round_trip_within_one_step() {
        let origin = [0.85, 0., 0.38];
        let s = 1e-6;
        let mut courtyard = building(
            "gis/391501",
            vec![vec![
                square(0.8501, 0.3801, 4. * s),
                square(0.8501 + s, 0.3801 + s, s),
            ]],
        );
        courtyard.name = None;
        let mut other = building(
            "osm/way/7",
            vec![
                vec![square(0.8502, 0.3802, s)],
                vec![square(0.8503, 0.3802, s)],
            ],
        );
        other.source = "unknown".into();
        other.height = None;
        other.levels = None;
        other.render_height = 0.71375;
        other.min_height = 0.25;
        let input = vec![courtyard, other];
        let decoded = decode(origin, &encode(origin, &input).unwrap()).unwrap();
        for (a, b) in input.iter().zip(&decoded) {
            assert_eq!(
                (&a.global_id, &a.name, &a.source, a.height, a.levels),
                (&b.global_id, &b.name, &b.source, b.height, b.levels)
            );
            assert_eq!(
                (a.min_height, a.render_height, a.area_meters2),
                (b.min_height, b.render_height, b.area_meters2)
            );
            for (p, q) in a
                .polygons
                .iter()
                .flatten()
                .flatten()
                .zip(b.polygons.iter().flatten().flatten())
            {
                assert!(
                    (p[0] - q[0]).abs() <= COORD_STEP / 2.
                        && (p[1] - q[1]).abs() <= COORD_STEP / 2.
                );
            }
        }
    }

    #[test]
    fn rebuilt_mesh_has_a_roof_prefix_and_one_quad_per_edge() {
        let origin = [0.85, 0., 0.38];
        let s = 1e-6;
        let input = vec![building(
            "gis/1",
            vec![vec![
                square(0.8501, 0.3801, 4. * s),
                square(0.8501 + s, 0.3801 + s, s),
            ]],
        )];
        let built = build("overview:13/0/0:0", origin, &input).unwrap();
        let metadata: serde_json::Value = serde_json::from_str(&built.metadata).unwrap();
        let record = &metadata["buildings"][0];
        // A square with a square hole is 8 roof triangles and 8 wall quads.
        assert_eq!(record["roofIndexCount"], 24);
        assert_eq!(record["fullWork"], 24 + 8 * 6);
        assert_eq!(built.indices.len(), 72);
        assert_eq!(built.vertices.len(), (24 + 8 * 4) * 28);
        assert_eq!(built.instances.len(), 56);
    }

    #[test]
    fn source_roof_triangles_are_kept_only_where_earcut_would_differ() {
        let origin = [0.85, 0., 0.38];
        let ring = square(0.8501, 0.3801, 1e-6);
        let mut earcut = earcut::Earcut::new();
        let derived = roof_triangles(std::slice::from_ref(&ring), &mut earcut);
        let mut same = building("gis/1", vec![vec![ring.clone()]]);
        same.roofs = vec![Some(derived.clone())];
        let plain = building("gis/1", vec![vec![ring.clone()]]);
        assert_eq!(
            encode(origin, &[same]).unwrap(),
            encode(origin, &[plain]).unwrap()
        );
        // The other diagonal of the square: earcut would not choose it.
        let other: Vec<u32> = if derived[..3].contains(&1) && derived[..3].contains(&3) {
            vec![0, 1, 2, 0, 2, 3]
        } else {
            vec![1, 2, 3, 1, 3, 0]
        };
        let mut kept = building("gis/1", vec![vec![ring]]);
        kept.roofs = vec![Some(other.clone())];
        let decoded = decode(origin, &encode(origin, &[kept]).unwrap()).unwrap();
        assert_eq!(decoded[0].roofs, vec![Some(other)]);
    }

    #[test]
    fn a_sliver_that_rounds_to_a_line_still_loads() {
        let origin = [0.85, 0., 0.38];
        let x = 0.8501;
        let sliver = vec![
            [x, 0.3801],
            [x + COORD_STEP / 4., 0.3801 + 1e-6],
            [x, 0.3801 + 2e-6],
        ];
        let decoded = decode(
            origin,
            &encode(origin, &[building("gis/9", vec![vec![sliver]])]).unwrap(),
        )
        .unwrap();
        let built = build("overview:13/0/0:0", origin, &decoded).unwrap();
        let f =
            |n: usize| f32::from_le_bytes(built.instances[n * 4..n * 4 + 4].try_into().unwrap());
        assert!(
            f(0) < f(2) && f(1) < f(3),
            "the runtime rejects an empty box"
        );
        let metadata: serde_json::Value = serde_json::from_str(&built.metadata).unwrap();
        assert_eq!(metadata["buildings"][0]["roofIndexCount"], 3);
    }

    #[test]
    fn heights_that_are_not_whole_millimetres_are_kept_exactly() {
        let origin = [0.85, 0., 0.38];
        let mut b = building("gis/2", vec![vec![square(0.8501, 0.3801, 1e-6)]]);
        b.render_height = 14.9141;
        b.height = Some(0.71375);
        let decoded = decode(origin, &encode(origin, &[b]).unwrap()).unwrap();
        assert_eq!(
            (decoded[0].render_height, decoded[0].height),
            (14.9141, Some(0.71375))
        );
    }

    #[test]
    fn osm_ids_sources_and_building_types_survive_a_round_trip() {
        let origin = [0.85, 0., 0.38];
        let at = |n: f64| vec![vec![square(0.8501 + n * 2e-6, 0.3801, 1e-6)]];
        let mut way = building("way/1266004301", at(0.));
        way.source = "OSM height".into();
        way.building = Some("apartments".into());
        let mut relation = building("relation/18027043", at(1.));
        relation.source = "OSM height".into();
        relation.min_height_raw = Some("65.5".into());
        relation.min_height_ignored = true;
        let mut other = building("way/7", at(2.));
        other.source = "unknown".into();
        other.building = Some("house".into());
        let mut inline = building("osm/node/3", at(3.));
        inline.source = "building:levels".into();
        let mut rare = building("way/8", at(4.));
        rare.source = "surveyed".into();
        let input = vec![way, relation, other, inline, rare];
        let bytes = encode(origin, &input).unwrap();
        assert_eq!(&bytes[..4], MAGIC);
        let decoded = decode(origin, &bytes).unwrap();
        for (a, b) in input.iter().zip(&decoded) {
            assert_eq!(
                (&a.global_id, &a.source, &a.building),
                (&b.global_id, &b.source, &b.building)
            );
            assert_eq!(
                (&a.min_height_raw, a.min_height_ignored),
                (&b.min_height_raw, b.min_height_ignored)
            );
        }
        let built = build("overview:13/0/0:0", origin, &decoded).unwrap();
        let metadata: serde_json::Value = serde_json::from_str(&built.metadata).unwrap();
        let records = metadata["buildings"].as_array().unwrap();
        assert_eq!(records[0]["building"], "apartments");
        assert_eq!(records[1]["minHeightRaw"], "65.5");
        assert_eq!(records[1]["minHeightIgnored"], true);
        assert!(
            records[3].get("building").is_none() && records[3].get("minHeightIgnored").is_none()
        );
    }

    #[test]
    fn first_trial_chunks_still_decode() {
        // WGF1: one `gis/5` building, registered height 12 m, no name, a 4-step square.
        let mut bytes = b"WGF1".to_vec();
        let attributes = [HEIGHT_IS_RENDER | NUMERIC_ID, 10, 0xc0, 0xbb, 0x01, 100];
        let geometry = [1, 2, 4, 0, 0, 8, 0, 0, 8, 7, 0];
        bytes.extend([1, attributes.len() as u8]);
        bytes.extend(attributes);
        bytes.extend(geometry);
        let decoded = decode([0.85, 0., 0.38], &bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        let b = &decoded[0];
        assert_eq!(
            (
                b.global_id.as_str(),
                b.source.as_str(),
                b.height,
                b.area_meters2
            ),
            ("gis/5", "vworld-building-register", Some(12.), 1.)
        );
        assert_eq!((b.building.as_deref(), b.min_height_ignored), (None, false));
        assert_eq!(b.polygons[0][0].len(), 4);
    }

    #[test]
    fn damaged_chunks_are_rejected() {
        let origin = [0.85, 0., 0.38];
        let bytes = encode(
            origin,
            &[building("gis/1", vec![vec![square(0.8501, 0.3801, 1e-6)]])],
        )
        .unwrap();
        assert!(decode(origin, &bytes[..bytes.len() - 1]).is_err());
        let mut extra = bytes.clone();
        extra.push(0);
        assert!(decode(origin, &extra).is_err());
        assert!(decode(origin, b"WGF0").is_err());
    }
}

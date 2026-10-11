use crate::common::*;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    io::BufReader,
    path::{Path, PathBuf},
};
use tiff::{
    decoder::{Decoder, DecodingResult},
    tags::Tag,
};
#[derive(Clone)]
pub struct Raster {
    pub path: PathBuf,
    pub width: usize,
    pub height: usize,
    pub west: f64,
    pub north: f64,
    pub step: f64,
}
impl Raster {
    pub fn inspect(path: &Path) -> Result<Self> {
        let mut d = Decoder::new(BufReader::new(fs::File::open(path)?))?;
        let (w, h) = d.dimensions()?;
        let s = d.get_tag_f64_vec(Tag::ModelPixelScaleTag)?;
        let t = d.get_tag_f64_vec(Tag::ModelTiepointTag)?;
        let keys = d.get_tag_u16_vec(Tag::GeoKeyDirectoryTag)?;
        ensure!(
            keys.len() >= 4 && keys[4..].chunks_exact(4).any(|k| k == [2048, 0, 1, 4326]),
            "Expected EPSG:4326"
        );
        let point = keys[4..].chunks_exact(4).any(|k| k == [1025, 0, 1, 2]);
        ensure!(
            w == 3600 && h == 3600 && s.len() >= 2 && t.len() >= 6 && (s[0] - s[1]).abs() < 1e-12,
            "Unexpected Copernicus raster profile"
        );
        Ok(Self {
            path: path.into(),
            width: w as usize,
            height: h as usize,
            west: t[3] - t[0] * s[0] - if point { s[0] / 2.0 } else { 0.0 },
            north: t[4] + t[1] * s[1] + if point { s[1] / 2.0 } else { 0.0 },
            step: s[0],
        })
    }
    pub fn decode(&self) -> Result<Vec<f32>> {
        let mut d = Decoder::new(BufReader::new(fs::File::open(&self.path)?))?;
        let DecodingResult::F32(v) = d.read_image()? else {
            bail!("Expected Float32 DSM")
        };
        ensure!(
            v.len() == self.width * self.height && v.iter().all(|v| v.is_finite()),
            "Incomplete or nodata DSM: {}",
            self.path.display()
        );
        Ok(v)
    }
}
pub struct Mosaic {
    pub rasters: Vec<Raster>,
    loaded: HashMap<usize, Vec<f32>>,
    west: f64,
    north: f64,
    step: f64,
}
impl Mosaic {
    pub fn open(source: &Path) -> Result<Self> {
        let mut paths: Vec<PathBuf> = if source.is_dir() {
            fs::read_dir(source)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "tif"))
                .collect()
        } else {
            let xml = fs::read_to_string(source)?;
            let document = roxmltree::Document::parse(&xml)?;
            ensure!(
                document
                    .descendants()
                    .any(|n| n.has_tag_name("SRS") && n.text() == Some("EPSG:4326")),
                "Only EPSG:4326 VRT supported"
            );
            document
                .descendants()
                .filter(|n| n.has_tag_name("SimpleSource"))
                .map(|n| {
                    let filename = n
                        .children()
                        .find(|n| n.has_tag_name("SourceFilename"))
                        .context("VRT source filename")?;
                    let name = filename.text().context("Empty VRT source")?;
                    let rect = n
                        .children()
                        .find(|n| n.has_tag_name("SrcRect"))
                        .context("VRT source rectangle")?;
                    ensure!(
                        rect.attribute("xOff") == Some("0")
                            && rect.attribute("yOff") == Some("0")
                            && rect.attribute("xSize") == Some("3600")
                            && rect.attribute("ySize") == Some("3600"),
                        "Only full Copernicus VRT cells supported"
                    );
                    Ok(if filename.attribute("relativeToVRT") == Some("1") {
                        source.parent().context("VRT directory")?.join(name)
                    } else {
                        PathBuf::from(name)
                    })
                })
                .collect::<Result<_>>()?
        };
        paths.sort();
        let rasters: Vec<_> = paths
            .iter()
            .map(|p| Raster::inspect(p))
            .collect::<Result<_>>()?;
        ensure!(!rasters.is_empty(), "No elevation rasters");
        let west = rasters.iter().map(|r| r.west).fold(f64::INFINITY, f64::min);
        let north = rasters
            .iter()
            .map(|r| r.north)
            .fold(f64::NEG_INFINITY, f64::max);
        let step = rasters[0].step;
        ensure!(
            rasters.iter().all(|r| (r.step - step).abs() < 1e-12),
            "Mixed raster spacing"
        );
        Ok(Self {
            rasters,
            loaded: HashMap::new(),
            west,
            north,
            step,
        })
    }
    fn pixel(&mut self, c: i64, r: i64) -> Result<f64> {
        let lon = self.west + (c as f64 + 0.5) * self.step;
        let lat = self.north - (r as f64 + 0.5) * self.step;
        let (index, tile) = self
            .rasters
            .iter()
            .enumerate()
            .find(|(_, v)| {
                lon >= v.west
                    && lon < v.west + v.width as f64 * v.step
                    && lat <= v.north
                    && lat > v.north - v.height as f64 * v.step
            })
            .context("No retained DSM tile at sample")?;
        let x = ((lon - tile.west) / tile.step).floor() as usize;
        let y = ((tile.north - lat) / tile.step).floor() as usize;
        if let std::collections::hash_map::Entry::Vacant(e) = self.loaded.entry(index) {
            e.insert(tile.decode()?);
        }
        Ok(self.loaded[&index][y * tile.width + x] as f64)
    }
    pub fn sample(&mut self, lon: f64, lat: f64) -> Result<f32> {
        let c = (lon - self.west) / self.step - 0.5;
        let r = (self.north - lat) / self.step - 0.5;
        let x = c.floor() as i64;
        let y = r.floor() as i64;
        let fx = c - x as f64;
        let fz = r - y as f64;
        Ok((self.pixel(x, y)? * (1.0 - fx) * (1.0 - fz)
            + self.pixel(x + 1, y)? * fx * (1.0 - fz)
            + self.pixel(x, y + 1)? * (1.0 - fx) * fz
            + self.pixel(x + 1, y + 1)? * fx * fz) as f32)
    }
}
pub fn generate(source: &Path, out: &Path, seoul: bool, skip_dem: bool) -> Result<()> {
    let p = if seoul {
        Projection::seoul()
    } else {
        Projection::local()
    };
    let extent = if seoul { 23040.0 } else { 12000.0 };
    let step = 30.0;
    let pad = if seoul { 8 } else { 0 };
    let size = (2.0 * extent / step) as usize + 1;
    let padded = size + 2 * pad;
    let mut raster = Mosaic::open(source)?;
    let mut raw = Vec::with_capacity(padded * padded);
    for r in 0..padded {
        for c in 0..padded {
            let ll = p.lnglat(
                -extent + (c as f64 - pad as f64) * step,
                -extent + (r as f64 - pad as f64) * step,
            );
            raw.push(raster.sample(ll[0], ll[1])?);
        }
    }
    let values = if seoul {
        let smooth = filtered(&raw, padded);
        (0..size)
            .flat_map(|r| {
                smooth[(r + pad) * padded + pad..(r + pad) * padded + pad + size].to_vec()
            })
            .collect()
    } else {
        raw
    };
    let grid = Grid {
        size,
        step,
        extent,
        values,
        projection: p,
    };
    grid.validate()?;
    let bounds = p.bounds(extent);
    let minimum = grid.values.iter().copied().fold(f32::INFINITY, f32::min);
    let maximum = grid
        .values
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let meta = json!({"name":if seoul{"서울 beta_2 추정 지면"}else{"기준역 주변 산·지형"},"origin":p.origin(),"extent_m":extent,"grid":{"columns":size,"rows":size,"step_m":step},"grid_size":size,"grid_step_m":step,"bounds":bounds,"minimum_m":minimum,"maximum_m":maximum,"height_type":if seoul{HEIGHT_TYPE}else{"DSM — includes vegetation and building surfaces; not a bare-earth DTM"},"vertical_datum":"EGM2008","exaggeration":1,"source_file":"terrain.vrt","source_url":SOURCE_URL,"attribution":ATTRIBUTION,"row_order":"north-to-south","first_x_m":-extent,"first_z_m":-extent,"format":"little-endian float32, row-major","byteLength":grid.values.len()*4,"generator":"wgpu-map-data Rust"});
    write(
        out.join(if seoul {
            "ground-grid.bin"
        } else {
            "terrain-grid.bin"
        }),
        float_bytes(&grid.values),
    )?;
    if seoul {
        write_json(out.join("ground-grid.json"), &meta)?;
        let mut tiles = Vec::new();
        for row in 0..12 {
            for col in 0..12 {
                let key = format!("{col}-{row}");
                let mut tile = json!({"key":key,"gpuId":1000+tiles.len(),"bounds":[col as i32*3840-23040,row as i32*3840-23040,(col+1)as i32*3840-23040,(row+1)as i32*3840-23040],"lods":{}});
                for (lod, stride) in [("coarse", 4), ("medium", 2), ("fine", 1)] {
                    let mesh = terrain_mesh(
                        &grid,
                        row * 128,
                        col * 128,
                        128 / stride,
                        stride,
                        [0.38, 0.52, 0.43],
                        [0.64, 0.62, 0.51],
                        -1.,
                    );
                    let raw = float_bytes(&mesh);
                    let blob = gzip(&raw, 6)?;
                    let filename = format!("{key}-{lod}.bin.gz");
                    write(out.join("terrain").join(&filename), &blob)?;
                    tile["lods"][lod] = json!({"url":format!("data/terrain/{filename}"),"byteLength":raw.len(),"compressedByteLength":blob.len(),"vertexCount":mesh.len()/10,"step":stride*30});
                }
                tiles.push(tile);
            }
            println!("Terrain row {}/12", row + 1);
        }
        write_json(
            out.join("terrain-catalog.json"),
            &json!({"origin":p.origin(),"bounds":bounds,"local_bounds":[-extent,-extent,extent,extent],"tile_size_m":3840,"tiles":tiles,"height_type":HEIGHT_TYPE,"vertical_datum":"EGM2008","exaggeration":1,"source_url":SOURCE_URL,"source_resolution":"1 arc-second (nominal 30 m)","attribution":ATTRIBUTION,"compression":"gzip files; browser DecompressionStream('gzip') before Float32 upload"}),
        )?;
    } else {
        let mesh = terrain_mesh(
            &grid,
            0,
            0,
            200,
            4,
            [0.23, 0.55, 0.36],
            [0.74, 0.66, 0.43],
            0.,
        );
        write(out.join("terrain.bin"), float_bytes(&mesh))?;
        let mut meta = meta;
        meta["mesh_step_m"] = json!(120);
        meta["vertex_count"] = json!(mesh.len() / 10);
        meta["center_elevation_m"] = json!(round(grid.values[size * size / 2] as f64, 1));
        let pbf = source
            .parent()
            .context("Source directory")?
            .join("../raw/osm/south-korea-261009.osm.pbf");
        let mut peaks = Vec::new();
        crate::osm::visit(&pbf, |obj| {
            if let osmpbfreader::OsmObj::Node(node) = obj {
                if node.tags.get("natural").map(|v| v.as_str()) != Some("peak") {
                    return Ok(());
                }
                let [x, z] = p.local(node.lon(), node.lat());
                if x.abs().max(z.abs()) > extent {
                    return Ok(());
                }
                let Some(name) = node.tags.get("name:ko").or(node.tags.get("name")) else {
                    return Ok(());
                };
                peaks.push(json!({"name":name.as_str(),"lon":node.lon(),"lat":node.lat(),"surface_elevation_m":round(raster.sample(node.lon(),node.lat())? as f64,1),"osm_elevation_m":node.tags.get("ele").and_then(|v|v.parse::<f64>().ok()).filter(|v|v.is_finite()),"osm_node_id":node.id.0}));
            }
            Ok(())
        })?;
        peaks.sort_by(|a, b| {
            b["surface_elevation_m"]
                .as_f64()
                .unwrap()
                .total_cmp(&a["surface_elevation_m"].as_f64().unwrap())
        });
        meta["peaks"] = json!(peaks);
        meta["dem_tile_count"] = json!(dem_keys(p, extent).len());
        write_json(out.join("terrain.json"), &meta)?;
    }
    if !skip_dem {
        let mut keys = Vec::new();
        if seoul {
            height_png(&out.join("terrain/dem/flat.png"), &vec![0.; 65536])?;
        }
        for key in dem_keys(p, extent) {
            let mut heights = Vec::with_capacity(65536);
            for r in 0..256 {
                for c in 0..256 {
                    let [x, z] = tile_local(p, key, r, c);
                    let h = if seoul {
                        let t = ((extent - x.abs()).min(extent - z.abs()) / 180.0).clamp(0.0, 1.0);
                        grid.clamped(x, z, false) * t * t * (3.0 - 2.0 * t)
                    } else {
                        let ll = p.lnglat(x, z);
                        raster.sample(ll[0], ll[1])? as f64
                    };
                    heights.push(h);
                }
            }
            let name = format!("{}/{}/{}", key.0, key.1, key.2);
            height_png(
                &out.join(if seoul { "terrain/dem" } else { "dem" })
                    .join(format!("{name}.png")),
                &heights,
            )?;
            keys.push(name);
        }
        if seoul {
            write_json(
                out.join("terrain/dem-keys.json"),
                &json!({"keys":keys,"minzoom":10,"maxzoom":13,"tileSize":256,"encoding":"mapbox","bounds":bounds,"url":"data/terrain/dem/{z}/{x}/{y}.png","exaggeration":1,"fallback_url":"data/terrain/dem/flat.png","edge_blend_m":180,"height_type":HEIGHT_TYPE}),
            )?;
        }
    }
    println!("Generated {}×{} grid in {}", size, size, out.display());
    Ok(())
}
pub fn city(out: &Path) -> Result<()> {
    let meta = read_json(out.join("terrain.json"))?;
    let size = meta["grid_size"].as_u64().context("Grid size")? as usize;
    let raw = read_floats(out.join("terrain-grid.bin"))?;
    ensure!(raw.len() == size * size, "Terrain grid length");
    let center = size / 2;
    let radius = 80;
    let pad = 8;
    let cropped = 177;
    let mut local = Vec::new();
    for r in center - radius - pad..=center + radius + pad {
        local.extend_from_slice(
            &raw[r * size + center - radius - pad..=r * size + center + radius + pad],
        );
    }
    let smooth = filtered(&local, cropped);
    let values = (0..161)
        .flat_map(|r| smooth[(r + pad) * cropped + pad..(r + pad) * cropped + pad + 161].to_vec())
        .collect();
    let p = Projection::local();
    let grid = Grid {
        size: 161,
        step: 30.,
        extent: 2400.,
        values,
        projection: p,
    };
    write(out.join("city-grid.bin"), float_bytes(&grid.values))?;
    let mut mesh = terrain_mesh(
        &grid,
        0,
        0,
        160,
        1,
        [0.22, 0.61, 0.59],
        [0.88, 0.70, 0.37],
        -2.,
    );
    // Urban colors use the city 10–80 m range. Normals/ground remain shared.
    for v in mesh.chunks_exact_mut(10) {
        let t = ((v[1] - 10.) / 70.).clamp(0., 1.);
        for (i, (a, b)) in [(0.22, 0.88), (0.61, 0.70), (0.59, 0.37)]
            .into_iter()
            .enumerate()
        {
            v[6 + i] = a * (1. - t) + b * t;
        }
    }
    let surface = mesh.len() / 10;
    let mut segments = 0;
    for triangle in mesh.clone().chunks_exact(30) {
        let points: [[f32; 3]; 3] =
            std::array::from_fn(|i| triangle[i * 10..i * 10 + 3].try_into().unwrap());
        if points
            .iter()
            .any(|p| p[0].abs() > 2220. || p[2].abs() > 2220.)
        {
            continue;
        }
        let low = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        let high = points
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        for h in ((low as i32 / 5 + 1) * 5..=high as i32).step_by(5) {
            let mut crossings = Vec::new();
            for i in 0..3 {
                let a = points[i];
                let b = points[(i + 1) % 3];
                if (a[1] <= h as f32 && (h as f32) < b[1])
                    || (b[1] <= h as f32 && (h as f32) < a[1])
                {
                    let t = (h as f32 - a[1]) / (b[1] - a[1]);
                    crossings.push(std::array::from_fn::<_, 3, _>(|i| a[i] + (b[i] - a[i]) * t));
                }
            }
            if crossings.len() != 2 {
                continue;
            }
            let a = crossings[0];
            let b = crossings[1];
            let dx = b[0] - a[0];
            let dz = b[2] - a[2];
            let len = dx.hypot(dz);
            if len < 0.01 {
                continue;
            }
            let width = if h % 20 == 0 { 1.5 } else { 0.8 };
            let offset = [-dz / len * width, dx / len * width];
            let color = if h % 20 == 0 {
                [0.62, 0.38, 0.13]
            } else {
                [0.10, 0.40, 0.37]
            };
            for (p, s) in [(a, 1.), (b, 1.), (b, -1.), (a, 1.), (b, -1.), (a, -1.)] {
                mesh.extend([
                    p[0] + offset[0] * s,
                    h as f32 + 0.35,
                    p[2] + offset[1] * s,
                    0.,
                    1.,
                    0.,
                    color[0],
                    color[1],
                    color[2],
                    -3.,
                ]);
            }
            segments += 1;
        }
    }
    write(out.join("city.bin"), float_bytes(&mesh))?;
    let mut keys = Vec::new();
    for key in dem_keys(p, 2400.) {
        let name = format!("{}/{}/{}", key.0, key.1, key.2);
        let decoder = png::Decoder::new(BufReader::new(fs::File::open(
            out.join("dem").join(format!("{name}.png")),
        )?));
        let mut reader = decoder.read_info()?;
        let mut rgb = vec![0; reader.output_buffer_size().context("PNG buffer")?];
        let info = reader.next_frame(&mut rgb)?;
        ensure!(
            info.color_type == png::ColorType::Rgb && info.width == 256 && info.height == 256,
            "Unexpected source DEM"
        );
        let mut combined = Vec::new();
        let mut city = Vec::new();
        for r in 0..256 {
            for c in 0..256 {
                let [x, z] = tile_local(p, key, r, c);
                let t = ((2400. - x.abs()).min(2400. - z.abs()) / 180.).clamp(0., 1.);
                let weight = t * t * (3. - 2. * t);
                let i = (r * 256 + c) * 3;
                let original = -10000.
                    + (rgb[i] as u32 * 65536 + rgb[i + 1] as u32 * 256 + rgb[i + 2] as u32) as f64
                        * 0.1;
                let h = grid.clamped(x, z, false);
                combined.push(original * (1. - weight) + h * weight);
                city.push(h * weight);
            }
        }
        height_png(&out.join("city-dem").join(format!("{name}.png")), &combined)?;
        height_png(
            &out.join("city-only-dem").join(format!("{name}.png")),
            &city,
        )?;
        keys.push(name);
    }
    write_json(
        out.join("city.json"),
        &json!({"name":"기준역 도시 지형","origin":p.origin(),"extent_m":2400,"bounds":p.bounds(2400.),"combined_bounds":meta["bounds"],"grid_size":161,"grid_step_m":30,"mesh_step_m":30,"vertex_count":mesh.len()/10,"surface_vertex_count":surface,"contour_segment_count":segments,"contour_interval_m":5,"major_contour_interval_m":20,"edge_blend_m":180,"minimum_m":grid.values.iter().copied().fold(f32::INFINITY,f32::min),"maximum_m":grid.values.iter().copied().fold(f32::NEG_INFINITY,f32::max),"center_elevation_m":round(grid.values[161*161/2]as f64,1),"raw_center_elevation_m":round(raw[size*size/2]as f64,1),"height_type":HEIGHT_TYPE,"vertical_datum":"EGM2008","exaggeration":1,"dem_tile_keys":keys,"source_url":SOURCE_URL,"attribution":ATTRIBUTION}),
    )?;
    Ok(())
}

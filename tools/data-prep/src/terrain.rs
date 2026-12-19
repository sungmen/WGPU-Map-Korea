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
pub fn generate(source: &Path, out: &Path, skip_dem: bool) -> Result<()> {
    let p = Projection::seoul();
    let extent = 23040.0;
    let step = 30.0;
    let pad = 8;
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
    let smooth = filtered(&raw, padded);
    let values = (0..size)
        .flat_map(|r| smooth[(r + pad) * padded + pad..(r + pad) * padded + pad + size].to_vec())
        .collect();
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
    let meta = json!({"name":"서울 beta_2 추정 지면","origin":p.origin(),"extent_m":extent,"grid":{"columns":size,"rows":size,"step_m":step},"grid_size":size,"grid_step_m":step,"bounds":bounds,"minimum_m":minimum,"maximum_m":maximum,"height_type":HEIGHT_TYPE,"vertical_datum":"EGM2008","exaggeration":1,"source_file":"terrain.vrt","source_url":SOURCE_URL,"attribution":ATTRIBUTION,"row_order":"north-to-south","first_x_m":-extent,"first_z_m":-extent,"format":"little-endian float32, row-major","byteLength":grid.values.len()*4,"generator":"wgpu-map-data Rust"});
    write(out.join("ground-grid.bin"), float_bytes(&grid.values))?;
    {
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
    }
    if !skip_dem {
        let mut keys = Vec::new();
        height_png(&out.join("terrain/dem/flat.png"), &vec![0.; 65536])?;
        for key in dem_keys(p, extent) {
            let mut heights = Vec::with_capacity(65536);
            for r in 0..256 {
                for c in 0..256 {
                    let [x, z] = tile_local(p, key, r, c);
                    let t = ((extent - x.abs()).min(extent - z.abs()) / 180.0).clamp(0.0, 1.0);
                    let h = grid.clamped(x, z, false) * t * t * (3.0 - 2.0 * t);
                    heights.push(h);
                }
            }
            let name = format!("{}/{}/{}", key.0, key.1, key.2);
            height_png(
                &out.join("terrain/dem").join(format!("{name}.png")),
                &heights,
            )?;
            keys.push(name);
        }
        {
            write_json(
                out.join("terrain/dem-keys.json"),
                &json!({"keys":keys,"minzoom":10,"maxzoom":13,"tileSize":256,"encoding":"mapbox","bounds":bounds,"url":"data/terrain/dem/{z}/{x}/{y}.png","exaggeration":1,"fallback_url":"data/terrain/dem/flat.png","edge_blend_m":180,"height_type":HEIGHT_TYPE}),
            )?;
        }
    }
    println!("Generated {}×{} grid in {}", size, size, out.display());
    Ok(())
}

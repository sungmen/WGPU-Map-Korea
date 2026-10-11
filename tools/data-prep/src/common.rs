use anyhow::{Result, ensure};
use flate2::{Compression, GzBuilder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};
pub const ATTRIBUTION: &str = "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved";
pub const SOURCE_URL: &str = "https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM";
pub const HEIGHT_TYPE: &str = "Estimated ground from Copernicus GLO-30 DSM: 5x5 morphological opening at 30 m, followed by weighted 3x3 smoothing, capped at source DSM. Not a surveyed bare-earth DTM; vegetation and building residuals remain.";
#[derive(Clone, Copy, Debug)]
pub struct Projection {
    pub lon: f64,
    pub lat: f64,
    pub scale: f64,
    pub ox: f64,
    pub oz: f64,
}
impl Projection {
    pub fn new(lon: f64, lat: f64) -> Self {
        Self {
            lon,
            lat,
            scale: 1.0 / (2.0 * std::f64::consts::PI * 6371008.8 * lat.to_radians().cos()),
            ox: (lon + 180.0) / 360.0,
            oz: (1.0
                - (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0)
                    .tan()
                    .ln()
                    / std::f64::consts::PI)
                / 2.0,
        }
    }
    pub fn seoul() -> Self {
        Self::new(126.978, 37.5665)
    }
    pub fn local() -> Self {
        Self::new(126.9779692, 37.5662952)
    }
    pub fn local(self, lon: f64, lat: f64) -> [f64; 2] {
        [
            (lon + 180.0) / 360.0 - self.ox,
            (1.0 - (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0)
                .tan()
                .ln()
                / std::f64::consts::PI)
                / 2.0
                - self.oz,
        ]
        .map(|v| v / self.scale)
    }
    pub fn lnglat(self, x: f64, z: f64) -> [f64; 2] {
        [
            (self.ox + x * self.scale) * 360.0 - 180.0,
            (std::f64::consts::PI * (1.0 - 2.0 * (self.oz + z * self.scale)))
                .sinh()
                .atan()
                .to_degrees(),
        ]
    }
    pub fn origin(self) -> Value {
        json!({"lon":self.lon,"lat":self.lat})
    }
    pub fn bounds(self, extent: f64) -> [f64; 4] {
        let a = self.lnglat(-extent, -extent);
        let b = self.lnglat(extent, extent);
        [a[0], b[1], b[0], a[1]]
    }
}
pub fn read_json(path: impl AsRef<Path>) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
pub fn write_json(path: impl AsRef<Path>, value: &Value) -> Result<()> {
    write(path, serde_json::to_vec(value)?)
}
pub fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> Result<()> {
    if let Some(p) = path.as_ref().parent() {
        fs::create_dir_all(p)?;
    }
    fs::write(path, bytes)?;
    Ok(())
}
pub fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn float_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
pub fn gzip(bytes: &[u8], level: u32) -> Result<Vec<u8>> {
    let mut w = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::new(level));
    w.write_all(bytes)?;
    Ok(w.finish()?)
}
pub fn read_floats(path: impl AsRef<Path>) -> Result<Vec<f32>> {
    let b = fs::read(path)?;
    ensure!(b.len() % 4 == 0, "Unaligned float grid");
    let v: Vec<_> = b
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    ensure!(v.iter().all(|v| v.is_finite()), "Missing or invalid height");
    Ok(v)
}
#[derive(Clone)]
pub struct Grid {
    pub size: usize,
    pub step: f64,
    pub extent: f64,
    pub values: Vec<f32>,
    pub projection: Projection,
}
impl Grid {
    pub fn load(folder: &Path, seoul: bool) -> Result<Self> {
        let meta = read_json(folder.join(if seoul {
            "ground-grid.json"
        } else {
            "city.json"
        }))?;
        let g = Self {
            size: meta["grid_size"].as_u64().unwrap_or(0) as usize,
            step: meta["grid_step_m"].as_f64().unwrap_or(0.0),
            extent: meta["extent_m"].as_f64().unwrap_or(0.0),
            projection: Projection::new(
                meta["origin"]["lon"].as_f64().unwrap_or(0.0),
                meta["origin"]["lat"].as_f64().unwrap_or(0.0),
            ),
            values: read_floats(folder.join(if seoul {
                "ground-grid.bin"
            } else {
                "city-grid.bin"
            }))?,
        };
        g.validate()?;
        Ok(g)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.size >= 2
                && self.values.len() == self.size * self.size
                && self.step > 0.0
                && ((self.size - 1) as f64 * self.step - 2.0 * self.extent).abs() < 1e-6
                && self.values.iter().all(|v| v.is_finite()),
            "Invalid grid dimensions or heights"
        );
        Ok(())
    }
    pub fn sample(&self, x: f64, z: f64, triangular: bool) -> Result<f64> {
        ensure!(
            x.is_finite()
                && z.is_finite()
                && x.abs() <= self.extent + 1e-7
                && z.abs() <= self.extent + 1e-7,
            "Footprint outside ground grid"
        );
        Ok(self.clamped(x, z, triangular))
    }
    pub fn clamped(&self, x: f64, z: f64, triangular: bool) -> f64 {
        let c = ((x + self.extent) / self.step).clamp(0.0, (self.size - 1) as f64);
        let r = ((z + self.extent) / self.step).clamp(0.0, (self.size - 1) as f64);
        let a = (c as usize).min(self.size - 2);
        let b = (r as usize).min(self.size - 2);
        let fx = c - a as f64;
        let fz = r - b as f64;
        let [v0, v1, v2, v3] = [
            b * self.size + a,
            b * self.size + a + 1,
            (b + 1) * self.size + a,
            (b + 1) * self.size + a + 1,
        ]
        .map(|i| self.values[i] as f64);
        if triangular {
            if fx + fz <= 1.0 {
                v0 + (v1 - v0) * fx + (v2 - v0) * fz
            } else {
                v3 + (v2 - v3) * (1.0 - fx) + (v1 - v3) * (1.0 - fz)
            }
        } else {
            v0 * (1.0 - fx) * (1.0 - fz)
                + v1 * fx * (1.0 - fz)
                + v2 * (1.0 - fx) * fz
                + v3 * fx * fz
        }
    }
    pub fn normal(&self, row: usize, col: usize) -> [f32; 3] {
        let z0 = row.saturating_sub(1);
        let z1 = (row + 1).min(self.size - 1);
        let x0 = col.saturating_sub(1);
        let x1 = (col + 1).min(self.size - 1);
        let dx = (self.values[row * self.size + x1] - self.values[row * self.size + x0])
            / ((x1 - x0) as f32 * self.step as f32);
        let dz = (self.values[z1 * self.size + col] - self.values[z0 * self.size + col])
            / ((z1 - z0) as f32 * self.step as f32);
        normalize([-dx, 1.0, -dz])
    }
}
pub fn normalize(n: [f32; 3]) -> [f32; 3] {
    let len = n.iter().map(|v| v * v).sum::<f32>().sqrt();
    n.map(|v| v / len)
}
pub fn filtered(raw: &[f32], size: usize) -> Vec<f32> {
    let morph = |data: &[f32], min: bool| -> Vec<f32> {
        (0..size * size)
            .map(|i| {
                let mut value = if min {
                    f32::INFINITY
                } else {
                    f32::NEG_INFINITY
                };
                for dr in -2..=2 {
                    for dc in -2..=2 {
                        let r =
                            (i as isize / size as isize + dr).clamp(0, size as isize - 1) as usize;
                        let c =
                            (i as isize % size as isize + dc).clamp(0, size as isize - 1) as usize;
                        value = if min {
                            value.min(data[r * size + c])
                        } else {
                            value.max(data[r * size + c])
                        };
                    }
                }
                value
            })
            .collect()
    };
    let opened = morph(&morph(raw, true), false);
    (0..size * size)
        .map(|i| {
            let mut v = 0.0f32;
            for dr in -1isize..=1 {
                for dc in -1isize..=1 {
                    let r = (i as isize / size as isize + dr).clamp(0, size as isize - 1) as usize;
                    let c = (i as isize % size as isize + dc).clamp(0, size as isize - 1) as usize;
                    v += opened[r * size + c]
                        * if dr == 0 { 2.0 } else { 1.0 }
                        * if dc == 0 { 2.0 } else { 1.0 };
                }
            }
            (v / 16.0).min(raw[i])
        })
        .collect()
}
#[allow(clippy::too_many_arguments)] // Explicit spatial slice and material parameters.
pub fn terrain_mesh(
    grid: &Grid,
    row: usize,
    col: usize,
    cells: usize,
    stride: usize,
    color0: [f32; 3],
    color1: [f32; 3],
    id: f32,
) -> Vec<f32> {
    let mut mesh = Vec::with_capacity(cells * cells * 60);
    for r in 0..cells {
        for c in 0..cells {
            for (rr, cc) in [
                (r, c),
                (r + 1, c),
                (r, c + 1),
                (r, c + 1),
                (r + 1, c),
                (r + 1, c + 1),
            ] {
                let rr = row + rr * stride;
                let cc = col + cc * stride;
                let h = grid.values[rr * grid.size + cc];
                let t = (h / 800.0).clamp(0.0, 1.0);
                mesh.extend([
                    (-grid.extent + cc as f64 * grid.step) as f32,
                    h,
                    (-grid.extent + rr as f64 * grid.step) as f32,
                ]);
                mesh.extend(grid.normal(rr, cc));
                mesh.extend(std::array::from_fn::<_, 3, _>(|i| {
                    color0[i] * (1.0 - t) + color1[i] * t
                }));
                mesh.push(id);
            }
        }
    }
    mesh
}
pub fn height_png(path: &Path, heights: &[f64]) -> Result<()> {
    ensure!(heights.len() == 65536, "DEM tile size");
    let rgb: Vec<u8> = heights
        .iter()
        .flat_map(|h| {
            let e = ((h + 10000.0) * 10.0)
                .round_ties_even()
                .clamp(0.0, 16777215.0) as u32;
            [(e >> 16) as u8, (e >> 8) as u8, e as u8]
        })
        .collect();
    write_rgb_png(path, &rgb)
}
pub fn write_rgb_png(path: &Path, rgb: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(fs::File::create(path)?), 256, 256);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb)?;
    Ok(())
}
pub fn dem_keys(projection: Projection, extent: f64) -> Vec<(u32, u32, u32)> {
    let mut result = Vec::new();
    for zoom in 10..=13 {
        let n = (1 << zoom) as f64;
        let lo = [
            projection.ox - extent * projection.scale,
            projection.oz - extent * projection.scale,
        ]
        .map(|v| (v * n).floor() as u32);
        let hi = [
            projection.ox + extent * projection.scale,
            projection.oz + extent * projection.scale,
        ]
        .map(|v| (v * n).floor() as u32);
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                result.push((zoom, x, y));
            }
        }
    }
    result
}
pub fn tile_local(projection: Projection, key: (u32, u32, u32), r: usize, c: usize) -> [f64; 2] {
    let n = (1 << key.0) as f64;
    [
        ((key.1 as f64 + (c as f64 + 0.5) / 256.0) / n - projection.ox) / projection.scale,
        ((key.2 as f64 + (r as f64 + 0.5) / 256.0) / n - projection.oz) / projection.scale,
    ]
}
pub fn round(value: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (value * scale).round_ties_even() / scale
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ground_triangle_matches_nonplanar_mesh() {
        let g = Grid {
            size: 2,
            step: 2.,
            extent: 1.,
            projection: Projection::seoul(),
            values: vec![0., 0., 0., 8.],
        };
        assert_eq!(g.sample(0., 0., true).unwrap(), 0.);
        assert_eq!(g.sample(0., 0., false).unwrap(), 2.);
        assert_eq!(g.sample(0.5, 0.5, true).unwrap(), 4.);
        assert!(g.sample(2., 0., true).is_err());
    }
    #[test]
    fn projection_roundtrip() {
        let p = Projection::seoul();
        let [x, z] = p.local(127.1, 37.6);
        let q = p.lnglat(x, z);
        assert!((q[0] - 127.1).abs() < 1e-10 && (q[1] - 37.6).abs() < 1e-10);
    }
    #[test]
    fn ground_filter_removes_spike_never_exceeds_dsm() {
        let mut v = vec![5.; 81];
        v[40] = 100.;
        let g = filtered(&v, 9);
        assert_eq!(g[40], 5.);
        assert!(g.iter().zip(v).all(|(g, v)| *g <= v));
    }
    #[test]
    fn corrupt_grid_fails() {
        let g = Grid {
            size: 2,
            step: 2.,
            extent: 1.,
            projection: Projection::seoul(),
            values: vec![0., f32::NAN, 0., 0.],
        };
        assert!(g.validate().is_err());
    }
}

use anyhow::{Result, ensure};
use std::{
    fs,
    io::BufReader,
    path::{Path, PathBuf},
};
use tiff::{decoder::Decoder, tags::Tag};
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
}

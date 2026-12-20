use anyhow::Result;
use flate2::{Compression, GzBuilder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};
pub const ATTRIBUTION: &str = "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved";
pub const SOURCE_URL: &str = "https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM";
pub const HEIGHT_TYPE: &str = "Estimated ground from Copernicus GLO-30 DSM: 5x5 morphological opening at 30 m, followed by weighted 3x3 smoothing, capped at source DSM. Not a surveyed bare-earth DTM; vegetation and building residuals remain.";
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
pub fn round(value: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (value * scale).round_ties_even() / scale
}

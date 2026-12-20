use crate::common::round;
use anyhow::{Result, ensure};
use geo::{Area, BooleanOps, Geometry, MultiPolygon};
use serde_json::{Value, json};
pub fn meters(raw: &Value) -> Option<f64> {
    let raw = raw.as_str()?;
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^\s*(\d+(?:\.\d+)?)\s*(m|meters?|metres?|ft|feet)?\s*$").unwrap()
    });
    let c = re.captures(raw)?;
    let mut v = c[1].parse::<f64>().ok()?;
    if c.get(2)
        .is_some_and(|v| ["ft", "feet"].contains(&v.as_str().to_lowercase().as_str()))
    {
        v *= 0.3048;
    }
    v.is_finite().then_some(v)
}
pub fn height(properties: &Value) -> Value {
    let registered = properties["height_m"]
        .as_f64()
        .filter(|v| v.is_finite() && *v > 0.);
    let levels = properties["building_levels_raw"]
        .as_str()
        .filter(|s| s.parse::<f64>().is_ok() && s.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| *v > 0. && *v <= 150.);
    let (h, source) = if let Some(h) = registered {
        (h, "OSM height")
    } else if let Some(n) = levels {
        (n * 3., "building:levels")
    } else {
        (1.5, "unknown")
    };
    let parsed = meters(&properties["min_height_raw"]);
    let minimum = parsed
        .filter(|v| source != "unknown" && *v < h)
        .unwrap_or(0.);
    json!({"height":if source=="unknown"{None}else{Some(round(h,3))},"renderHeight":h,"source":source,"levels":levels,"minHeight":minimum,"minHeightRaw":properties["min_height_raw"],"minHeightIgnored":!properties["min_height_raw"].is_null()&&(source=="unknown"||parsed.is_none_or(|v|v>=h))})
}
pub fn polygon_from(value: &Value) -> Result<MultiPolygon<f64>> {
    let g: geojson::Geometry = serde_json::from_value(value.clone())?;
    let geometry: Geometry<f64> = (&g).try_into()?;
    let polygon = match geometry {
        Geometry::Polygon(p) => MultiPolygon(vec![p]),
        Geometry::MultiPolygon(p) => p,
        _ => anyhow::bail!("Expected polygon"),
    };
    let valid = polygon.union(&MultiPolygon(vec![]));
    ensure!(valid.unsigned_area().is_finite(), "Non-finite polygon");
    Ok(valid)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn height_policies_and_invalid_minima() {
        assert_eq!(
            height(&json!({"height_m":10,"min_height_raw":"5 ft"}))["minHeight"],
            json!(1.524)
        );
        assert_eq!(
            height(&json!({"building_levels_raw":"3"}))["renderHeight"],
            9.
        );
        assert_eq!(
            height(&json!({"building_levels_raw":"151"}))["height"],
            Value::Null
        );
        assert_eq!(
            height(&json!({"height_m":10,"min_height_raw":"20m"}))["minHeightIgnored"],
            true
        );
        assert!(meters(&json!("-2m")).is_none());
    }
}

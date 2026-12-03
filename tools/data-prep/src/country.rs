use crate::{buildings::meters, common::*, osm, subway::clip_segment, terrain::Mosaic};
use anyhow::{Context, Result, ensure};
use md5::Md5;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    io::{BufWriter, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const DEM: &str = "https://copernicus-dem-30m.s3.amazonaws.com/";
const OSM: &str = "https://download.geofabrik.de/asia/";
pub(crate) const KOREA_OSM_SHA256: &str =
    "70007aa979f8e362ca609fdc2d6302164c2f1379f11c8fc5fd39a7a2e79d3c17";
pub(crate) fn digest_file(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut sha = Sha256::new();
    let mut buffer = vec![0; 1048576];
    loop {
        let n = f.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
    }
    Ok(format!("{:x}", sha.finalize()))
}
pub fn fetch(
    url: &str,
    path: &Path,
    expected_md5: Option<&str>,
    kind: Option<&str>,
) -> Result<Value> {
    let file_name = path.file_name().context("Download filename")?;
    let file_name = file_name.to_string_lossy();
    let receipt_path = path.with_file_name(format!("{file_name}.receipt.json"));
    if path.exists() && receipt_path.exists() {
        let mut receipt = read_json(&receipt_path)?;
        if receipt["url"] == url
            && receipt["sha256"] == digest_file(path)?
            && expected_md5.is_none_or(|v| receipt["md5"] == v)
        {
            if receipt["file"] != file_name.as_ref() {
                receipt["file"] = json!(file_name);
                write_json(&receipt_path, &receipt)?;
            }
            return Ok(receipt);
        }
    }
    fs::create_dir_all(path.parent().context("Download directory")?)?;
    let partial = path.with_file_name(format!("{file_name}.part"));
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()?;
    let mut last = None;
    for attempt in 0..3 {
        let result = (|| -> Result<Value> {
            let mut response = client.get(url).send()?.error_for_status()?;
            let expected = response.content_length();
            let modified = response
                .headers()
                .get("last-modified")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let mut output = BufWriter::new(fs::File::create(&partial)?);
            let mut sha = Sha256::new();
            let mut md5 = Md5::new();
            let mut size = 0u64;
            let mut first = Vec::new();
            let mut buffer = vec![0; 1048576];
            loop {
                let n = response.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                if first.len() < 128 {
                    first.extend_from_slice(&buffer[..n.min(128 - first.len())]);
                }
                output.write_all(&buffer[..n])?;
                sha.update(&buffer[..n]);
                md5.update(&buffer[..n]);
                size += n as u64;
            }
            output.flush()?;
            drop(output);
            ensure!(
                expected.is_none_or(|n| n == size) && size > 0,
                "Content-Length mismatch or empty download"
            );
            match kind {
                Some("tiff") => ensure!(
                    first.starts_with(b"II*\0")
                        || first.starts_with(b"MM\0*")
                        || first.starts_with(b"II+\0")
                        || first.starts_with(b"MM\0+"),
                    "Not TIFF"
                ),
                Some("pbf") => ensure!(
                    first.windows(9).any(|v| v == b"OSMHeader"),
                    "Missing OSM PBF header"
                ),
                _ => {}
            }
            let md5 = format!("{:x}", md5.finalize());
            ensure!(
                expected_md5.is_none_or(|v| v == md5),
                "Provider MD5 mismatch"
            );
            fs::rename(&partial, path)?;
            let receipt = json!({"url":url,"file":file_name,"bytes":size,"sha256":format!("{:x}",sha.finalize()),"md5":md5,"last_modified":modified,"downloaded_at_unix_seconds":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()});
            write_json(&receipt_path, &receipt)?;
            Ok(receipt)
        })();
        match result {
            Ok(value) => return Ok(value),
            Err(error) => {
                last = Some(error);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_secs(1 << attempt));
                }
            }
        }
    }
    Err(last.context("Download failure")?)
}
fn poly_rings(text: &str) -> Result<Vec<Vec<[f64; 2]>>> {
    let mut rings = Vec::new();
    let mut current = None;
    for line in text.lines().skip(1) {
        let line = line.trim();
        if line == "END" {
            if let Some(ring) = current.take() {
                rings.push(ring);
            }
        } else if current.is_none() {
            ensure!(
                !line.starts_with('!'),
                "Hole rings require explicit handling"
            );
            current = Some(Vec::new());
        } else {
            let nums: Vec<f64> = line
                .split_whitespace()
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()?;
            ensure!(nums.len() == 2, "Invalid extract polygon");
            current.as_mut().unwrap().push([nums[0], nums[1]]);
        }
    }
    ensure!(!rings.is_empty(), "Empty extract polygon");
    Ok(rings)
}
fn inside(point: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut yes = false;
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if (a[1] > point[1]) != (b[1] > point[1])
            && point[0] < (b[0] - a[0]) * (point[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            yes = !yes;
        }
    }
    yes
}
fn intersects(x: f64, y: f64, ring: &[[f64; 2]]) -> bool {
    if [[x, y], [x + 1., y], [x, y + 1.], [x + 1., y + 1.]]
        .into_iter()
        .any(|p| inside(p, ring))
    {
        return true;
    }
    ring.iter().zip(ring.iter().cycle().skip(1)).any(|(a, b)| {
        clip_segment(
            [a[0] - x - 0.5, a[1] - y - 0.5],
            [b[0] - x - 0.5, b[1] - y - 0.5],
            0.5,
        )
        .is_some()
    })
}
pub fn download(root: &Path, snapshot: &str, workers: usize) -> Result<()> {
    ensure!(
        regex::Regex::new(r"^\d{6}$")?.is_match(snapshot) && (1..=8).contains(&workers),
        "Use YYMMDD and 1–8 workers"
    );
    let root = fs::canonicalize(root).or_else(|_| {
        fs::create_dir_all(root)?;
        fs::canonicalize(root)
    })?;
    let metadata = root.join("raw/metadata");
    let mut receipts = Vec::new();
    for (url, name) in [
        (format!("{OSM}south-korea.poly"), "south-korea.poly"),
        (format!("{DEM}tileList.txt"), "copernicus-tileList.txt"),
        (format!("{DEM}readme.html"), "copernicus-readme.html"),
    ] {
        receipts.push(fetch(&url, &metadata.join(name), None, None)?);
    }
    let rings = poly_rings(&fs::read_to_string(metadata.join("south-korea.poly"))?)?;
    let points: Vec<_> = rings.iter().flatten().copied().collect();
    let bbox = [
        points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
        points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
        points
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max),
        points
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max),
    ];
    let expression = regex::Regex::new(r"^Copernicus_DSM_COG_10_N(\d+)_00_E(\d+)_00_DEM$")?;
    let tiles: Vec<_> = fs::read_to_string(metadata.join("copernicus-tileList.txt"))?
        .lines()
        .filter_map(|tile| {
            let c = expression.captures(tile)?;
            let lat: f64 = c[1].parse().ok()?;
            let lon: f64 = c[2].parse().ok()?;
            (lon + 1. >= bbox[0]
                && lon <= bbox[2]
                && lat + 1. >= bbox[1]
                && lat <= bbox[3]
                && rings.iter().any(|r| intersects(lon, lat, r)))
            .then(|| tile.to_owned())
        })
        .collect();
    ensure!(!tiles.is_empty(), "No matching elevation tiles");
    let osm_name = format!("south-korea-{snapshot}.osm.pbf");
    let checksum = metadata.join(format!("{osm_name}.md5"));
    receipts.push(fetch(
        &format!("{OSM}{osm_name}.md5"),
        &checksum,
        None,
        None,
    )?);
    let md5 = fs::read_to_string(checksum)?
        .split_whitespace()
        .next()
        .context("Missing checksum")?
        .to_owned();
    ensure!(
        regex::Regex::new(r"^[0-9a-f]{32}$")?.is_match(&md5),
        "Invalid provider MD5"
    );
    let mut jobs: VecDeque<_> = tiles
        .iter()
        .map(|tile| {
            (
                format!("{DEM}{tile}/{tile}.tif"),
                root.join("raw/elevation").join(format!("{tile}.tif")),
                None,
                Some("tiff"),
            )
        })
        .collect();
    jobs.push_back((
        format!("{OSM}{osm_name}"),
        root.join("raw/osm").join(osm_name),
        Some(md5),
        Some("pbf"),
    ));
    let mut manifest = json!({"region":"South Korea","coverage_basis":"Geofabrik South Korea extract polygon; not a legal boundary","elevation_type":"DSM; includes vegetation/building surfaces, not bare-earth DTM","resolution":"1 arc-second (nominal 30 m)","horizontal_crs":"EPSG:4326","vertical_datum":"EGM2008; verify with product documentation","elevation_source_release":"Copernicus DEM 2021 AWS release","building_source":"OpenStreetMap via Geofabrik; height/levels only where contributed","official_buildings":{"status":"requires_vworld_login","url":"https://www.vworld.kr/dtmk/dtmk_ntads_s002.do?svcCde=NA&dsId=18"},"sources":["https://registry.opendata.aws/copernicus-dem/","https://download.geofabrik.de/asia/south-korea.html"],"licenses":{"elevation":"Copernicus DEM licence; see raw/metadata/copernicus-readme.html","osm":"ODbL 1.0; attribution: OpenStreetMap contributors / Geofabrik"},"downloads":receipts,"failures":[],"status":"in_progress","bbox":bbox,"selected_elevation_tiles":tiles});
    write_json(root.join("metadata.json"), &manifest)?;
    let queue = Arc::new(Mutex::new(std::mem::take(&mut jobs)));
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| -> Result<()> {
        for _ in 0..workers {
            let queue = queue.clone();
            let sender = sender.clone();
            scope.spawn(move || {
                loop {
                    let job = { queue.lock().unwrap().pop_front() };
                    let Some((url, path, md5, kind)) = job else {
                        break;
                    };
                    let result = fetch(&url, &path, md5.as_deref(), kind);
                    if sender.send((url, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        for (url, result) in receiver {
            match result {
                Ok(v) => manifest["downloads"].as_array_mut().unwrap().push(v),
                Err(e) => manifest["failures"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"url":url,"error":e.to_string()})),
            }
            write_json(root.join("metadata.json"), &manifest)?;
        }
        Ok(())
    })?;
    let failed = !manifest["failures"].as_array().unwrap().is_empty();
    manifest["status"] = json!(if failed {
        "partial_download"
    } else {
        "public_sources_downloaded"
    });
    manifest["total_bytes"] = json!(
        manifest["downloads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["bytes"].as_u64().unwrap_or(0))
            .sum::<u64>()
    );
    write_json(root.join("metadata.json"), &manifest)?;
    ensure!(!failed, "Some public downloads failed; see metadata.json");
    Ok(())
}
pub fn prepare(root: &Path, pbf: &Path) -> Result<()> {
    let meta = read_json(root.join("metadata.json"))?;
    ensure!(
        meta["status"] == "public_sources_downloaded",
        "Finish downloads before processing"
    );
    let out = root.join("processed");
    fs::create_dir_all(&out)?;
    let mosaic = Mosaic::open(&root.join("raw/elevation"))?;
    let mut tiles = Vec::new();
    for r in &mosaic.rasters {
        let values = r.decode()?;
        let min = values.iter().copied().fold(f32::INFINITY, f32::min);
        let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        tiles.push(json!({"file":r.path.file_name().unwrap().to_string_lossy(),"width":r.width,"height":r.height,"dtype":"float32","crs":"EPSG:4326","bounds":[r.west,r.north-r.height as f64*r.step,r.west+r.width as f64*r.step,r.north],"minimum_surface_elevation_m":min,"maximum_surface_elevation_m":max}));
    }
    let west = mosaic
        .rasters
        .iter()
        .map(|r| r.west)
        .fold(f64::INFINITY, f64::min);
    let north = mosaic
        .rasters
        .iter()
        .map(|r| r.north)
        .fold(f64::NEG_INFINITY, f64::max);
    let east = mosaic
        .rasters
        .iter()
        .map(|r| r.west + r.width as f64 * r.step)
        .fold(f64::NEG_INFINITY, f64::max);
    let south = mosaic
        .rasters
        .iter()
        .map(|r| r.north - r.height as f64 * r.step)
        .fold(f64::INFINITY, f64::min);
    let step = mosaic.rasters[0].step;
    let width = ((east - west) / step).round() as usize;
    let height = ((north - south) / step).round() as usize;
    let mut vrt = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><VRTDataset rasterXSize=\"{width}\" rasterYSize=\"{height}\"><SRS>EPSG:4326</SRS><GeoTransform>{west},{step},0,{north},0,-{step}</GeoTransform><VRTRasterBand dataType=\"Float32\" band=\"1\"><NoDataValue>nan</NoDataValue>"
    );
    for r in &mosaic.rasters {
        let name = r.path.file_name().unwrap().to_string_lossy();
        ensure!(
            !name.contains(['<', '>', '&', '\"']),
            "Invalid raster filename"
        );
        vrt.push_str(&format!("<SimpleSource><SourceFilename relativeToVRT=\"1\">../raw/elevation/{name}</SourceFilename><SourceBand>1</SourceBand><SrcRect xOff=\"0\" yOff=\"0\" xSize=\"3600\" ySize=\"3600\"/><DstRect xOff=\"{}\" yOff=\"{}\" xSize=\"3600\" ySize=\"3600\"/></SimpleSource>",((r.west-west)/step).round(),((north-r.north)/step).round()));
    }
    vrt.push_str("</VRTRasterBand></VRTDataset>");
    write(out.join("terrain.vrt"), vrt)?;
    let objects = osm::building_objects(pbf)?;
    let partial = out.join("buildings.geojson.part");
    let mut output = BufWriter::new(fs::File::create(&partial)?);
    output.write_all(b"{\"type\":\"FeatureCollection\",\"features\":[\n")?;
    let mut counts = json!({"building_areas_seen":0,"building_features":0,"geometry_failures":0,"features_with_height_m":0,"features_with_levels_tag":0,"features_with_unparsed_height":0,"features_with_missing_height":0});
    let mut geometry_failures = Vec::new();
    let mut first = true;
    for obj in objects.values() {
        let (geometry, kind, id) = match obj {
            osmpbfreader::OsmObj::Way(w)
                if w.nodes.len() >= 4
                    && w.nodes.first() == w.nodes.last()
                    && (w.tags.get("building").is_some_and(|v| v != "no")
                        || w.tags.get("building:part").is_some_and(|v| v != "no")) =>
            {
                let points = osm::coordinates(w, &objects)?;
                let ring = geo::LineString::from(
                    points.into_iter().map(|p| (p[0], p[1])).collect::<Vec<_>>(),
                );
                (
                    Ok(geo::MultiPolygon(vec![geo::Polygon::new(ring, vec![])])),
                    "way",
                    w.id.0,
                )
            }
            osmpbfreader::OsmObj::Relation(r)
                if r.tags.get("building").is_some_and(|v| v != "no")
                    || r.tags.get("building:part").is_some_and(|v| v != "no") =>
            {
                (osm::relation_polygon(r, &objects), "relation", r.id.0)
            }
            _ => continue,
        };
        counts["building_areas_seen"] = json!(counts["building_areas_seen"].as_u64().unwrap() + 1);
        let geometry = match geometry {
            Ok(g) => g,
            Err(error) => {
                geometry_failures
                    .push(json!({"building_id":format!("{kind}/{id}"),"error":error.to_string()}));
                counts["geometry_failures"] =
                    json!(counts["geometry_failures"].as_u64().unwrap() + 1);
                continue;
            }
        };
        let tags = obj.tags();
        let raw = tags.get("height").map(|v| v.as_str());
        let height = meters(&json!(raw)).filter(|v| *v > 0.);
        let feature = json!({"type":"Feature","geometry":geojson::Geometry::from(&geometry),"properties":{"building_id":format!("{kind}/{id}"),"source":"OpenStreetMap","building":tags.get("building").map(|v|v.as_str()),"building_part":tags.get("building:part").map(|v|v.as_str()),"name":tags.get("name").map(|v|v.as_str()),"height_m":height,"height_raw":raw,"height_source":height.map(|_|"OSM height tag"),"height_estimated":false,"building_levels_raw":tags.get("building:levels").map(|v|v.as_str()),"min_height_raw":tags.get("min_height").map(|v|v.as_str()),"ground_elevation_m":null}});
        if !first {
            output.write_all(b",\n")?;
        }
        serde_json::to_writer(&mut output, &feature)?;
        first = false;
        for (key, flag) in [
            ("building_features", true),
            ("features_with_height_m", height.is_some()),
            (
                "features_with_levels_tag",
                tags.get("building:levels").is_some(),
            ),
            (
                "features_with_unparsed_height",
                raw.is_some() && height.is_none(),
            ),
            ("features_with_missing_height", height.is_none()),
        ] {
            if flag {
                counts[key] = json!(counts[key].as_u64().unwrap() + 1);
            }
        }
    }
    output.write_all(b"\n]}\n")?;
    output.flush()?;
    drop(output);
    fs::rename(partial, out.join("buildings.geojson"))?;
    counts["output_bytes"] = json!(fs::metadata(out.join("buildings.geojson"))?.len());
    write_json(
        root.join("quality_report.json"),
        &json!({"elevation_tiles":tiles,"building_source":"OSM; contributed tags, not official surveyed heights","buildings_crs":"EPSG:4326","heights_inferred_from_levels":false,"ground_elevation_sampled":false,"official_buildings_downloaded":false,"buildings":counts,"geometry_failures":geometry_failures,"terrain_vrt":{"width":width,"height":height,"crs":"EPSG:4326","nodata":"NaN"},"generator":"wgpu-map-data Rust"}),
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extract_polygon_intersection_handles_containment_crossing_and_contact() {
        let ring = [[0., 0.], [2., 0.], [2., 2.], [0., 2.]];
        assert!(intersects(0.5, 0.5, &ring));
        assert!(intersects(2., 1., &ring));
        assert!(!intersects(5., 5., &ring));
        assert!(poly_rings("region\n!1\n0 0\nEND\nEND").is_err());
    }
    #[test]
    fn checksum_streaming_matches_known_bytes() {
        let p = std::env::temp_dir().join(format!("wgpu-hash-test-{}", std::process::id()));
        fs::write(&p, b"abc").unwrap();
        assert_eq!(digest_file(&p).unwrap(), sha(b"abc"));
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn downloader_retries_records_checksums_and_refetches_corrupted_cache() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/dem.tif", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for attempt in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                let bytes = stream.read(&mut request).unwrap();
                assert!(bytes > 0, "HTTP request must contain bytes");
                if attempt == 0 {
                    stream.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nII*\0test").unwrap();
                }
            }
        });
        let folder = std::env::temp_dir().join(format!("wgpu-fetch-test-{}", std::process::id()));
        let path = folder.join("dem.tif");
        let receipt = fetch(&url, &path, None, Some("tiff")).unwrap();
        assert_eq!(receipt["bytes"], 8);
        assert_eq!(receipt["sha256"], sha(b"II*\0test"));
        assert_eq!(fetch(&url, &path, None, Some("tiff")).unwrap(), receipt);
        fs::write(&path, b"corrupt").unwrap();
        fetch(&url, &path, None, Some("tiff")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"II*\0test");
        server.join().unwrap();
        fs::remove_dir_all(folder).unwrap();
    }
}

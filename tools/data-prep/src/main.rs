mod buildings;
mod common;
mod country;
#[path = "../../../src/footprint_codec.rs"]
// The browser-only `OutlineChunk` wrapper is unused here.
#[allow(dead_code)]
mod footprint_codec;
mod korea;
mod korea_subway;
mod korea_verify;
mod metro;
mod osm;
mod overview;
mod poi;
mod serve;
mod subway;
mod terrain;
#[path = "../../../src/terrain_geometry.rs"]
mod terrain_geometry;
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
#[derive(Parser)]
#[command(about = "Public Korea GIS pipeline — native Rust; no Python/GDAL runtime")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Export planar urban rail from the pinned nationwide OpenStreetMap snapshot.
    KoreaMetro {
        #[arg(long)]
        pbf: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Extract named points of interest from the pinned nationwide OSM snapshot.
    KoreaPoi {
        #[arg(long)]
        pbf: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Derive original-footprint indexed buildings from a completed V2 dataset.
    KoreaFootprints {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Index a verified OSM extract for a lightweight building refresh.
    KoreaBuildingIndex {
        #[arg(long)]
        pbf: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        index: PathBuf,
    },
    /// Replace all building footprints while keeping the compact terrain grid inventory.
    KoreaRefreshBuildings {
        #[arg(long)]
        terrain_source: PathBuf,
        #[arg(long)]
        index: PathBuf,
        #[arg(long)]
        receipt: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Write each building chunk as one compact outline file instead of
        /// packed mesh, index, instance and metadata files.
        #[arg(long)]
        outline_chunks: bool,
    },
    /// Validate all indexed footprint payloads and per-building LOD ranges.
    VerifyFootprints {
        #[arg(long)]
        dataset: PathBuf,
    },
    /// Measure the compact outline format against an existing footprint dataset.
    CompactTrial {
        #[arg(long)]
        dataset: PathBuf,
        /// Also write each compact chunk here, named by its resource key.
        #[arg(long)]
        write: Option<PathBuf>,
        /// A copy of the dataset whose chunks are replaced by ones rebuilt from
        /// the compact format, for comparing the two on screen.
        #[arg(long)]
        rebuild_into: Option<PathBuf>,
    },
    VerifyKorea {
        #[arg(long)]
        dataset: PathBuf,
        #[arg(long, default_value = "../data/south-korea")]
        sources: PathBuf,
    },
    Serve {
        #[arg(long, default_value = "dist")]
        dir: PathBuf,
        #[arg(long, default_value_t = 8091)]
        port: u16,
        /// Versioned national dataset directory (contains manifest.json).
        #[arg(long)]
        data_root: Option<PathBuf>,
    },
    Korea {
        #[arg(long, default_value = "../data/south-korea")]
        data: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Optional local directory with subway.json and subway.bin.gz.
        #[arg(long)]
        subway_source: Option<PathBuf>,
        /// Reuse a completed disk extraction index after verifying source hashes.
        #[arg(long)]
        resume: bool,
        /// Optional west,south,east,north subset, for validation before a full run.
        #[arg(long, value_delimiter = ',')]
        bounds: Vec<f64>,
    },
    Download {
        #[arg(long, default_value = "../data/south-korea")]
        data: PathBuf,
        #[arg(long, default_value = "261009")]
        snapshot: String,
        #[arg(long, default_value_t = 4)]
        workers: usize,
    },
    PrepareCountry {
        #[arg(long, default_value = "../data/south-korea")]
        data: PathBuf,
        #[arg(long)]
        pbf: Option<PathBuf>,
    },
    Terrain {
        #[arg(long, default_value = "../data/south-korea/processed/terrain.vrt")]
        source: PathBuf,
        #[arg(long, default_value = ".local-data/local")]
        out: PathBuf,
        #[arg(long)]
        skip_dem: bool,
    },
    City {
        #[arg(long, default_value = ".local-data/local")]
        out: PathBuf,
    },
    Local {
        #[arg(
            long,
            default_value = "../data/south-korea/processed/buildings.geojson"
        )]
        source: PathBuf,
        #[arg(long, default_value = ".local-data/local")]
        out: PathBuf,
    },
    Subway {
        #[arg(long, default_value = "../data/south-korea/raw/subway")]
        source: PathBuf,
        #[arg(
            long,
            default_value = "../data/south-korea/raw/osm/south-korea-261009.osm.pbf"
        )]
        pbf: PathBuf,
        #[arg(long, default_value = ".local-data/local")]
        out: PathBuf,
    },
    SeoulTerrain {
        #[arg(long, default_value = "../data/south-korea/processed/terrain.vrt")]
        source: PathBuf,
        #[arg(long, default_value = ".local-data/seoul")]
        out: PathBuf,
        #[arg(long)]
        skip_dem: bool,
    },
    SeoulBuildings {
        #[arg(
            long,
            default_value = "../data/south-korea/processed/buildings.geojson"
        )]
        source: PathBuf,
        #[arg(
            long,
            default_value = "../data/south-korea/raw/osm/south-korea-261009.osm.pbf"
        )]
        pbf: PathBuf,
        #[arg(long, default_value = ".local-data/seoul")]
        out: PathBuf,
    },
    SeoulOverview {
        #[arg(long, default_value = ".local-data/seoul")]
        out: PathBuf,
    },
    SeoulSubway {
        #[arg(long, default_value = "../data/south-korea/raw/subway")]
        source: PathBuf,
        #[arg(
            long,
            default_value = "../data/south-korea/raw/osm/south-korea-261009.osm.pbf"
        )]
        pbf: PathBuf,
        #[arg(long, default_value = ".local-data/seoul")]
        out: PathBuf,
    },
}
fn main() -> Result<()> {
    let started = std::time::Instant::now();
    match Cli::parse().command {
        Command::KoreaMetro { pbf, out } => metro::export(&pbf, &out)?,
        Command::KoreaPoi { pbf, out } => poi::export(&pbf, &out)?,
        Command::KoreaFootprints { source, out } => korea::footprints::derive(&source, &out)?,
        Command::KoreaBuildingIndex { pbf, sha256, index } => {
            korea::footprints::index_buildings(&pbf, &sha256, &index)?
        }
        Command::KoreaRefreshBuildings {
            terrain_source,
            index,
            receipt,
            out,
            outline_chunks,
        } => korea::footprints::refresh(&terrain_source, &index, &receipt, &out, outline_chunks)?,
        Command::VerifyFootprints { dataset } => korea::footprints::verify(&dataset)?,
        Command::CompactTrial {
            dataset,
            write,
            rebuild_into,
        } => korea::compact_trial::run(&dataset, write.as_deref(), rebuild_into.as_deref())?,
        Command::VerifyKorea { dataset, sources } => korea_verify::verify(&dataset, &sources)?,
        Command::Serve {
            dir,
            port,
            data_root,
        } => serve::serve(&dir, port, data_root.as_deref())?,
        Command::Korea {
            data,
            out,
            subway_source,
            resume,
            bounds,
        } => korea::generate(&data, &out, resume, &bounds, subway_source.as_deref())?,
        Command::Download {
            data,
            snapshot,
            workers,
        } => country::download(&data, &snapshot, workers)?,
        Command::PrepareCountry { data, pbf } => country::prepare(
            &data,
            &pbf.unwrap_or_else(|| data.join("raw/osm/south-korea-261009.osm.pbf")),
        )?,
        Command::Terrain {
            source,
            out,
            skip_dem,
        } => terrain::generate(&source, &out, false, skip_dem)?,
        Command::SeoulTerrain {
            source,
            out,
            skip_dem,
        } => terrain::generate(&source, &out, true, skip_dem)?,
        Command::City { out } => terrain::city(&out)?,
        Command::Local { source, out } => buildings::local(&source, &out)?,
        Command::SeoulBuildings { source, pbf, out } => buildings::seoul(&source, &pbf, &out)?,
        Command::SeoulOverview { out } => overview::generate(&out)?,
        Command::Subway { source, pbf, out } => subway::generate(&source, &pbf, &out, false)?,
        Command::SeoulSubway { source, pbf, out } => subway::generate(&source, &pbf, &out, true)?,
    }
    println!("Completed in {:.2} s", started.elapsed().as_secs_f64());
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn national_bounds_accept_one_comma_separated_argument() {
        let cli = Cli::try_parse_from([
            "wgpu-map-data",
            "korea",
            "--out",
            "korea-v2",
            "--bounds",
            "126.95,37.55,127.00,37.59",
        ])
        .unwrap();
        let Command::Korea {
            bounds,
            subway_source,
            ..
        } = cli.command
        else {
            panic!("Expected Korea command")
        };
        assert_eq!(bounds, vec![126.95, 37.55, 127.00, 37.59]);
        assert_eq!(subway_source, None);
    }

    #[test]
    fn national_subway_input_requires_an_explicit_path() {
        let cli = Cli::try_parse_from([
            "wgpu-map-data",
            "korea",
            "--out",
            "korea-v2-local",
            "--subway-source",
            ".local-data/seoul-subway",
        ])
        .unwrap();
        let Command::Korea { subway_source, .. } = cli.command else {
            panic!("Expected Korea command")
        };
        assert_eq!(
            subway_source,
            Some(PathBuf::from(".local-data/seoul-subway"))
        );
    }
}

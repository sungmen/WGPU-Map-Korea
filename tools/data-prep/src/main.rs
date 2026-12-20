mod buildings;
mod common;
mod country;
#[path = "../../../src/footprint_codec.rs"]
// The browser-only `OutlineChunk` wrapper is unused here.
#[allow(dead_code)]
mod footprint_codec;
mod korea;
mod korea_verify;
mod metro;
mod osm;
mod poi;
mod serve;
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
        Command::VerifyKorea { dataset, sources } => korea_verify::verify(&dataset, &sources)?,
        Command::Serve {
            dir,
            port,
            data_root,
        } => serve::serve(&dir, port, data_root.as_deref())?,
        Command::Korea {
            data,
            out,
            resume,
            bounds,
        } => korea::generate(&data, &out, resume, &bounds)?,
        Command::Download {
            data,
            snapshot,
            workers,
        } => country::download(&data, &snapshot, workers)?,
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
        let Command::Korea { bounds, .. } = cli.command else {
            panic!("Expected Korea command")
        };
        assert_eq!(bounds, vec![126.95, 37.55, 127.00, 37.59]);
    }
}

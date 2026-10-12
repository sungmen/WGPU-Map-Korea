mod buildings;
mod common;
mod country;
mod osm;
mod overview;
mod serve;
mod subway;
mod terrain;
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
    Serve {
        #[arg(long, default_value = "dist")]
        dir: PathBuf,
        #[arg(long, default_value_t = 8091)]
        port: u16,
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
        #[arg(long, default_value = "dist/data")]
        out: PathBuf,
        #[arg(long)]
        skip_dem: bool,
    },
    City {
        #[arg(long, default_value = "dist/data")]
        out: PathBuf,
    },
    Local {
        #[arg(
            long,
            default_value = "../data/south-korea/processed/buildings.geojson"
        )]
        source: PathBuf,
        #[arg(long, default_value = "dist/data")]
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
        #[arg(long, default_value = "dist/data")]
        out: PathBuf,
    },
    SeoulTerrain {
        #[arg(long, default_value = "../data/south-korea/processed/terrain.vrt")]
        source: PathBuf,
        #[arg(long, default_value = "dist/beta_2/data")]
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
        #[arg(long, default_value = "dist/beta_2/data")]
        out: PathBuf,
    },
    SeoulOverview {
        #[arg(long, default_value = "dist/beta_2/data")]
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
        #[arg(long, default_value = "dist/beta_2/data")]
        out: PathBuf,
    },
}
fn main() -> Result<()> {
    let started = std::time::Instant::now();
    match Cli::parse().command {
        Command::Serve { dir, port } => serve::serve(&dir, port)?,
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

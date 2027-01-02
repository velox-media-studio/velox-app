use std::hint::black_box;
use std::time::Instant;

use velox_model::library::FolderKind;
use velox_naming::{file_badges, parse_folder, parse_media_filename};
use velox_storage::natural_sort_key;

const CPU_GHZ: f64 = 2.30;

const SAMPLE_FILENAMES: &[&str] = &[
    "Dune.Part.Two.2024.2160p.WEB-DL.DDP5.1.Atmos.DV.HDR10Plus.H.265-FLUX.mkv",
    "Oppenheimer.2023.IMAX.2160p.UHD.BluRay.REMUX.HDR.HEVC.DTS-HD.MA.5.1-TRiToN.mkv",
    "Breaking.Bad.S05E14.Ozymandias.1080p.BluRay.x264-ROVERS.mkv",
    "[SubGroup] Sousou no Frieren - 28 [1080p HEVC 10bit AAC][CHS&JPN].mkv",
    "流浪地球2.The.Wandering.Earth.II.2023.2160p.60fps.HQ.WEB-DL.HEVC.DDP5.1.Atmos.mkv",
    "Shogun.2024.S01E01.Anjin.2160p.DSNP.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX.mkv",
    "Spirited.Away.2001.1080p.BluRay.x265.10bit.FLAC.5.1.DualAudio.mkv",
    "进击的巨人.第4季.第16集.1080p.Baha.WEB-DL.AAC.CHT.mp4",
    "The.Bear.S03E01.Tomorrow.1080p.HULU.WEB-DL.DDP5.1.H.264-NTb.mkv",
    "Arcane.S02E09.The.Dirt.Under.Your.Nails.2160p.NF.WEB-DL.DDP5.1.Atmos.DV.H.265.mkv",
    "poster.jpg",
    "movie.nfo",
];

const SEASON_FOLDER_FILES: &[&str] = &[
    "Breaking.Bad.S05E01.Live.Free.or.Die.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E02.Madrigal.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E03.Hazard.Pay.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E04.Fifty-One.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E05.Dead.Freight.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E06.Buyout.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E07.Say.My.Name.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E08.Gliding.Over.All.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E09.Blood.Money.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E10.Buried.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E11.Confessions.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E12.Rabid.Dog.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E13.To'hajiilee.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E14.Ozymandias.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E15.Granite.State.1080p.BluRay.x264.mkv",
    "Breaking.Bad.S05E16.Felina.1080p.BluRay.x264.mkv",
];

fn bench<F: FnMut()>(name: &str, iters: u64, mut f: F) {
    // Warmup
    for _ in 0..(iters / 20).max(5) {
        f();
    }
    let start = Instant::now();
    for _ in 0..iters {
        f();
    }
    let elapsed = start.elapsed();
    let ns_per_op = elapsed.as_nanos() as f64 / iters as f64;
    let ops_per_sec = 1e9 / ns_per_op;
    let cycles = ns_per_op * CPU_GHZ;
    println!(
        "{name:<36} {ns_per_op:>10.1} ns/op  {ops_per_sec:>10.0} ops/s  ~{cycles:>9.0} cyc/op"
    );
}

fn main() {
    println!("Velox Rust Core Hot-Path Benchmark (release, ~{CPU_GHZ:.2} GHz):");
    println!("{}", "-".repeat(82));

    bench("parse_media_filename (12 mixed)", 400, || {
        for &name in SAMPLE_FILENAMES {
            black_box(parse_media_filename(black_box(name)));
        }
    });

    bench("parse_folder (16-ep season)", 300, || {
        black_box(parse_folder(
            black_box("TV/Breaking Bad/Season 5"),
            black_box(SEASON_FOLDER_FILES),
            FolderKind::Auto,
        ));
    });

    bench("file_badges (12 mixed)", 2_000, || {
        for &name in SAMPLE_FILENAMES {
            black_box(file_badges(black_box(name), None));
        }
    });

    bench("natural_sort_key (12 mixed)", 10_000, || {
        for &name in SAMPLE_FILENAMES {
            black_box(natural_sort_key(black_box(name)));
        }
    });
}

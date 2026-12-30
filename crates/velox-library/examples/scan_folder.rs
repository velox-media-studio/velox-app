use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryOptions, LibraryPipeline, TmdbStatus};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::{LibraryFilter, LibraryQuery, MediaType, SourceInput, SourceKind};
use velox_protocol::LocalFileSystem;
use velox_scan::ScanOptions;
use velox_storage::VeloxDatabase;

fn env_key() -> Option<String> {
    std::env::var("VELOX_TMDB_KEY")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn make_client(base: Option<&str>) -> Option<TmdbClient> {
    let key = env_key()?;
    let mut config = TmdbConfig {
        credential: key,
        ..Default::default()
    };
    if let Some(base) = base {
        let trimmed = base.trim_end_matches('/');
        config.api_base = if trimmed.ends_with("/3") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/3")
        };
        config.image_base = format!("{trimmed}/img");
    }
    match TmdbClient::new(config) {
        Ok(client) => Some(client),
        Err(error) => {
            eprintln!("TMDB configuration rejected: {error}");
            None
        }
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut directory: Option<String> = None;
    let mut db_path: Option<String> = None;
    let mut tmdb_base: Option<String> = None;
    let mut json_path: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => db_path = args.next(),
            "--tmdb-base" => tmdb_base = args.next(),
            "--json" => json_path = args.next(),
            other if directory.is_none() => directory = Some(other.to_string()),
            other => {
                eprintln!("unexpected argument: {other}");
                std::process::exit(2);
            }
        }
    }
    let Some(directory) = directory else {
        eprintln!(
            "usage: scan_folder <directory> --db <database> [--tmdb-base <url>] [--json <file>]"
        );
        std::process::exit(2);
    };
    let Some(db_path) = db_path else {
        eprintln!("--db is required");
        std::process::exit(2);
    };
    let dir_path = PathBuf::from(&directory);
    let canonical = std::fs::canonicalize(&dir_path).unwrap_or(dir_path);
    let address = canonical.to_string_lossy().into_owned();
    let db = match VeloxDatabase::open(&db_path) {
        Ok(db) => Arc::new(db),
        Err(error) => {
            eprintln!("failed to open database: {error}");
            std::process::exit(1);
        }
    };
    let source_id = match db.list_sources() {
        Ok(sources) => {
            if let Some(existing) = sources
                .into_iter()
                .find(|source| source.kind == SourceKind::Local && source.address == address)
            {
                existing.id
            } else {
                match db.create_source(&SourceInput {
                    kind: SourceKind::Local,
                    name: "scan".into(),
                    address: address.clone(),
                    options: String::new(),
                    credential_ref: None,
                }) {
                    Ok(source) => source.id,
                    Err(error) => {
                        eprintln!("failed to create source: {error}");
                        std::process::exit(1);
                    }
                }
            }
        }
        Err(error) => {
            eprintln!("failed to list sources: {error}");
            std::process::exit(1);
        }
    };
    let client = make_client(tmdb_base.as_deref());
    let pipeline = LibraryPipeline::new(
        Arc::clone(&db),
        LibraryOptions {
            scan: ScanOptions {
                min_video_bytes: 1,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    pipeline.set_tmdb(client);
    let fs = Arc::new(LocalFileSystem::new(&canonical));
    let report = match pipeline
        .run(source_id, fs, "", CancellationToken::new(), |_| {})
        .await
    {
        Ok(report) => report,
        Err(error) => {
            eprintln!("pipeline failed: {error}");
            std::process::exit(1);
        }
    };
    if let Some(path) = json_path.as_deref() {
        if let Err(error) =
            velox_library::write_file_report_json(&db, source_id, std::path::Path::new(path))
        {
            eprintln!("failed to write JSON report: {error}");
            std::process::exit(1);
        }
    }
    println!("Movies recognized: {}", report.movies_matched);
    println!("Shows recognized: {}", report.shows_matched);
    println!("Episodes linked: {}", report.episodes_linked);
    println!("Duration: {:.3}s", report.elapsed.as_secs_f64());
    println!("TMDB requests: {}", report.tmdb_requests);
    println!(
        "TMDB status: {}",
        match report.tmdb_status {
            TmdbStatus::Ok => "ok",
            TmdbStatus::Offline => "offline",
            TmdbStatus::NotConfigured => "not_configured",
            TmdbStatus::KeyRejected => "key_rejected",
        }
    );
    for media_type in [MediaType::Movie, MediaType::Show] {
        if let Ok(page) = db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(media_type),
                source_id: Some(source_id),
                ..Default::default()
            },
            limit: 1000,
            ..Default::default()
        }) {
            for item in page.items {
                println!(
                    "Recognized {}: {} ({})",
                    match media_type {
                        MediaType::Movie => "movie",
                        MediaType::Show => "show",
                    },
                    item.title,
                    item.year
                        .map(|year| year.to_string())
                        .unwrap_or_else(|| "-".into())
                );
            }
        }
    }
    let ignored = db
        .list_library_files_for_source(source_id)
        .map(|files| {
            files
                .into_iter()
                .filter(|file| file.match_state == velox_model::library::FileMatchState::Ignored)
                .map(|file| file.locator)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    println!("Ignored files: {}", ignored.len());
    for locator in ignored {
        println!("  ignored: {locator}");
    }
    let mut groups = db
        .list_review_groups(Some(source_id), true)
        .unwrap_or_default();
    groups.sort_by_key(|group| group.reason.as_str());
    println!("Review groups: {}", groups.len());
    for group in groups {
        println!(
            "  [{}] {} ({}) muted={} files={}",
            group.reason.as_str(),
            group.title,
            group
                .year
                .map(|year| year.to_string())
                .unwrap_or_else(|| "-".into()),
            group.muted,
            group.file_ids.len()
        );
        if let Some(known) = group.known_show_tmdb_id {
            println!("    known show TMDB id: {known}");
        }
        for candidate in group.candidates {
            println!(
                "    candidate {} #{} {} ({}) seasons={:?}",
                candidate.target.as_str(),
                candidate.tmdb_id,
                candidate.title,
                candidate
                    .year
                    .map(|year| year.to_string())
                    .unwrap_or_else(|| "-".into()),
                candidate.seasons
            );
        }
        for file_id in group.file_ids {
            println!("    file id: {file_id}");
        }
    }
}

mod player;
mod secrets;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::mpsc;
use url::Url;
use velox_core::{CoreConfig, CoreListener, PlayTarget, ScanPhase, ScanState, VeloxCore};
use velox_model::library::{
    FolderKind, LibraryQuery, MediaType, SearchQuery, SourceKind, TrackKind,
};
use velox_naming::{file_badges, parse_folder, parse_media_filename};
use velox_probe::{probe_media, MediaProbe, ProbeLimits};
use velox_protocol::{HttpClient, HttpConfig, HttpMediaSource, LocalFileSource, MediaSource};
use velox_session::StartAt;
use velox_sources::{Draft, FolderQuery, FolderSelection, PathLocalRoots, SourceStatusInfo};

use player::{run_playback, CliPlayRequest};
use secrets::FileSecretStore;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq, Eq)]
enum SourceAction {
    List,
    Add {
        kind: SourceKind,
        address: String,
        name: Option<String>,
        username: Option<String>,
        password: Option<String>,
        domain: Option<String>,
        trusted_certs: Vec<String>,
        folders: Vec<String>,
    },
    Remove {
        source_id: u64,
    },
    Check {
        source_id: u64,
    },
    Browse {
        source_id: u64,
        path: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum ScanTarget {
    SourceId(u64),
    LocalDir(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
enum PlaySelection {
    LocalFile(PathBuf),
    Movie(u64),
    Episode(u64),
    SourceFile { source_id: u64, path: String },
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    Parse {
        input: String,
        json: bool,
    },
    Probe {
        target: String,
        json: bool,
    },
    Scan {
        target: ScanTarget,
        db: Option<PathBuf>,
        cache: Option<PathBuf>,
        language: String,
        json: bool,
    },
    Library {
        db: Option<PathBuf>,
        cache: Option<PathBuf>,
        search: Option<String>,
        limit: usize,
        json: bool,
    },
    Sources {
        action: SourceAction,
        db: Option<PathBuf>,
        cache: Option<PathBuf>,
        json: bool,
    },
    Play {
        selection: PlaySelection,
        db: Option<PathBuf>,
        cache: Option<PathBuf>,
        start_at: StartAt,
        paused: bool,
    },
}

fn usage() -> &'static str {
    "\
Velox CLI — direct Rust client over velox-core, velox-session, and libmpv

USAGE:
  velox <COMMAND> [OPTIONS]

COMMANDS:
  parse <PATH_OR_NAME> [--json]
      Parse movie, episode, or anime metadata from a file name or path.

  probe <FILE_OR_URL> [--json]
      Read container, tracks, HDR format, and chapters from file headers.

  sources [list] [--db <PATH>] [--cache <DIR>] [--json]
  sources add <local|smb|webdav|jellyfin|emby> <ADDRESS>
      [--name <NAME>] [--user <USER>] [--pass <PASS>] [--domain <DOMAIN>]
      [--trust-cert <SHA256>] [--folder <PATH>]... [--db <PATH>] [--cache <DIR>] [--json]
  sources remove <SOURCE_ID> [--db <PATH>] [--cache <DIR>]
  sources check <SOURCE_ID> [--db <PATH>] [--cache <DIR>] [--json]
  sources browse <SOURCE_ID> [PATH] [--db <PATH>] [--cache <DIR>] [--json]
      Manage local, SMB, WebDAV, Jellyfin, and Emby sources. Credentials are
      stored in a private 0600 secrets.json file alongside the database.

  scan <SOURCE_ID | LOCAL_DIR> [--db <PATH>] [--cache <DIR>] [--lang <LANG>] [--json]
      Scan a saved source by ID, or add/reuse a local directory and scan it.

  library [--db <PATH>] [--cache <DIR>] [--search <QUERY>] [--limit <N>] [--json]
      List or search items stored in the Velox library database.

  play <LOCAL_FILE> [--beginning | --start-ms <MS>] [--paused] [--db <PATH>] [--cache <DIR>]
  play --movie <MOVIE_ID> [--beginning | --start-ms <MS>] [--paused] [--db <PATH>] [--cache <DIR>]
  play --episode <EPISODE_ID> [--beginning | --start-ms <MS>] [--paused] [--db <PATH>] [--cache <DIR>]
  play --source <SOURCE_ID> <PATH> [--beginning | --start-ms <MS>] [--paused] [--db <PATH>] [--cache <DIR>]
      Play through velox-core, LocalRangeProxy, PlayerSession, and libmpv with
      SQLite progress persistence and Jellyfin/Emby sync.

  help, --help, -h
      Show this help message.

  version, --version, -V
      Show version information."
}

fn parse_args<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut iter = args.into_iter().map(Into::into);
    let _program = iter.next();
    let Some(subcommand) = iter.next() else {
        return Ok(Command::Help);
    };
    let rest: Vec<String> = iter.collect();

    match subcommand.as_str() {
        "help" | "--help" | "-h" => Ok(Command::Help),
        "version" | "--version" | "-V" => Ok(Command::Version),
        "parse" => parse_cmd_parse(&rest),
        "probe" => parse_cmd_probe(&rest),
        "scan" => parse_cmd_scan(&rest),
        "library" => parse_cmd_library(&rest),
        "sources" => parse_cmd_sources(&rest),
        "play" => parse_cmd_play(&rest),
        other => Err(format!(
            "unknown command '{other}'. Run 'velox --help' for usage."
        )),
    }
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("missing value for '{flag}'"))
}

fn parse_source_kind(raw: &str) -> Result<SourceKind, String> {
    match raw.to_ascii_lowercase().as_str() {
        "local" => Ok(SourceKind::Local),
        "smb" => Ok(SourceKind::Smb),
        "webdav" => Ok(SourceKind::Webdav),
        "jellyfin" => Ok(SourceKind::Jellyfin),
        "emby" => Ok(SourceKind::Emby),
        other => Err(format!(
            "unknown source kind '{other}' (expected local, smb, webdav, jellyfin, or emby)"
        )),
    }
}

fn parse_cmd_parse(args: &[String]) -> Result<Command, String> {
    let mut input = None;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            s if s.starts_with('-') => return Err(format!("unknown option '{s}' for 'parse'")),
            s => {
                if input.is_some() {
                    return Err(format!("unexpected extra argument '{s}' for 'parse'"));
                }
                input = Some(s.to_string());
            }
        }
    }
    let input = input.ok_or_else(|| "missing <PATH_OR_NAME> for 'parse'".to_string())?;
    Ok(Command::Parse { input, json })
}

fn parse_cmd_probe(args: &[String]) -> Result<Command, String> {
    let mut target = None;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            s if s.starts_with('-') => return Err(format!("unknown option '{s}' for 'probe'")),
            s => {
                if target.is_some() {
                    return Err(format!("unexpected extra argument '{s}' for 'probe'"));
                }
                target = Some(s.to_string());
            }
        }
    }
    let target = target.ok_or_else(|| "missing <FILE_OR_URL> for 'probe'".to_string())?;
    Ok(Command::Probe { target, json })
}

fn parse_cmd_scan(args: &[String]) -> Result<Command, String> {
    let mut raw_target = None;
    let mut db = None;
    let mut cache = None;
    let mut language = String::from("en-US");
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            "--db" => db = Some(PathBuf::from(take_value(args, &mut i, "--db")?)),
            "--cache" => cache = Some(PathBuf::from(take_value(args, &mut i, "--cache")?)),
            "--lang" => language = take_value(args, &mut i, "--lang")?,
            s if s.starts_with('-') => return Err(format!("unknown option '{s}' for 'scan'")),
            s => {
                if raw_target.is_some() {
                    return Err(format!("unexpected extra argument '{s}' for 'scan'"));
                }
                raw_target = Some(s.to_string());
            }
        }
        i += 1;
    }
    let raw_target =
        raw_target.ok_or_else(|| "missing <SOURCE_ID | LOCAL_DIR> for 'scan'".to_string())?;
    let target = match raw_target.parse::<u64>() {
        Ok(id) if !Path::new(&raw_target).exists() => ScanTarget::SourceId(id),
        _ => ScanTarget::LocalDir(PathBuf::from(raw_target)),
    };
    Ok(Command::Scan {
        target,
        db,
        cache,
        language,
        json,
    })
}

fn parse_cmd_library(args: &[String]) -> Result<Command, String> {
    let mut db = None;
    let mut cache = None;
    let mut search = None;
    let mut limit = 50usize;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            "--db" => db = Some(PathBuf::from(take_value(args, &mut i, "--db")?)),
            "--cache" => cache = Some(PathBuf::from(take_value(args, &mut i, "--cache")?)),
            "--search" => search = Some(take_value(args, &mut i, "--search")?),
            "--limit" => {
                let value = take_value(args, &mut i, "--limit")?;
                limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid integer '{value}' for '--limit'"))?;
            }
            s => return Err(format!("unknown argument '{s}' for 'library'")),
        }
        i += 1;
    }
    Ok(Command::Library {
        db,
        cache,
        search,
        limit,
        json,
    })
}

fn parse_cmd_sources(args: &[String]) -> Result<Command, String> {
    let mut db = None;
    let mut cache = None;
    let mut json = false;
    let mut positional = Vec::new();
    let mut name = None;
    let mut username = None;
    let mut password = None;
    let mut domain = None;
    let mut trusted_certs = Vec::new();
    let mut folders = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(Command::Help),
            "--db" => db = Some(PathBuf::from(take_value(args, &mut i, "--db")?)),
            "--cache" => cache = Some(PathBuf::from(take_value(args, &mut i, "--cache")?)),
            "--name" => name = Some(take_value(args, &mut i, "--name")?),
            "--user" => username = Some(take_value(args, &mut i, "--user")?),
            "--pass" => password = Some(take_value(args, &mut i, "--pass")?),
            "--domain" => domain = Some(take_value(args, &mut i, "--domain")?),
            "--trust-cert" => trusted_certs.push(take_value(args, &mut i, "--trust-cert")?),
            "--folder" => folders.push(take_value(args, &mut i, "--folder")?),
            s if s.starts_with('-') => return Err(format!("unknown option '{s}' for 'sources'")),
            s => positional.push(s.to_string()),
        }
        i += 1;
    }

    let action = match positional.first().map(String::as_str) {
        None | Some("list") => SourceAction::List,
        Some("add") => {
            let kind_raw = positional
                .get(1)
                .ok_or_else(|| "missing <KIND> for 'sources add'".to_string())?;
            let address = positional
                .get(2)
                .cloned()
                .ok_or_else(|| "missing <ADDRESS> for 'sources add'".to_string())?;
            SourceAction::Add {
                kind: parse_source_kind(kind_raw)?,
                address,
                name,
                username,
                password,
                domain,
                trusted_certs,
                folders,
            }
        }
        Some("remove") => {
            let raw = positional
                .get(1)
                .ok_or_else(|| "missing <SOURCE_ID> for 'sources remove'".to_string())?;
            let source_id = raw
                .parse::<u64>()
                .map_err(|_| format!("invalid source ID '{raw}'"))?;
            SourceAction::Remove { source_id }
        }
        Some("check") => {
            let raw = positional
                .get(1)
                .ok_or_else(|| "missing <SOURCE_ID> for 'sources check'".to_string())?;
            let source_id = raw
                .parse::<u64>()
                .map_err(|_| format!("invalid source ID '{raw}'"))?;
            SourceAction::Check { source_id }
        }
        Some("browse") => {
            let raw = positional
                .get(1)
                .ok_or_else(|| "missing <SOURCE_ID> for 'sources browse'".to_string())?;
            let source_id = raw
                .parse::<u64>()
                .map_err(|_| format!("invalid source ID '{raw}'"))?;
            let path = positional.get(2).cloned().unwrap_or_default();
            SourceAction::Browse { source_id, path }
        }
        Some(other) => {
            return Err(format!(
            "unknown 'sources' subcommand '{other}' (expected list, add, remove, check, or browse)"
        ))
        }
    };

    Ok(Command::Sources {
        action,
        db,
        cache,
        json,
    })
}

fn parse_cmd_play(args: &[String]) -> Result<Command, String> {
    let mut selection: Option<PlaySelection> = None;
    let mut db = None;
    let mut cache = None;
    let mut start_at = StartAt::Resume;
    let mut paused = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--db" => db = Some(PathBuf::from(take_value(args, &mut i, "--db")?)),
            "--cache" => cache = Some(PathBuf::from(take_value(args, &mut i, "--cache")?)),
            "--beginning" => start_at = StartAt::Beginning,
            "--start-ms" => {
                let value = take_value(args, &mut i, "--start-ms")?;
                let ms = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid milliseconds '{value}' for '--start-ms'"))?;
                start_at = StartAt::Position(ms);
            }
            "--paused" => paused = true,
            "--movie" => {
                let value = take_value(args, &mut i, "--movie")?;
                let id = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid movie ID '{value}'"))?;
                selection = Some(PlaySelection::Movie(id));
            }
            "--episode" => {
                let value = take_value(args, &mut i, "--episode")?;
                let id = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid episode ID '{value}'"))?;
                selection = Some(PlaySelection::Episode(id));
            }
            "--source" => {
                let id_raw = take_value(args, &mut i, "--source")?;
                let source_id = id_raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid source ID '{id_raw}'"))?;
                let path = take_value(args, &mut i, "--source <ID> <PATH>")?;
                selection = Some(PlaySelection::SourceFile { source_id, path });
            }
            s if s.starts_with('-') => return Err(format!("unknown option '{s}' for 'play'")),
            s => {
                if selection.is_some() {
                    return Err(format!("unexpected extra argument '{s}' for 'play'"));
                }
                selection = Some(PlaySelection::LocalFile(PathBuf::from(s)));
            }
        }
        i += 1;
    }

    let selection = selection.ok_or_else(|| {
        "missing playback target (pass <LOCAL_FILE>, --movie <ID>, --episode <ID>, or --source <ID> <PATH>)"
            .to_string()
    })?;

    Ok(Command::Play {
        selection,
        db,
        cache,
        start_at,
        paused,
    })
}

fn default_data_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("velox");
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local/share/velox");
        }
    }
    env::temp_dir().join("velox-cli")
}

fn resolve_paths(db: Option<PathBuf>, cache: Option<PathBuf>) -> (PathBuf, PathBuf, PathBuf) {
    let base = default_data_dir();
    let db_path = db.unwrap_or_else(|| base.join("library.db"));
    let cache_dir = cache.unwrap_or_else(|| base.join("cache"));
    let secrets_path = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("secrets.json"))
        .unwrap_or_else(|| base.join("secrets.json"));
    (db_path, cache_dir, secrets_path)
}

#[derive(Serialize)]
struct ParseOutput {
    input: String,
    parsed: velox_naming::ParsedFilename,
    folder_context: Option<velox_naming::ParsedMedia>,
    badges: Vec<String>,
}

fn run_parse(input: &str, json: bool) -> Result<(), String> {
    let path = Path::new(input);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(input);
    let parsed = parse_media_filename(file_name);
    let folder_context = path
        .parent()
        .and_then(|parent| parent.to_str())
        .filter(|parent| !parent.is_empty())
        .and_then(|parent| {
            parse_folder(parent, &[file_name], FolderKind::Auto)
                .into_iter()
                .next()
        });
    let badges: Vec<String> = file_badges(file_name, None)
        .into_iter()
        .map(|badge| format!("{badge:?}"))
        .collect();

    if json {
        let output = ParseOutput {
            input: input.to_string(),
            parsed,
            folder_context,
            badges,
        };
        let encoded = serde_json::to_string_pretty(&output)
            .map_err(|err| format!("failed to serialize output: {err}"))?;
        println!("{encoded}");
        return Ok(());
    }

    println!("Input:      {input}");
    println!("Title:      {}", parsed.clean_title);
    println!("Kind:       {:?}", parsed.kind);
    if let Some(year) = parsed.year {
        println!("Year:       {year}");
    }
    if let Some(season) = parsed.season {
        println!("Season:     {season}");
    }
    if let Some(episode) = parsed.episode {
        match parsed.episode_end {
            Some(end) if end != episode => println!("Episodes:   {episode}-{end}"),
            _ => println!("Episode:    {episode}"),
        }
    }
    if !badges.is_empty() {
        println!("Badges:     {}", badges.join(", "));
    }
    if let Some(ctx) = folder_context {
        if let Some(title) = ctx.titles.first() {
            println!(
                "FolderCtx:  {} ({:?}, {:?})",
                title.text, ctx.kind, ctx.confidence
            );
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct ProbeOutput {
    target: String,
    container: String,
    partial: bool,
    bytes_read: u64,
    requests: u32,
    file: velox_model::library::FileProbe,
    chapters: Vec<ChapterOutput>,
}

#[derive(Serialize)]
struct ChapterOutput {
    start_ms: u64,
    title: Option<String>,
}

async fn run_probe(target: &str, json: bool) -> Result<(), String> {
    let probe = probe_target(target).await?;
    if json {
        let output = ProbeOutput {
            target: target.to_string(),
            container: format!("{:?}", probe.container),
            partial: probe.partial,
            bytes_read: probe.bytes_read,
            requests: probe.requests,
            file: probe.file,
            chapters: probe
                .chapters
                .into_iter()
                .map(|chapter| ChapterOutput {
                    start_ms: chapter.start_ms,
                    title: chapter.title,
                })
                .collect(),
        };
        let encoded = serde_json::to_string_pretty(&output)
            .map_err(|err| format!("failed to serialize probe result: {err}"))?;
        println!("{encoded}");
        return Ok(());
    }

    println!("Target:     {target}");
    println!("Container:  {:?}", probe.container);
    if let Some(duration_ms) = probe.file.duration_ms {
        println!("Duration:   {}", format_duration(duration_ms));
    }
    if let (Some(w), Some(h)) = (probe.file.width, probe.file.height) {
        println!("Resolution: {w}x{h}");
    }
    if let Some(codec) = &probe.file.video_codec {
        println!("Video:      {codec}");
    }
    if let Some(hdr) = probe.file.hdr_format {
        println!("HDR:        {hdr:?}");
    }
    if let Some(codec) = &probe.file.audio_codec {
        let channels = probe
            .file
            .audio_channels
            .map(|ch| format!(" ({ch} ch)"))
            .unwrap_or_default();
        println!("Audio:      {codec}{channels}");
    }
    println!(
        "Read:       {} bytes in {} request(s){}",
        probe.bytes_read,
        probe.requests,
        if probe.partial { " (partial)" } else { "" }
    );
    if !probe.file.tracks.is_empty() {
        println!("Tracks ({}):", probe.file.tracks.len());
        for track in &probe.file.tracks {
            let kind = match track.kind {
                TrackKind::Video => "video",
                TrackKind::Audio => "audio",
                TrackKind::Subtitle => "subtitle",
            };
            let codec = track.codec.as_deref().unwrap_or("-");
            let lang = track.language.as_deref().unwrap_or("-");
            let title = track
                .title
                .as_deref()
                .map(|t| format!(" \"{t}\""))
                .unwrap_or_default();
            println!(
                "  #{:<2} {:<8} codec={:<10} lang={:<5}{title}",
                track.stream_index, kind, codec, lang
            );
        }
    }
    if !probe.chapters.is_empty() {
        println!("Chapters ({}):", probe.chapters.len());
        for chapter in &probe.chapters {
            let title = chapter.title.as_deref().unwrap_or("(untitled)");
            println!("  {}  {title}", format_duration(chapter.start_ms));
        }
    }
    Ok(())
}

async fn probe_target(target: &str) -> Result<MediaProbe, String> {
    let limits = ProbeLimits::default();
    if target.starts_with("http://") || target.starts_with("https://") {
        let url = Url::parse(target).map_err(|err| format!("invalid URL '{target}': {err}"))?;
        let client = HttpClient::new_for_url(HttpConfig::default(), target)
            .map_err(|err| format!("failed to build HTTP client: {err}"))?;
        let source = HttpMediaSource::open(client, url)
            .await
            .map_err(|err| format!("failed to open HTTP media source: {err}"))?;
        let file_name = Path::new(target)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(target);
        probe_media(&source as &dyn MediaSource, file_name, &limits)
            .await
            .map_err(|err| format!("probe failed: {err}"))
    } else {
        let source = LocalFileSource::open(target)
            .await
            .map_err(|err| format!("failed to open '{target}': {err}"))?;
        let file_name = Path::new(target)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(target);
        probe_media(&source as &dyn MediaSource, file_name, &limits)
            .await
            .map_err(|err| format!("probe failed: {err}"))
    }
}

fn format_duration(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

struct CliListener {
    scan_tx: Option<mpsc::UnboundedSender<ScanState>>,
}

impl CoreListener for CliListener {
    fn on_library_changed(&self, _revision: u64) {}

    fn on_source_changed(&self, _status: SourceStatusInfo) {}

    fn on_scan_changed(&self, state: ScanState) {
        if let Some(tx) = &self.scan_tx {
            let _ = tx.send(state);
        }
    }
}

async fn open_core(
    db: Option<PathBuf>,
    cache: Option<PathBuf>,
    language: String,
    scan_tx: Option<mpsc::UnboundedSender<ScanState>>,
) -> Result<(Arc<VeloxCore>, PathBuf, PathBuf), String> {
    let (db_path, cache_dir, secrets_path) = resolve_paths(db, cache);
    let config = CoreConfig {
        database_path: db_path.to_string_lossy().into_owned(),
        cache_dir: cache_dir.to_string_lossy().into_owned(),
        language,
        library_from_names: true,
    };
    let core = VeloxCore::open(
        config,
        FileSecretStore::new(secrets_path),
        Arc::new(PathLocalRoots),
        Box::new(CliListener { scan_tx }),
    )
    .await
    .map_err(|err| format!("failed to open velox core: {err}"))?;
    Ok((core, db_path, cache_dir))
}

#[derive(Serialize)]
struct ScanOutput {
    database: String,
    source_id: u64,
    status: String,
    added: Option<u64>,
    unmatched: Option<u64>,
    metadata: Option<String>,
}

async fn run_scan(
    target: ScanTarget,
    db: Option<PathBuf>,
    cache: Option<PathBuf>,
    language: String,
    json: bool,
) -> Result<(), String> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (core, db_path, _cache_dir) = open_core(db, cache, language, Some(tx)).await?;

    let sources = core.sources();
    let source_id = match target {
        ScanTarget::SourceId(id) => {
            core.start_scan(id, None)
                .map_err(|err| format!("failed to start scan for source #{id}: {err}"))?;
            id
        }
        ScanTarget::LocalDir(dir) => {
            let canonical = std::fs::canonicalize(&dir)
                .map_err(|err| format!("cannot access '{}': {err}", dir.display()))?;
            if !canonical.is_dir() {
                core.shutdown();
                return Err(format!("'{}' is not a directory", canonical.display()));
            }
            let dir_str = canonical.to_string_lossy().into_owned();
            let existing = sources
                .list()
                .await
                .map_err(|err| format!("failed to list sources: {err}"))?;
            if let Some(found) = existing.into_iter().find(|source| {
                source.kind == SourceKind::Local && source.display_address == dir_str
            }) {
                core.start_scan(found.id, None)
                    .map_err(|err| format!("failed to start scan: {err}"))?;
                found.id
            } else {
                let name = canonical
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Local")
                    .to_string();
                let attempt = sources.start_connect(Draft::new(SourceKind::Local, &dir_str));
                let draft = attempt
                    .result()
                    .await
                    .map_err(|err| format!("failed to connect local folder '{dir_str}': {err}"))?;
                let selections = vec![FolderSelection {
                    path: String::new(),
                    kind: FolderKind::Auto,
                }];
                let saved = draft
                    .save(name, false, selections)
                    .await
                    .map_err(|err| format!("failed to save local source: {err}"))?;
                saved.id
            }
        }
    };

    let final_phase = loop {
        let Some(state) = rx.recv().await else {
            core.shutdown();
            return Err("scan event channel closed unexpectedly".to_string());
        };
        if state.source_id != source_id {
            continue;
        }
        if !json {
            match &state.phase {
                ScanPhase::Listing => eprintln!("Listing files for source #{source_id}..."),
                ScanPhase::Identifying {
                    recognized,
                    files_done,
                    files_total,
                    ..
                } => eprintln!(
                    "Scanning... {files_done}/{files_total} files ({recognized} recognized)"
                ),
                _ => {}
            }
        }
        if state.phase.is_final() {
            break state.phase;
        }
    };

    core.shutdown();

    match final_phase {
        ScanPhase::Completed {
            added,
            unmatched,
            metadata,
        } => {
            if json {
                let output = ScanOutput {
                    database: db_path.to_string_lossy().into_owned(),
                    source_id,
                    status: "completed".to_string(),
                    added: Some(added),
                    unmatched: Some(unmatched),
                    metadata: Some(format!("{metadata:?}")),
                };
                let encoded = serde_json::to_string_pretty(&output)
                    .map_err(|err| format!("failed to serialize scan result: {err}"))?;
                println!("{encoded}");
            } else {
                println!(
                    "Scan complete (source #{source_id}): added={added}, unmatched={unmatched}, metadata={metadata:?}"
                );
                println!("Database: {}", db_path.display());
            }
            Ok(())
        }
        ScanPhase::Failed { reason } => Err(format!("scan failed: {reason:?}")),
        ScanPhase::Cancelled => Err("scan cancelled".to_string()),
        _ => unreachable!(),
    }
}

async fn run_library(
    db: Option<PathBuf>,
    cache: Option<PathBuf>,
    search: Option<String>,
    limit: usize,
    json: bool,
) -> Result<(), String> {
    let (core, _db_path, _cache_dir) = open_core(db, cache, "en-US".to_string(), None).await?;
    let database = Arc::clone(core.db());

    let result = if let Some(query_text) = search {
        let search_result = tokio::task::spawn_blocking(move || {
            let ticket = database.begin_search();
            let query = SearchQuery {
                text: query_text,
                scope: None,
                limit,
            };
            database.search(ticket, &query)
        })
        .await
        .map_err(|err| format!("search task failed: {err}"))?
        .map_err(|err| format!("search query failed: {err}"))?;

        if json {
            let encoded = serde_json::to_string_pretty(&search_result)
                .map_err(|err| format!("failed to serialize search results: {err}"))?;
            println!("{encoded}");
        } else if search_result.media.items.is_empty() && search_result.episodes.items.is_empty() {
            println!("No matching items.");
        } else {
            for item in &search_result.media.items {
                let kind = match item.media_type {
                    MediaType::Movie => "movie",
                    MediaType::Show => "show ",
                };
                let year = item.year.map(|y| format!(" ({y})")).unwrap_or_default();
                println!("#{:<4} [{kind}] {}{year}", item.id, item.title);
            }
        }
        Ok(())
    } else {
        let page = tokio::task::spawn_blocking(move || {
            let query = LibraryQuery {
                limit,
                ..LibraryQuery::default()
            };
            database.get_library_page(&query)
        })
        .await
        .map_err(|err| format!("library query task failed: {err}"))?
        .map_err(|err| format!("library query failed: {err}"))?;

        if json {
            let encoded = serde_json::to_string_pretty(&page)
                .map_err(|err| format!("failed to serialize library page: {err}"))?;
            println!("{encoded}");
        } else if page.items.is_empty() {
            println!("Library is empty.");
        } else {
            println!("Library ({} total):", page.total);
            for item in &page.items {
                let kind = match item.media_type {
                    MediaType::Movie => "movie",
                    MediaType::Show => "show ",
                };
                let year = item.year.map(|y| format!(" ({y})")).unwrap_or_default();
                let watched = if item.watched { " [watched]" } else { "" };
                println!("#{:<4} [{kind}] {}{year}{watched}", item.id, item.title);
            }
        }
        Ok(())
    };

    core.shutdown();
    result
}

#[derive(Serialize)]
struct SourceOutput {
    id: u64,
    kind: String,
    name: String,
    address: String,
    state: String,
    library_item_count: u64,
}

#[derive(Serialize)]
struct BrowseEntryOutput {
    name: String,
    path: String,
    is_dir: bool,
    size: Option<u64>,
}

async fn run_sources(
    action: SourceAction,
    db: Option<PathBuf>,
    cache: Option<PathBuf>,
    json: bool,
) -> Result<(), String> {
    let (core, _db_path, _cache_dir) = open_core(db, cache, "en-US".to_string(), None).await?;
    let sources = core.sources();

    let result = match action {
        SourceAction::List => {
            let list = sources
                .list()
                .await
                .map_err(|err| format!("failed to list sources: {err}"))?;
            if json {
                let output: Vec<SourceOutput> = list
                    .into_iter()
                    .map(|s| SourceOutput {
                        id: s.id,
                        kind: format!("{:?}", s.kind),
                        name: s.name,
                        address: s.display_address,
                        state: format!("{:?}", s.state),
                        library_item_count: s.library_item_count,
                    })
                    .collect();
                let encoded = serde_json::to_string_pretty(&output)
                    .map_err(|err| format!("failed to serialize sources: {err}"))?;
                println!("{encoded}");
            } else if list.is_empty() {
                println!("No saved sources.");
            } else {
                for source in list {
                    println!(
                        "#{:<3} [{:?}] {} — {} ({:?}, {} items)",
                        source.id,
                        source.kind,
                        source.name,
                        source.display_address,
                        source.state,
                        source.library_item_count
                    );
                }
            }
            Ok(())
        }
        SourceAction::Add {
            kind,
            address,
            name,
            username,
            password,
            domain,
            trusted_certs,
            folders,
        } => {
            let resolved_address = if kind == SourceKind::Local {
                std::fs::canonicalize(&address)
                    .map_err(|err| format!("cannot access '{address}': {err}"))?
                    .to_string_lossy()
                    .into_owned()
            } else {
                address
            };
            let mut draft = Draft::new(kind, &resolved_address);
            if let Some(u) = username {
                draft = draft.with_username(u);
            }
            if let Some(p) = password {
                draft = draft.with_password(p);
            }
            if let Some(d) = domain {
                draft = draft.with_domain(d);
            }
            for fp in trusted_certs {
                draft = draft.with_trusted_fingerprint(fp);
            }
            let attempt = sources.start_connect(draft);
            let conn = attempt.result().await.map_err(|err| {
                if let Some(problem) = attempt.server_failure() {
                    format!("connection failed ({err}): {problem:?}")
                } else {
                    format!("connection failed: {err}")
                }
            })?;
            let info = conn.info();
            let display_name = name
                .or(info.suggested_name)
                .unwrap_or_else(|| format!("{kind:?}"));
            let selections: Vec<FolderSelection> = if folders.is_empty() {
                vec![FolderSelection {
                    path: String::new(),
                    kind: FolderKind::Auto,
                }]
            } else {
                folders
                    .into_iter()
                    .map(|path| FolderSelection {
                        path,
                        kind: FolderKind::Auto,
                    })
                    .collect()
            };
            let saved = conn
                .save(display_name, false, selections)
                .await
                .map_err(|err| format!("failed to save source: {err}"))?;
            if json {
                let output = SourceOutput {
                    id: saved.id,
                    kind: format!("{:?}", saved.kind),
                    name: saved.name,
                    address: saved.display_address,
                    state: format!("{:?}", saved.state),
                    library_item_count: saved.library_item_count,
                };
                let encoded = serde_json::to_string_pretty(&output)
                    .map_err(|err| format!("failed to serialize saved source: {err}"))?;
                println!("{encoded}");
            } else {
                println!(
                    "Saved source #{} [{:?}] {} — {}",
                    saved.id, saved.kind, saved.name, saved.display_address
                );
            }
            Ok(())
        }
        SourceAction::Remove { source_id } => {
            sources
                .remove(source_id)
                .await
                .map_err(|err| format!("failed to remove source #{source_id}: {err}"))?;
            println!("Removed source #{source_id}.");
            Ok(())
        }
        SourceAction::Check { source_id } => {
            let status = sources
                .check(source_id, None)
                .await
                .map_err(|err| format!("failed to check source #{source_id}: {err}"))?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "source_id": status.source_id,
                        "state": format!("{:?}", status.state),
                    })
                );
            } else {
                println!("Source #{}: {:?}", status.source_id, status.state);
            }
            Ok(())
        }
        SourceAction::Browse { source_id, path } => {
            let cursor = sources.open_folder(source_id, path, FolderQuery::default());
            let mut latest = None;
            while let Some(snapshot) = cursor
                .next()
                .await
                .map_err(|err| format!("failed to browse source #{source_id}: {err}"))?
            {
                let complete = snapshot.complete;
                latest = Some(snapshot);
                if complete {
                    break;
                }
            }
            let entries = latest.map(|s| s.entries).unwrap_or_default();
            if json {
                let output: Vec<BrowseEntryOutput> = entries
                    .into_iter()
                    .map(|entry| BrowseEntryOutput {
                        name: entry.name,
                        path: entry.path,
                        is_dir: entry.is_folder,
                        size: entry.size_bytes,
                    })
                    .collect();
                let encoded = serde_json::to_string_pretty(&output)
                    .map_err(|err| format!("failed to serialize folder entries: {err}"))?;
                println!("{encoded}");
            } else if entries.is_empty() {
                println!("Folder is empty.");
            } else {
                for entry in entries {
                    let marker = if entry.is_folder { "/" } else { "" };
                    let size = entry
                        .size_bytes
                        .map(|bytes| format!(" ({bytes} bytes)"))
                        .unwrap_or_default();
                    println!("{}{marker}{size}", entry.name);
                }
            }
            Ok(())
        }
    };

    core.shutdown();
    result
}

async fn run_play_command(
    selection: PlaySelection,
    db: Option<PathBuf>,
    cache: Option<PathBuf>,
    start_at: StartAt,
    paused: bool,
) -> Result<(), String> {
    let (core, _db_path, cache_dir) = open_core(db, cache, "en-US".to_string(), None).await?;
    let request = match selection {
        PlaySelection::LocalFile(path) => CliPlayRequest::LocalFile(path),
        PlaySelection::Movie(movie_id) => CliPlayRequest::Target(PlayTarget::Movie {
            movie_id,
            file_id: None,
        }),
        PlaySelection::Episode(episode_id) => CliPlayRequest::Target(PlayTarget::Episode {
            episode_id,
            file_id: None,
        }),
        PlaySelection::SourceFile { source_id, path } => CliPlayRequest::Target(PlayTarget::File {
            source_id,
            path,
            file_id: None,
        }),
    };
    let result = run_playback(Arc::clone(&core), cache_dir, request, start_at, paused).await;
    core.shutdown();
    result
}

#[tokio::main]
async fn main() -> ExitCode {
    let command = match parse_args(env::args()) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    let result = match command {
        Command::Help => {
            println!("{}", usage());
            Ok(())
        }
        Command::Version => {
            println!("velox {VERSION}");
            Ok(())
        }
        Command::Parse { input, json } => run_parse(&input, json),
        Command::Probe { target, json } => run_probe(&target, json).await,
        Command::Scan {
            target,
            db,
            cache,
            language,
            json,
        } => run_scan(target, db, cache, language, json).await,
        Command::Library {
            db,
            cache,
            search,
            limit,
            json,
        } => run_library(db, cache, search, limit, json).await,
        Command::Sources {
            action,
            db,
            cache,
            json,
        } => run_sources(action, db, cache, json).await,
        Command::Play {
            selection,
            db,
            cache,
            start_at,
            paused,
        } => run_play_command(selection, db, cache, start_at, paused).await,
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let dir =
            env::temp_dir().join(format!("velox-cli-{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parses_subcommands_and_flags() {
        assert_eq!(parse_args(["velox"]).unwrap(), Command::Help);
        assert_eq!(
            parse_args(["velox", "--version"]).unwrap(),
            Command::Version
        );
        assert_eq!(
            parse_args(["velox", "parse", "Movie.2024.mkv", "--json"]).unwrap(),
            Command::Parse {
                input: "Movie.2024.mkv".into(),
                json: true,
            }
        );
        assert_eq!(
            parse_args([
                "velox",
                "sources",
                "add",
                "smb",
                "smb://nas.local/media",
                "--user",
                "alice",
                "--pass",
                "secret",
                "--folder",
                "Movies"
            ])
            .unwrap(),
            Command::Sources {
                action: SourceAction::Add {
                    kind: SourceKind::Smb,
                    address: "smb://nas.local/media".into(),
                    name: None,
                    username: Some("alice".into()),
                    password: Some("secret".into()),
                    domain: None,
                    trusted_certs: Vec::new(),
                    folders: vec!["Movies".into()],
                },
                db: None,
                cache: None,
                json: false,
            }
        );
        assert_eq!(
            parse_args(["velox", "play", "--movie", "42", "--beginning"]).unwrap(),
            Command::Play {
                selection: PlaySelection::Movie(42),
                db: None,
                cache: None,
                start_at: StartAt::Beginning,
                paused: false,
            }
        );
        assert_eq!(
            parse_args([
                "velox",
                "play",
                "--source",
                "3",
                "Movies/Dune.mkv",
                "--paused"
            ])
            .unwrap(),
            Command::Play {
                selection: PlaySelection::SourceFile {
                    source_id: 3,
                    path: "Movies/Dune.mkv".into(),
                },
                db: None,
                cache: None,
                start_at: StartAt::Resume,
                paused: true,
            }
        );
        assert!(parse_args(["velox", "unknown"]).is_err());
        assert!(parse_args(["velox", "parse"]).is_err());
        assert!(parse_args(["velox", "play"]).is_err());
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(65_000), "01:05");
        assert_eq!(format_duration(3_661_000), "01:01:01");
    }

    #[tokio::test]
    async fn scan_browse_and_query_local_folder_end_to_end() {
        let root = unique_temp_dir("scan");
        let media_dir = root.join("media");
        std::fs::create_dir_all(&media_dir).unwrap();
        let video = std::fs::File::create(media_dir.join("Dune.Part.Two.2024.2160p.mkv")).unwrap();
        video.set_len(2 * 1024 * 1024).unwrap();

        let db_path = root.join("library.db");
        let cache_dir = root.join("cache");

        run_scan(
            ScanTarget::LocalDir(media_dir.clone()),
            Some(db_path.clone()),
            Some(cache_dir.clone()),
            "en-US".to_string(),
            true,
        )
        .await
        .expect("scan should succeed");

        // Re-scan by numeric source ID as well.
        run_scan(
            ScanTarget::SourceId(1),
            Some(db_path.clone()),
            Some(cache_dir.clone()),
            "en-US".to_string(),
            true,
        )
        .await
        .expect("rescan by source_id should succeed");

        let (core, _, _) = open_core(Some(db_path), Some(cache_dir), "en-US".to_string(), None)
            .await
            .expect("open core");
        let sources = core.sources().list().await.expect("list sources");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].kind, SourceKind::Local);

        let db = Arc::clone(core.db());
        let page =
            tokio::task::spawn_blocking(move || db.get_library_page(&LibraryQuery::default()))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(page.total, 1);
        assert!(page.items[0].title.contains("Dune"));

        core.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}

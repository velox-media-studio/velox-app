use crate::films::split_own_films;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_metadata::naming::ExternalIds;
use velox_metadata::{
    base_file_stem, is_dvd_stem, normalize_title, parse_folder, parse_nfo_documents, Confidence,
    NfoMetadata, NfoRootKind, Numbering, ParsedKind, ParsedMedia, TitleOrigin,
};
use velox_model::library::{
    AttachmentKind, FileLinkInfo, FileMatchState, FolderKind, LibraryFile, LibraryFolderRule,
    ReviewTarget,
};
use velox_protocol::FileSystem;
use velox_storage::{StorageError, VeloxDatabase};

pub(crate) const MAX_NFO_READ_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct GroupFile {
    pub file: LibraryFile,
    pub parsed: ParsedMedia,
    pub is_pending: bool,
    pub nfo: Option<NfoMetadata>,
    pub links: Option<FileLinkInfo>,
    /// The user set this file's folder to hold shows.
    pub show_rule: bool,
    /// The file has its own NFO that was not read in this pass.
    pub unread_own_nfo: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MatchGroup {
    pub source_id: u64,
    pub folder: String,
    pub show_root: Option<String>,
    pub target: ReviewTarget,
    pub title: String,
    pub display_title: String,
    pub year: Option<u16>,
    pub ids: ExternalIds,
    pub parsed_ids: ExternalIds,
    pub nfo_ids: ExternalIds,
    pub id_conflict: Option<(u64, u64)>,
    pub query_key: String,
    pub confidence: Confidence,
    pub files: Vec<GroupFile>,
    pub nfo: Option<NfoMetadata>,
    pub episode_nfos: HashMap<u64, Vec<NfoMetadata>>,
    pub season_nfos: HashMap<String, NfoMetadata>,
    pub mixed_folder: bool,
    /// The folder holds one video besides extras, or only one DVD's files.
    pub sole_feature: bool,
    pub parsed_seasons: Vec<u32>,
    pub season_max_episodes: Vec<(u32, u32)>,
    pub max_running_number: Option<u32>,
    pub query_titles: Vec<String>,
    /// Files whose movie also holds files that left for another group.
    pub separated: Vec<u64>,
}

impl MatchGroup {
    pub(crate) fn pending_ids(&self) -> Vec<u64> {
        self.files
            .iter()
            .filter(|item| item.is_pending)
            .map(|item| item.file.id)
            .collect()
    }

    pub(crate) fn has_external_ids(&self) -> bool {
        self.ids.tmdb.is_some()
            || self
                .ids
                .imdb
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            || self.ids.tvdb.is_some()
    }
}

struct FolderEntry {
    file: LibraryFile,
    parsed: ParsedMedia,
    is_pending: bool,
}

struct FolderData {
    folder: String,
    kind: FolderKind,
    mixed: bool,
    sole_feature: bool,
    entries: Vec<FolderEntry>,
}

fn effective_rule(rules: &[LibraryFolderRule], folder: &str) -> LibraryFolderRule {
    let mut best: Option<&LibraryFolderRule> = None;
    for rule in rules {
        let matches = if rule.path.is_empty() {
            true
        } else {
            folder == rule.path
                || folder
                    .strip_prefix(&rule.path)
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        if matches && best.is_none_or(|current| rule.path.len() > current.path.len()) {
            best = Some(rule);
        }
    }
    best.cloned().unwrap_or(LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    })
}

pub(crate) fn file_name_of(locator: &str) -> &str {
    locator.rsplit('/').next().unwrap_or(locator)
}

pub(crate) fn join_path(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}

fn ancestor_folder(folder: &str, levels_up: usize) -> String {
    if levels_up == 0 || folder.is_empty() {
        return folder.to_string();
    }
    let mut parts: Vec<&str> = folder.split('/').collect();
    for _ in 0..levels_up {
        if parts.is_empty() {
            break;
        }
        parts.pop();
    }
    parts.join("/")
}

fn looks_like_file_stem(candidate: &str, file_names: &[String]) -> bool {
    let normalized = normalize_title(candidate);
    if normalized.is_empty() {
        return false;
    }
    file_names.iter().any(|name| {
        normalize_title(filename_stem(name)) == normalized || normalize_title(name) == normalized
    })
}

fn clean_query_title(
    candidate: &str,
    file_names: &[String],
    source_address: &str,
) -> Option<String> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sanitized: String = trimmed
        .chars()
        .map(|ch| if ch == '/' || ch == '\\' { ' ' } else { ch })
        .collect();
    let trimmed = sanitized.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.contains("://") || trimmed.contains('\0') {
        return None;
    }
    if trimmed.eq_ignore_ascii_case(source_address) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    for name in file_names {
        if trimmed == *name || lower == name.to_ascii_lowercase() {
            return None;
        }
    }
    const VIDEO_EXTS: &[&str] = &[
        ".mkv", ".mp4", ".avi", ".mov", ".m4v", ".webm", ".ts", ".m2ts", ".mts", ".wmv", ".flv",
        ".mpg", ".mpeg", ".vob",
    ];
    if VIDEO_EXTS.iter().any(|ext| lower.ends_with(ext)) {
        return None;
    }
    Some(trimmed)
}

pub(crate) fn confidence_rank(confidence: Confidence) -> u8 {
    match confidence {
        Confidence::High => 3,
        Confidence::Medium => 2,
        Confidence::Low => 1,
    }
}

pub(crate) fn filename_stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(index) if index > 0 => &name[..index],
        _ => name,
    }
}

fn show_root_for(folder: &str, parsed: &ParsedMedia) -> String {
    if parsed
        .titles
        .first()
        .is_some_and(|title| title.origin == TitleOrigin::File)
    {
        return folder.to_string();
    }
    for title in &parsed.titles {
        if let TitleOrigin::Folder(depth) = title.origin {
            return ancestor_folder(folder, depth.saturating_sub(1));
        }
    }
    folder.to_string()
}

/// Returns the folder above BDMV/VIDEO_TS for disc structures, otherwise the
/// folder itself.
pub(crate) fn display_folder_for(folder: &str, parsed: &ParsedMedia) -> String {
    if !matches!(parsed.kind, ParsedKind::Disc)
        && !folder
            .split('/')
            .any(|part| matches!(part, "BDMV" | "VIDEO_TS"))
    {
        return folder.to_string();
    }
    let parts: Vec<&str> = folder.split('/').collect();
    if let Some(index) = parts
        .iter()
        .position(|part| matches!(*part, "BDMV" | "VIDEO_TS"))
    {
        return parts[..index].join("/");
    }
    folder.to_string()
}

pub(crate) fn primary_title(parsed: &ParsedMedia) -> String {
    parsed
        .titles
        .first()
        .map(|title| title.text.clone())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| parsed.display_name.clone())
}

fn kind_for(parsed: &ParsedMedia, rule: FolderKind) -> Option<ReviewTarget> {
    match rule {
        FolderKind::Movie => Some(ReviewTarget::Movie),
        FolderKind::Show => Some(ReviewTarget::Show),
        FolderKind::Auto => match parsed.kind {
            ParsedKind::Movie | ParsedKind::Disc => Some(ReviewTarget::Movie),
            ParsedKind::Episode => Some(ReviewTarget::Show),
            ParsedKind::Extra(_) => None,
            ParsedKind::Unknown => Some(ReviewTarget::Unknown),
        },
    }
}

fn merge_ids(target: &mut ExternalIds, source: &ExternalIds) {
    if target.tmdb.is_none() {
        target.tmdb = source.tmdb;
    }
    if target
        .imdb
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        target.imdb = source.imdb.clone();
    }
    if target.tvdb.is_none() {
        target.tvdb = source.tvdb;
    }
}

fn years_compatible(left: Option<u16>, right: Option<u16>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

async fn load_attachments(
    db: &Arc<VeloxDatabase>,
    source_id: u64,
    folder: &str,
) -> Vec<velox_model::library::FolderAttachment> {
    let db = Arc::clone(db);
    let folder = folder.to_string();
    tokio::task::spawn_blocking(move || db.get_folder_attachments(source_id, &folder))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

async fn read_nfo_documents(
    fs: &Arc<dyn FileSystem>,
    folder: &str,
    name: &str,
    cancel: &CancellationToken,
) -> Option<Vec<NfoMetadata>> {
    let path = join_path(folder, name);
    let bytes = tokio::select! {
        _ = cancel.cancelled() => return None,
        result = fs.read_small(&path, MAX_NFO_READ_BYTES) => match result {
            Ok(bytes) => bytes,
            Err(_) => return None,
        },
    };
    let docs = parse_nfo_documents(&String::from_utf8_lossy(&bytes)).ok()?;
    (!docs.is_empty()).then_some(docs)
}

fn numbering_usable(parsed: &ParsedMedia) -> bool {
    !matches!(
        parsed.numbering,
        Numbering::None | Numbering::Special { number: None, .. }
    )
}

fn nfo_episode_numbering(nfos: &[NfoMetadata], filename: &Numbering) -> Option<Numbering> {
    let mut entries: Vec<(u32, u32)> = Vec::new();
    for nfo in nfos {
        let Some(episode) = nfo.episode else {
            continue;
        };
        let season = nfo.season.or(match filename {
            Numbering::Season { season, .. } => Some(*season),
            Numbering::Date {
                season: Some(season),
                ..
            }
            | Numbering::MonthDay {
                season: Some(season),
                ..
            } => Some(*season),
            _ => None,
        });
        let Some(season) = season else {
            continue;
        };
        if !entries.contains(&(season, episode)) {
            entries.push((season, episode));
        }
    }
    if entries.is_empty() {
        return None;
    }
    let season = entries[0].0;
    let mut nfo_episodes: Vec<u32> = entries
        .iter()
        .filter(|(value, _)| *value == season)
        .map(|(_, episode)| *episode)
        .collect();
    nfo_episodes.sort_unstable();
    nfo_episodes.dedup();
    match filename {
        Numbering::Season {
            season: file_season,
            episodes,
            ..
        } if episodes.len() > 1
            && *file_season == season
            && nfo_episodes
                .iter()
                .all(|episode| episodes.contains(episode)) =>
        {
            let mut all = episodes.clone();
            for episode in nfo_episodes {
                if !all.contains(&episode) {
                    all.push(episode);
                }
            }
            all.sort_unstable();
            Some(Numbering::Season {
                season,
                episodes: all,
                explicit_season: true,
            })
        }
        _ => Some(Numbering::Season {
            season,
            episodes: nfo_episodes,
            explicit_season: true,
        }),
    }
}

pub(crate) fn resolve_numbering(item: &GroupFile, nfos: &[NfoMetadata]) -> Option<Numbering> {
    if !nfos.is_empty() {
        if let Some(numbering) = nfo_episode_numbering(nfos, &item.parsed.numbering) {
            return Some(numbering);
        }
    }
    Some(item.parsed.numbering.clone())
}

pub(crate) fn nfo_for_episode(nfos: &[NfoMetadata], episode: u32) -> Option<&NfoMetadata> {
    nfos.iter().find(|nfo| {
        nfo.episode == Some(episode)
            || (nfo.episode.is_none() && nfo.kind == Some(NfoRootKind::Episode))
    })
}

fn trailing_number(stem: &str) -> Option<(&str, &str)> {
    let head = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &stem[head.len()..];
    let base = head.trim_end_matches([' ', '.', '_', '-']);
    let separated = base.len() < head.len();
    ((1..=4).contains(&number.len()) && separated && !base.is_empty()).then_some((base, number))
}

/// Whether a folder is the own folder of the film called `base`.
fn is_film_folder(folder: &str, base: &str) -> bool {
    let name = file_name_of(folder);
    let without_year = name
        .trim_end_matches([')', ']', '）', ' '])
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches(['(', '[', '（', ' ', '.', '_', '-']);
    normalize_title(name) == base || normalize_title(without_year) == base
}

/// In a film folder, `Name 1`, `Name 2`, ... are different films unless the
/// names mark them as parts, the folder belongs to that one film, or the folder
/// has a `movie.nfo`. Each keeps its number in the title.
async fn keep_film_numbers(
    db: &Arc<VeloxDatabase>,
    source_id: u64,
    folder: &str,
    names: &[String],
    parsed: &mut [ParsedMedia],
) {
    let mut series: HashMap<String, Vec<(usize, String)>> = HashMap::new();
    for (index, (name, item)) in names.iter().zip(parsed.iter()).enumerate() {
        if item.part.is_some() || item.kind != ParsedKind::Movie {
            continue;
        }
        let stem = base_file_stem(name, false);
        let Some((base, number)) = trailing_number(&stem) else {
            continue;
        };
        let key = normalize_title(base);
        let number_is_year = item.year.is_some_and(|year| number == year.to_string());
        if key.is_empty() || number_is_year || normalize_title(&primary_title(item)) != key {
            continue;
        }
        series.entry(key).or_default().push((index, number.into()));
    }
    series.retain(|key, members| {
        members.iter().any(|(_, number)| *number != members[0].1) && !is_film_folder(folder, key)
    });
    if series.is_empty()
        || load_attachments(db, source_id, folder)
            .await
            .iter()
            .any(|item| item.name.eq_ignore_ascii_case("movie.nfo"))
    {
        return;
    }
    for (index, number) in series.into_values().flatten() {
        let item = &mut parsed[index];
        let text = format!("{} {number}", primary_title(item));
        if let Some(mut title) = item.titles.first().cloned() {
            title.text = text.clone();
            title.origin = TitleOrigin::File;
            item.titles = vec![title];
        }
        item.display_name = text;
    }
}

async fn load_folder_data(
    db: &Arc<VeloxDatabase>,
    source_id: u64,
    folder: &str,
    rules: &[LibraryFolderRule],
    pending_ids: &HashSet<u64>,
) -> Result<FolderData, StorageError> {
    let db_clone = Arc::clone(db);
    let folder_owned = folder.to_string();
    let files = tokio::task::spawn_blocking(move || {
        db_clone.list_library_files_in_folder(source_id, &folder_owned)
    })
    .await
    .map_err(|_| StorageError::InvalidState("folder load task failed".into()))??;
    let kind = effective_rule(rules, folder).kind;
    let names: Vec<String> = files
        .iter()
        .map(|file| file_name_of(&file.locator).to_string())
        .collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let parsed = parse_folder(folder, &name_refs, kind);
    let mut parsed = parsed;
    if kind == FolderKind::Movie {
        keep_film_numbers(db, source_id, folder, &names, &mut parsed).await;
    }
    let entries: Vec<FolderEntry> = files
        .into_iter()
        .zip(parsed)
        .map(|(file, parsed)| FolderEntry {
            is_pending: pending_ids.contains(&file.id),
            file,
            parsed,
        })
        .collect();
    let mut movie_groups: Vec<(String, Option<u16>)> = Vec::new();
    for entry in &entries {
        if entry.is_pending && matches!(entry.parsed.kind, ParsedKind::Extra(_)) {
            continue;
        }
        let target = kind_for(&entry.parsed, kind);
        if target != Some(ReviewTarget::Movie) {
            continue;
        }
        let normalized = normalize_title(&primary_title(&entry.parsed));
        let year = entry.parsed.year;
        if let Some(existing) = movie_groups.iter_mut().find(|(title, existing_year)| {
            *title == normalized && years_compatible(*existing_year, year)
        }) {
            if existing.1.is_none() {
                existing.1 = year;
            }
        } else {
            movie_groups.push((normalized, year));
        }
    }
    let mixed = movie_groups.len() >= 2;
    let features: Vec<&FolderEntry> = entries
        .iter()
        .filter(|entry| !matches!(entry.parsed.kind, ParsedKind::Extra(_)))
        .collect();
    let sole_feature = features.len() == 1
        || features
            .iter()
            .all(|entry| is_dvd_stem(filename_stem(file_name_of(&entry.file.locator))));
    Ok(FolderData {
        folder: folder.to_string(),
        kind,
        mixed,
        sole_feature,
        entries,
    })
}

fn episode_like_nfo(meta: &NfoMetadata) -> bool {
    matches!(meta.kind, Some(NfoRootKind::Episode) | None)
        && (meta.kind == Some(NfoRootKind::Episode)
            || meta.season.is_some()
            || meta.episode.is_some()
            || meta.show_tmdb_id.is_some()
            || meta.show_title.is_some())
}

async fn load_group_nfos(
    db: &Arc<VeloxDatabase>,
    fs: &Arc<dyn FileSystem>,
    source_id: u64,
    group: &mut MatchGroup,
    cancel: &CancellationToken,
) -> FolderNfos {
    let mut folders: HashSet<String> = HashSet::new();
    for item in &group.files {
        folders.insert(item.file.folder.clone());
        let display = display_folder_for(&item.file.folder, &item.parsed);
        if !display.is_empty() || item.file.folder.is_empty() {
            folders.insert(display);
        }
    }
    if let Some(root) = &group.show_root {
        folders.insert(root.clone());
    }
    if !group.folder.is_empty() || group.target != ReviewTarget::Show {
        folders.insert(group.folder.clone());
    }
    if group.target == ReviewTarget::Show {
        for item in &group.files {
            let mut current = item.file.folder.clone();
            for _ in 0..=3 {
                folders.insert(current.clone());
                if current.is_empty() {
                    break;
                }
                current = ancestor_folder(&current, 1);
            }
        }
    }
    let mut attachments = HashMap::new();
    for folder in &folders {
        attachments.insert(
            folder.clone(),
            load_attachments(db, source_id, folder).await,
        );
    }
    let mut entries_by_folder: HashMap<String, Vec<&GroupFile>> = HashMap::new();
    for item in &group.files {
        entries_by_folder
            .entry(item.file.folder.clone())
            .or_default()
            .push(item);
    }
    let has_links = |item: &GroupFile| {
        item.links
            .as_ref()
            .is_some_and(|link| link.movie_id.is_some() || !link.episodes.is_empty())
    };
    // A changed NFO sends matched files back to pending. One matched to a
    // movie may now be a different film. Numbered names matched as episodes
    // may turn out to be films too, unless the scan only brought new files.
    let new_files = group
        .files
        .iter()
        .any(|item| item.is_pending && !has_links(item));
    let may_be_film = |item: &GroupFile| {
        !item.show_rule
            && (item
                .links
                .as_ref()
                .is_some_and(|link| link.movie_id.is_some())
                || (!new_files && matches!(item.parsed.numbering, Numbering::Running { .. })))
    };
    let mut to_read: Vec<(String, String)> = Vec::new();
    let mut seen_read: HashSet<(String, String)> = HashSet::new();
    let mut existing_reads = 0_usize;
    for folder in &folders {
        let list = attachments.get(folder).cloned().unwrap_or_default();
        for attachment in list {
            if attachment.kind != AttachmentKind::Nfo {
                continue;
            }
            let lower = attachment.name.to_ascii_lowercase();
            let is_special = matches!(lower.as_str(), "movie.nfo" | "tvshow.nfo" | "season.nfo");
            let matching: Vec<&&GroupFile> = entries_by_folder
                .get(folder)
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| {
                            filename_stem(file_name_of(&item.file.locator))
                                .eq_ignore_ascii_case(filename_stem(&attachment.name))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !is_special {
                if matching.is_empty() {
                    continue;
                }
                let any_fresh = matching
                    .iter()
                    .any(|item| item.is_pending && (!has_links(item) || may_be_film(item)));
                let any_unusable = matching.iter().any(|item| !numbering_usable(&item.parsed));
                if !any_fresh && !any_unusable {
                    continue;
                }
                if !any_fresh {
                    if existing_reads >= 8 {
                        continue;
                    }
                    existing_reads += 1;
                }
            }
            if seen_read.insert((folder.clone(), attachment.name.clone())) {
                to_read.push((folder.clone(), attachment.name));
            }
        }
    }
    let semaphore = {
        static NFO_SEMAPHORE: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        Arc::clone(NFO_SEMAPHORE.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(8))))
    };
    let mut reads = tokio::task::JoinSet::new();
    for (folder, name) in to_read {
        let fs = Arc::clone(fs);
        let cancel = cancel.clone();
        let semaphore = Arc::clone(&semaphore);
        reads.spawn(async move {
            let permit = tokio::select! {
                _ = cancel.cancelled() => return None,
                permit = semaphore.acquire_owned() => permit.ok()?,
            };
            let docs = read_nfo_documents(&fs, &folder, &name, &cancel).await?;
            drop(permit);
            Some(((folder, name), docs))
        });
    }
    let mut nfo_cache: HashMap<(String, String), Vec<NfoMetadata>> = HashMap::new();
    while let Some(joined) = reads.join_next().await {
        match joined {
            Ok(Some((key, docs))) => {
                nfo_cache.insert(key, docs);
            }
            Ok(None) => {}
            Err(error) => {
                if error.is_panic() {
                    std::panic::resume_unwind(error.into_panic());
                }
            }
        }
    }
    let lookup_all = |folder: &str, name: &str| -> Vec<NfoMetadata> {
        let Some(list) = attachments.get(folder) else {
            return Vec::new();
        };
        let Some(actual) = list
            .iter()
            .find(|item| item.kind == AttachmentKind::Nfo && item.name.eq_ignore_ascii_case(name))
            .map(|item| item.name.clone())
        else {
            return Vec::new();
        };
        nfo_cache
            .get(&(folder.to_string(), actual))
            .cloned()
            .unwrap_or_default()
    };
    let lookup = |folder: &str, name: &str| -> Option<NfoMetadata> {
        lookup_all(folder, name).into_iter().next()
    };

    let find_tvshow = |show_root: Option<&str>| -> Option<NfoMetadata> {
        for distance in 0..=3 {
            let mut seen = HashSet::new();
            for item in &group.files {
                let current = ancestor_folder(&item.file.folder, distance);
                if let Some(root) = show_root {
                    if !root.is_empty()
                        && current != root
                        && !current.starts_with(&format!("{root}/"))
                    {
                        continue;
                    }
                }
                if !seen.insert(current.clone()) {
                    continue;
                }
                if let Some(meta) = lookup(&current, "tvshow.nfo") {
                    return Some(meta);
                }
            }
        }
        None
    };

    let unread: HashSet<u64> = group
        .files
        .iter()
        .filter(|item| {
            let folder = &item.file.folder;
            let stem = filename_stem(file_name_of(&item.file.locator));
            attachments.get(folder).is_some_and(|list| {
                list.iter().any(|attachment| {
                    attachment.kind == AttachmentKind::Nfo
                        && filename_stem(&attachment.name).eq_ignore_ascii_case(stem)
                        && !nfo_cache.contains_key(&(folder.clone(), attachment.name.clone()))
                })
            })
        })
        .map(|item| item.file.id)
        .collect();
    let folder_nfos = FolderNfos {
        movie: lookup(&group.folder, "movie.nfo"),
        tvshow: lookup(&group.folder, "tvshow.nfo"),
    };

    let mut treat_as_show = group.target == ReviewTarget::Show;
    if group.target != ReviewTarget::Show {
        let mut has_episode_nfo = false;
        for item in &group.files {
            let folder = item.file.folder.clone();
            let stem = filename_stem(file_name_of(&item.file.locator));
            if let Some(meta) = lookup(&folder, &format!("{stem}.nfo")) {
                if episode_like_nfo(&meta) {
                    has_episode_nfo = true;
                }
            }
        }
        if has_episode_nfo {
            treat_as_show = true;
            group.target = ReviewTarget::Show;
            if group.show_root.is_none() {
                let root = group
                    .files
                    .first()
                    .map(|item| show_root_for(&item.file.folder, &item.parsed))
                    .unwrap_or_else(|| group.folder.clone());
                group.show_root = Some(root);
            }
        }
    }

    if treat_as_show {
        let show_root = group.show_root.clone();
        group.nfo = find_tvshow(show_root.as_deref());
        let mut found: Vec<(u64, String, Vec<NfoMetadata>, Option<NfoMetadata>)> = Vec::new();
        for item in &group.files {
            let folder = item.file.folder.clone();
            let stem = filename_stem(file_name_of(&item.file.locator));
            let name = format!("{stem}.nfo");
            found.push((
                item.file.id,
                folder.clone(),
                lookup_all(&folder, &name),
                lookup(&folder, "season.nfo"),
            ));
        }
        for (file_id, folder, docs, season_meta) in found {
            if let Some(item) = group.files.iter_mut().find(|item| item.file.id == file_id) {
                if docs.first().and_then(|doc| doc.kind) == Some(NfoRootKind::Movie) {
                    item.nfo = docs.first().cloned();
                }
            }
            let episode_docs: Vec<NfoMetadata> =
                docs.into_iter().filter(episode_like_nfo).collect();
            if !episode_docs.is_empty() {
                let first = episode_docs[0].clone();
                group.episode_nfos.insert(file_id, episode_docs);
                if let Some(item) = group.files.iter_mut().find(|item| item.file.id == file_id) {
                    if item.nfo.is_none() {
                        item.nfo = Some(first);
                    }
                }
            }
            if let Some(season_meta) = season_meta {
                group.season_nfos.entry(folder).or_insert(season_meta);
            }
        }
        if group.nfo.is_none() {
            let mut synthetic = NfoMetadata {
                kind: Some(NfoRootKind::Show),
                ..Default::default()
            };
            for item in &group.files {
                if let Some(docs) = group.episode_nfos.get(&item.file.id) {
                    for meta in docs {
                        if synthetic.title.is_none() {
                            synthetic.title = meta
                                .show_title
                                .clone()
                                .filter(|value| !value.trim().is_empty());
                        }
                        if synthetic.show_tmdb_id.is_none() {
                            synthetic.show_tmdb_id = meta.show_tmdb_id;
                        }
                    }
                }
            }
            if synthetic.title.is_some() || synthetic.show_tmdb_id.is_some() {
                group.nfo = Some(synthetic);
            }
        }
        mark_unread(group, &unread);
        return folder_nfos;
    }

    // Movie or unknown without episode NFOs.
    for item in &mut group.files {
        let folder = item.file.folder.clone();
        let name = format!("{}.nfo", filename_stem(file_name_of(&item.file.locator)));
        if let Some(meta) = lookup(&folder, &name) {
            if group.nfo.is_none() {
                group.nfo = Some(meta.clone());
            }
            if item.nfo.is_none() {
                item.nfo = Some(meta);
            }
        }
    }
    if group.nfo.is_none() && !group.mixed_folder {
        let folder = group.folder.clone();
        if let Some(meta) = lookup(&folder, "movie.nfo") {
            group.nfo = Some(meta);
        }
    }
    if group.target == ReviewTarget::Unknown && group.nfo.is_none() {
        let folder = group.folder.clone();
        if let Some(meta) = lookup(&folder, "tvshow.nfo") {
            group.nfo = Some(meta);
        }
    }
    mark_unread(group, &unread);
    folder_nfos
}

/// The NFO files that describe a group's folder rather than one file.
pub(crate) struct FolderNfos {
    pub movie: Option<NfoMetadata>,
    pub tvshow: Option<NfoMetadata>,
}

fn mark_unread(group: &mut MatchGroup, unread: &HashSet<u64>) {
    for item in &mut group.files {
        item.unread_own_nfo = unread.contains(&item.file.id);
    }
}

fn parsed_title_from_filename(parsed: &ParsedMedia) -> bool {
    parsed
        .titles
        .first()
        .is_some_and(|title| title.origin == TitleOrigin::File)
}

pub(crate) async fn build_groups(
    db: &Arc<VeloxDatabase>,
    source_id: u64,
    ready_folders: Option<&HashSet<String>>,
) -> Result<(Vec<MatchGroup>, Vec<u64>), StorageError> {
    let db_clone = Arc::clone(db);
    let ready_vec: Option<Vec<String>> =
        ready_folders.map(|folders| folders.iter().cloned().collect());
    let mut pending = tokio::task::spawn_blocking(move || match ready_vec {
        Some(folders) => db_clone.list_pending_files_in_folders(source_id, &folders),
        None => db_clone.list_pending_files(Some(source_id)),
    })
    .await
    .map_err(|_| StorageError::InvalidState("pending load task failed".into()))??;
    if pending.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let db_clone = Arc::clone(db);
    let rules = tokio::task::spawn_blocking(move || db_clone.list_library_folders(source_id))
        .await
        .map_err(|_| StorageError::InvalidState("rules load task failed".into()))??;
    let mut pending_ids: HashSet<u64> = pending.iter().map(|file| file.id).collect();
    let mut folder_cache: HashMap<String, FolderData> = HashMap::new();
    let mut folder_order: Vec<String> = Vec::new();
    let mut initial_folders: Vec<String> = Vec::new();
    let mut initial_seen: HashSet<String> = HashSet::new();
    for file in &pending {
        if initial_seen.insert(file.folder.clone()) {
            initial_folders.push(file.folder.clone());
        }
    }
    for folder in &initial_folders {
        let data = load_folder_data(db, source_id, folder, &rules, &pending_ids).await?;
        folder_cache.insert(folder.clone(), data);
        folder_order.push(folder.clone());
    }
    // When processing new folders, pull in pending files of the same show
    // that are already waiting in sibling folders or review groups.
    let mut pending_root_cache: HashMap<(String, Option<usize>), Arc<Vec<LibraryFile>>> =
        HashMap::new();
    let mut linked_root_cache: HashMap<(String, Option<usize>), Arc<Vec<LibraryFile>>> =
        HashMap::new();
    if ready_folders.is_some() {
        let mut roots: Vec<(String, String, Option<usize>)> = Vec::new();
        for folder in &initial_folders {
            let data = &folder_cache[folder];
            for entry in &data.entries {
                if !entry.is_pending {
                    continue;
                }
                if kind_for(&entry.parsed, data.kind) != Some(ReviewTarget::Show) {
                    continue;
                }
                let root = show_root_for(folder, &entry.parsed);
                let title = normalize_title(&primary_title(&entry.parsed));
                let depth = parsed_title_from_filename(&entry.parsed).then_some(2);
                if !roots.iter().any(|(r, t, _)| r == &root && t == &title) {
                    roots.push((root, title, depth));
                }
            }
        }
        let mut extra_folders: Vec<String> = Vec::new();
        for (root, _, depth) in &roots {
            let key = (root.clone(), *depth);
            if !pending_root_cache.contains_key(&key) {
                let db_clone = Arc::clone(db);
                let root_clone = root.clone();
                let depth_value = *depth;
                let siblings = tokio::task::spawn_blocking(move || {
                    db_clone.list_pending_files_under_folder_scoped(
                        source_id,
                        &root_clone,
                        depth_value,
                    )
                })
                .await
                .map_err(|_| StorageError::InvalidState("sibling pending task failed".into()))??;
                pending_root_cache.insert(key.clone(), Arc::new(siblings));
            }
            let siblings = Arc::clone(&pending_root_cache[&key]);
            for file in siblings.iter() {
                if pending_ids.insert(file.id) {
                    pending.push(file.clone());
                }
                if !folder_cache.contains_key(&file.folder) && !extra_folders.contains(&file.folder)
                {
                    extra_folders.push(file.folder.clone());
                }
            }
        }
        for folder in extra_folders {
            let data = load_folder_data(db, source_id, &folder, &rules, &pending_ids).await?;
            folder_cache.insert(folder.clone(), data);
            folder_order.push(folder);
        }
    }
    let mut folder_data: Vec<FolderData> = Vec::new();
    for folder in folder_order {
        if let Some(data) = folder_cache.remove(&folder) {
            folder_data.push(data);
        }
    }
    // Mark pending extras ignored and remove them from group evidence.
    let mut ignored_ids = Vec::new();
    for data in &folder_data {
        for entry in &data.entries {
            if entry.is_pending && matches!(entry.parsed.kind, ParsedKind::Extra(_)) {
                ignored_ids.push(entry.file.id);
            }
        }
    }
    if !ignored_ids.is_empty() {
        let db_clone = Arc::clone(db);
        let ids = ignored_ids.clone();
        tokio::task::spawn_blocking(move || db_clone.mark_files_ignored(&ids))
            .await
            .map_err(|_| StorageError::InvalidState("ignore task failed".into()))??;
    }
    let mut groups: Vec<MatchGroup> = Vec::new();
    let mut show_index: HashMap<(String, String), usize> = HashMap::new();
    let mut movie_index: HashMap<(u8, String, String), Vec<usize>> = HashMap::new();
    for data in &folder_data {
        for entry in &data.entries {
            if matches!(entry.parsed.kind, ParsedKind::Extra(_)) && entry.is_pending {
                continue;
            }
            let Some(target) = kind_for(&entry.parsed, data.kind) else {
                continue;
            };
            if entry.file.match_state == FileMatchState::Ignored && !entry.is_pending {
                continue;
            }
            let title = primary_title(&entry.parsed);
            let normalized = normalize_title(&title);
            let show_root = show_root_for(&data.folder, &entry.parsed);
            let display_folder = display_folder_for(&data.folder, &entry.parsed);
            let index = match target {
                ReviewTarget::Show => show_index
                    .get(&(show_root.clone(), normalized.clone()))
                    .copied()
                    .filter(|index| {
                        groups[*index].target == ReviewTarget::Show
                            && groups[*index].show_root.as_deref() == Some(show_root.as_str())
                            && normalize_title(&groups[*index].title) == normalized
                    }),
                ReviewTarget::Movie | ReviewTarget::Unknown => {
                    let target_key = if target == ReviewTarget::Movie { 1 } else { 2 };
                    let mut found = None;
                    if let Some(list) =
                        movie_index.get(&(target_key, display_folder.clone(), normalized.clone()))
                    {
                        for index in list {
                            let group = &groups[*index];
                            if group.target == target
                                && group.folder == display_folder
                                && normalize_title(&group.title) == normalized
                                && years_compatible(group.year, entry.parsed.year)
                            {
                                found = Some(*index);
                                break;
                            }
                        }
                    }
                    found
                }
            };
            let file = entry.file.clone();
            let parsed = entry.parsed.clone();
            let item = GroupFile {
                file,
                parsed,
                is_pending: entry.is_pending,
                nfo: None,
                links: None,
                show_rule: data.kind == FolderKind::Show,
                unread_own_nfo: false,
            };
            if let Some(index) = index {
                let group = &mut groups[index];
                if group.year.is_none() {
                    group.year = item.parsed.year;
                }
                if confidence_rank(item.parsed.confidence) > confidence_rank(group.confidence) {
                    group.confidence = item.parsed.confidence;
                }
                group.files.push(item);
            } else {
                let folder = match target {
                    ReviewTarget::Show => show_root.clone(),
                    _ => display_folder.clone(),
                };
                let new_index = groups.len();
                groups.push(MatchGroup {
                    source_id,
                    folder,
                    show_root: if target == ReviewTarget::Show {
                        Some(show_root.clone())
                    } else {
                        None
                    },
                    target,
                    title: title.clone(),
                    display_title: title,
                    year: entry.parsed.year,
                    ids: ExternalIds::default(),
                    parsed_ids: ExternalIds::default(),
                    nfo_ids: ExternalIds::default(),
                    id_conflict: None,
                    query_key: String::new(),
                    confidence: entry.parsed.confidence,
                    files: vec![item],
                    nfo: None,
                    episode_nfos: HashMap::new(),
                    season_nfos: HashMap::new(),
                    mixed_folder: data.mixed,
                    sole_feature: data.sole_feature,
                    parsed_seasons: Vec::new(),
                    season_max_episodes: Vec::new(),
                    max_running_number: None,
                    query_titles: Vec::new(),
                    separated: Vec::new(),
                });
                match target {
                    ReviewTarget::Show => {
                        show_index.insert((show_root.clone(), normalized.clone()), new_index);
                    }
                    _ => {
                        let target_key = if target == ReviewTarget::Movie { 1 } else { 2 };
                        movie_index
                            .entry((target_key, display_folder.clone(), normalized.clone()))
                            .or_default()
                            .push(new_index);
                    }
                }
            }
        }
    }
    // Drop groups with no pending file.
    groups.retain(|group| group.files.iter().any(|item| item.is_pending));
    // Expand show groups with existing linked files from sibling season folders.
    let show_expansion: Vec<(usize, String, Option<usize>)> = groups
        .iter()
        .enumerate()
        .filter_map(|(index, group)| {
            if group.target == ReviewTarget::Show {
                group.show_root.clone().map(|root| {
                    let depth = group
                        .files
                        .iter()
                        .find(|item| item.is_pending)
                        .is_some_and(|item| parsed_title_from_filename(&item.parsed))
                        .then_some(2);
                    (index, root, depth)
                })
            } else {
                None
            }
        })
        .collect();
    for (index, root, depth) in show_expansion {
        let key = (root.clone(), depth);
        if !linked_root_cache.contains_key(&key) {
            let db_clone = Arc::clone(db);
            let root_clone = root.clone();
            let linked = tokio::task::spawn_blocking(move || {
                db_clone.list_linked_files_under_folder_scoped(source_id, &root_clone, depth)
            })
            .await
            .map_err(|_| StorageError::InvalidState("linked load task failed".into()))??;
            linked_root_cache.insert(key.clone(), Arc::new(linked));
        }
        let linked = Arc::clone(&linked_root_cache[&key]);
        let group_title = normalize_title(&groups[index].title);
        let mut folders_to_load: Vec<String> = Vec::new();
        for file in linked.iter() {
            if !folder_cache.contains_key(&file.folder) && !folders_to_load.contains(&file.folder) {
                folders_to_load.push(file.folder.clone());
            }
        }
        for folder in folders_to_load {
            if let Ok(data) = load_folder_data(db, source_id, &folder, &rules, &pending_ids).await {
                folder_cache.insert(folder, data);
            }
        }
        let mut additions = Vec::new();
        for file in linked.iter() {
            if groups[index]
                .files
                .iter()
                .any(|item| item.file.id == file.id)
            {
                continue;
            }
            let Some(data) = folder_cache.get(&file.folder) else {
                continue;
            };
            let Some(entry) = data.entries.iter().find(|entry| entry.file.id == file.id) else {
                continue;
            };
            if kind_for(&entry.parsed, data.kind) != Some(ReviewTarget::Show) {
                continue;
            }
            if show_root_for(&data.folder, &entry.parsed) != root {
                continue;
            }
            if normalize_title(&primary_title(&entry.parsed)) != group_title {
                continue;
            }
            additions.push(GroupFile {
                file: entry.file.clone(),
                parsed: entry.parsed.clone(),
                is_pending: false,
                nfo: None,
                links: None,
                show_rule: data.kind == FolderKind::Show,
                unread_own_nfo: false,
            });
        }
        groups[index].files.extend(additions);
    }
    // Load existing links for every grouped file; pending files can still
    // carry old links after a rename or attachment change.
    let all_file_ids: Vec<u64> = groups
        .iter()
        .flat_map(|group| group.files.iter().map(|item| item.file.id))
        .collect();
    let db_clone = Arc::clone(db);
    let ids_for_links = all_file_ids.clone();
    let links = tokio::task::spawn_blocking(move || db_clone.list_file_links(&ids_for_links))
        .await
        .map_err(|_| StorageError::InvalidState("links task failed".into()))??;
    let links_map: HashMap<u64, FileLinkInfo> =
        links.into_iter().map(|link| (link.file_id, link)).collect();
    for group in &mut groups {
        for item in &mut group.files {
            item.links = links_map.get(&item.file.id).cloned();
        }
    }
    Ok((groups, ignored_ids))
}

/// Loads NFO metadata for one group and finalizes its query fields. Called
/// from the per-group task so NFO reads overlap with matching work. Films that
/// bring their own NFO leave the group, so one group may come back as several.
pub(crate) async fn prepare_group_metadata(
    db: &Arc<VeloxDatabase>,
    fs: &Arc<dyn FileSystem>,
    source_id: u64,
    source_address: &str,
    mut group: MatchGroup,
    cancel: &CancellationToken,
) -> Vec<MatchGroup> {
    let folder_nfos = load_group_nfos(db, fs, source_id, &mut group, cancel).await;
    let mut groups = split_own_films(group, folder_nfos);
    for group in &mut groups {
        finalize_group_metadata(group, source_address);
    }
    groups
}

fn finalize_group_metadata(group: &mut MatchGroup, source_address: &str) {
    if group.target == ReviewTarget::Unknown {
        if let Some(kind) = group.nfo.as_ref().and_then(|nfo| nfo.kind) {
            match kind {
                NfoRootKind::Movie => group.target = ReviewTarget::Movie,
                NfoRootKind::Show | NfoRootKind::Episode => {
                    group.target = ReviewTarget::Show;
                    if group.show_root.is_none() {
                        group.show_root = Some(group.folder.clone());
                    }
                }
                NfoRootKind::Season => {}
            }
        }
    }
    let mut parsed_ids = ExternalIds::default();
    for item in &group.files {
        if item.is_pending {
            merge_ids(&mut parsed_ids, &item.parsed.ids);
        }
    }
    let mut nfo_ids = ExternalIds::default();
    if let Some(nfo) = &group.nfo {
        match group.target {
            ReviewTarget::Show => {
                if let Some(id) = nfo.tmdb_id {
                    nfo_ids.tmdb = Some(id);
                }
                if let Some(id) = nfo.show_tmdb_id {
                    nfo_ids.tmdb = Some(id);
                }
                nfo_ids.imdb = nfo.imdb_id.clone();
                nfo_ids.tvdb = nfo.tvdb_id;
            }
            _ => {
                nfo_ids.tmdb = nfo.tmdb_id;
                nfo_ids.imdb = nfo.imdb_id.clone();
                nfo_ids.tvdb = nfo.tvdb_id;
            }
        }
    }
    if group.target == ReviewTarget::Show {
        for item in &group.files {
            if let Some(docs) = group.episode_nfos.get(&item.file.id) {
                for nfo in docs {
                    if let Some(id) = nfo.show_tmdb_id {
                        if nfo_ids.tmdb.is_none() {
                            nfo_ids.tmdb = Some(id);
                        } else if nfo_ids.tmdb != Some(id) && group.id_conflict.is_none() {
                            group.id_conflict = Some((nfo_ids.tmdb.unwrap_or(id), id));
                        }
                    }
                }
            }
        }
    }
    if let (Some(nfo_id), Some(parsed_id)) = (nfo_ids.tmdb, parsed_ids.tmdb) {
        if nfo_id != parsed_id {
            group.id_conflict = Some((nfo_id, parsed_id));
        }
    }
    let mut ids = nfo_ids.clone();
    merge_ids(&mut ids, &parsed_ids);
    group.ids = ids;
    group.parsed_ids = parsed_ids;
    group.nfo_ids = nfo_ids;

    let first_pending = group
        .files
        .iter()
        .find(|item| item.is_pending)
        .map(|item| item.parsed.clone());
    if let Some(nfo) = &group.nfo {
        if let Some(title) = nfo
            .title
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            group.display_title = title.to_string();
        }
    } else if group.display_title.trim().is_empty() {
        if let Some(parsed) = &first_pending {
            group.display_title = primary_title(parsed);
        }
    }
    if group.year.is_none() {
        group.year = group.nfo.as_ref().and_then(|nfo| nfo.year).or_else(|| {
            group
                .files
                .iter()
                .find(|item| item.is_pending)
                .and_then(|item| item.parsed.year)
        });
    }
    let pending_names: Vec<String> = group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .map(|item| file_name_of(&item.file.locator).to_string())
        .collect();
    let mut titles: Vec<String> = Vec::new();
    if let Some(nfo) = &group.nfo {
        if let Some(title) = &nfo.title {
            if let Some(cleaned) = clean_query_title(title, &pending_names, source_address) {
                if !titles.contains(&cleaned) {
                    titles.push(cleaned);
                }
            }
        }
        if let Some(title) = &nfo.original_title {
            if let Some(cleaned) = clean_query_title(title, &pending_names, source_address) {
                if !titles.contains(&cleaned) {
                    titles.push(cleaned);
                }
            }
        }
    }
    if group.target == ReviewTarget::Show {
        for item in &group.files {
            if let Some(docs) = group.episode_nfos.get(&item.file.id) {
                for nfo in docs {
                    if let Some(title) = nfo
                        .show_title
                        .as_deref()
                        .filter(|value| !value.trim().is_empty())
                    {
                        if let Some(cleaned) =
                            clean_query_title(title, &pending_names, source_address)
                        {
                            if !titles.contains(&cleaned) {
                                titles.push(cleaned);
                            }
                        }
                    }
                }
            }
        }
    } else {
        for item in &group.files {
            if let Some(nfo) = &item.nfo {
                if let Some(title) = &nfo.title {
                    if let Some(cleaned) = clean_query_title(title, &pending_names, source_address)
                    {
                        if !titles.contains(&cleaned) {
                            titles.push(cleaned);
                        }
                    }
                }
            }
        }
    }
    for item in &group.files {
        if !item.is_pending {
            continue;
        }
        for title in &item.parsed.titles {
            if title.origin == TitleOrigin::Loose
                && looks_like_file_stem(&title.text, &pending_names)
            {
                continue;
            }
            if let Some(cleaned) = clean_query_title(&title.text, &pending_names, source_address) {
                if !titles.contains(&cleaned) {
                    titles.push(cleaned);
                }
            }
        }
    }
    group.query_titles = titles;
    let mut seasons = Vec::new();
    let mut season_max: HashMap<u32, u32> = HashMap::new();
    let mut max_running: Option<u32> = None;
    for item in &group.files {
        if !item.is_pending {
            continue;
        }
        match &item.parsed.numbering {
            Numbering::Season {
                season, episodes, ..
            } => {
                if !seasons.contains(season) {
                    seasons.push(*season);
                }
                for ep in episodes {
                    let entry = season_max.entry(*season).or_insert(0);
                    *entry = (*entry).max(*ep);
                }
            }
            Numbering::Running { episodes } => {
                for ep in episodes {
                    max_running = Some(max_running.unwrap_or(0).max(*ep));
                }
            }
            Numbering::Date { season, .. } | Numbering::MonthDay { season, .. } => {
                if let Some(season) = season {
                    if !seasons.contains(season) {
                        seasons.push(*season);
                    }
                }
            }
            Numbering::Special { .. } | Numbering::None => {}
        }
    }
    let mut season_max_episodes: Vec<(u32, u32)> = season_max.into_iter().collect();
    season_max_episodes.sort_unstable();
    group.parsed_seasons = seasons;
    group.season_max_episodes = season_max_episodes;
    group.max_running_number = max_running;
    group.query_key = query_key_for(group);
}

/// Query key that includes each file's episode numbering, used where a
/// rename can fix the problem (EpisodeUnknown / NeedsConversion).
pub(crate) fn numbering_query_key(group: &MatchGroup) -> String {
    let mut parts: Vec<String> = group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .map(|item| {
            let docs = group.episode_nfos.get(&item.file.id);
            let nfo_pairs: Vec<(Option<u32>, Option<u32>)> = docs
                .map(|list| {
                    list.iter()
                        .map(|meta| (meta.season, meta.episode))
                        .collect()
                })
                .unwrap_or_default();
            serde_json::to_string(&(item.file.id, &item.parsed.numbering, nfo_pairs))
                .unwrap_or_default()
        })
        .collect();
    parts.sort();
    format!("{}|{}", group.query_key, parts.join(","))
}

pub(crate) fn query_key_for(group: &MatchGroup) -> String {
    #[derive(serde::Serialize)]
    struct Key<'a> {
        target: &'a str,
        titles: &'a [String],
        year: Option<u16>,
        tmdb: Option<u64>,
        imdb: Option<&'a str>,
        tvdb: Option<u64>,
    }
    let key = Key {
        target: group.target.as_str(),
        titles: &group.query_titles,
        year: group.year,
        tmdb: group.ids.tmdb,
        imdb: group.ids.imdb.as_deref(),
        tvdb: group.ids.tvdb,
    };
    serde_json::to_string(&key).unwrap_or_default()
}

pub(crate) fn nfo_has_title(nfo: Option<&NfoMetadata>) -> bool {
    nfo.and_then(|meta| meta.title.as_deref())
        .is_some_and(|title| !title.trim().is_empty())
}

pub(crate) fn nfo_movie_scrape(
    nfo: &NfoMetadata,
    ids: &ExternalIds,
) -> velox_model::library::MovieScrape {
    let mut scrape = nfo.to_movie_scrape();
    if scrape.tmdb_id.is_none() {
        scrape.tmdb_id = ids.tmdb;
    }
    if scrape
        .imdb_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        scrape.imdb_id = ids.imdb.clone();
    }
    scrape.images.clear();
    scrape
}

pub(crate) fn nfo_show_scrape(
    nfo: &NfoMetadata,
    ids: &ExternalIds,
) -> velox_model::library::ShowScrape {
    let mut scrape = nfo.to_show_scrape();
    if scrape.tmdb_id.is_none() {
        scrape.tmdb_id = ids.tmdb;
    }
    if scrape
        .imdb_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        scrape.imdb_id = ids.imdb.clone();
    }
    scrape.images.clear();
    scrape
}

pub(crate) fn merge_movie_scrape(
    nfo: Option<&NfoMetadata>,
    ids: &ExternalIds,
    tmdb: velox_model::library::MovieScrape,
) -> velox_model::library::MovieScrape {
    let Some(nfo) = nfo else {
        return tmdb;
    };
    let n = nfo.to_movie_scrape();
    velox_model::library::MovieScrape {
        title: if !n.title.trim().is_empty() {
            n.title
        } else {
            tmdb.title
        },
        original_title: n.original_title.or(tmdb.original_title),
        sort_title: n.sort_title.or(tmdb.sort_title),
        year: n.year.or(tmdb.year),
        overview: n.overview.or(tmdb.overview),
        runtime_ms: n.runtime_ms.or(tmdb.runtime_ms),
        rating: n.rating.or(tmdb.rating),
        genres: if n.genres.is_empty() {
            tmdb.genres
        } else {
            n.genres
        },
        tmdb_id: tmdb.tmdb_id.or(n.tmdb_id).or(ids.tmdb),
        imdb_id: n.imdb_id.or(tmdb.imdb_id).or_else(|| ids.imdb.clone()),
        people: if tmdb.people.is_empty() {
            n.people
        } else {
            tmdb.people
        },
        images: tmdb.images,
    }
}

pub(crate) fn merge_show_scrape(
    nfo: Option<&NfoMetadata>,
    ids: &ExternalIds,
    tmdb: velox_model::library::ShowScrape,
) -> velox_model::library::ShowScrape {
    let Some(nfo) = nfo else {
        return tmdb;
    };
    let n = nfo.to_show_scrape();
    velox_model::library::ShowScrape {
        title: if !n.title.trim().is_empty() {
            n.title
        } else {
            tmdb.title
        },
        original_title: n.original_title.or(tmdb.original_title),
        sort_title: n.sort_title.or(tmdb.sort_title),
        year: n.year.or(tmdb.year),
        overview: n.overview.or(tmdb.overview),
        rating: n.rating.or(tmdb.rating),
        genres: if n.genres.is_empty() {
            tmdb.genres
        } else {
            n.genres
        },
        tmdb_id: tmdb.tmdb_id.or(n.tmdb_id).or(ids.tmdb),
        imdb_id: n.imdb_id.or(tmdb.imdb_id).or_else(|| ids.imdb.clone()),
        people: if tmdb.people.is_empty() {
            n.people
        } else {
            tmdb.people
        },
        images: tmdb.images,
    }
}

pub(crate) fn merge_episode_scrape(
    nfo: Option<&NfoMetadata>,
    tmdb: velox_model::library::EpisodeScrape,
) -> velox_model::library::EpisodeScrape {
    let Some(nfo) = nfo else {
        return tmdb;
    };
    let n = nfo.to_episode_scrape(tmdb.episode_number);
    velox_model::library::EpisodeScrape {
        episode_number: tmdb.episode_number,
        title: if !n.title.trim().is_empty() {
            n.title
        } else {
            tmdb.title
        },
        original_title: n.original_title.or(tmdb.original_title),
        overview: n.overview.or(tmdb.overview),
        runtime_ms: n.runtime_ms.or(tmdb.runtime_ms),
        rating: n.rating.or(tmdb.rating),
        tmdb_id: tmdb.tmdb_id.or(n.tmdb_id),
        people: if tmdb.people.is_empty() {
            n.people
        } else {
            tmdb.people
        },
        images: tmdb.images,
    }
}

#[allow(clippy::type_complexity)]
pub(crate) fn direct_movie_outcome(
    group: &MatchGroup,
) -> Option<(Vec<(u64, Option<u32>)>, velox_model::library::MovieScrape)> {
    let nfo = group.nfo.as_ref()?;
    if !nfo_has_title(Some(nfo)) {
        return None;
    }
    let scrape = nfo_movie_scrape(nfo, &group.ids);
    let files = group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .map(|item| (item.file.id, item.parsed.part))
        .collect();
    Some((files, scrape))
}

/// Maps a file directly from NFO/parsed season information without TMDB
/// season counts. Used when a show is written from NFO while offline.
pub(crate) fn direct_show_episodes(
    group: &MatchGroup,
) -> (
    Vec<velox_model::library::ShowFile>,
    Vec<(u32, velox_model::library::EpisodeScrape)>,
    Vec<u64>,
) {
    let mut files = Vec::new();
    let mut episode_scrapes = Vec::new();
    let mut rejected = Vec::new();
    for item in group.files.iter().filter(|item| item.is_pending) {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let resolved: Option<(u32, Vec<u32>)> = match resolve_numbering(item, nfos) {
            Some(Numbering::Season {
                season, episodes, ..
            }) if !episodes.is_empty() => Some((season, episodes)),
            Some(Numbering::Special {
                number: Some(number),
                ..
            }) => Some((0, vec![number])),
            _ => None,
        };
        let Some((season, episodes)) = resolved else {
            rejected.push(item.file.id);
            continue;
        };
        for episode in &episodes {
            if let Some(nfo) = nfo_for_episode(nfos, *episode) {
                episode_scrapes.push((season, nfo.to_episode_scrape(*episode)));
            }
        }
        files.push(velox_model::library::ShowFile {
            file_id: item.file.id,
            season_number: season,
            episode_numbers: episodes,
        });
    }
    (files, episode_scrapes, rejected)
}

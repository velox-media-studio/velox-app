use std::sync::Arc;
use std::time::Duration;

use crate::media_server::MediaServerFileSystem;
use serde::{Deserialize, Serialize};
use velox_mediaserver::CollectionKind;
use velox_model::library::{AttachmentKind, BrowsedEntry, FolderKind};
use velox_protocol::{DirEntry, EntryKind, FileSystem};

use crate::browse::browsed_entry;
use crate::clock::Clock;
use crate::connect::map_protocol_error;
use crate::error::SourceError;

const MAX_LIST_CALLS: usize = 40;
const SUGGEST_BUDGET: Duration = Duration::from_secs(8);
const CONCURRENT_LISTS: usize = 4;

fn default_counts_known() -> bool {
    true
}

/// A server's libraries, offered in place of folders without walking them.
pub(crate) async fn server_libraries(server: &MediaServerFileSystem) -> FolderSuggestions {
    let Ok(libraries) = server.libraries().await else {
        return FolderSuggestions::default();
    };
    let items = libraries
        .into_iter()
        .map(|library| {
            let collection = library.collection;
            let movies = library.movies.unwrap_or(0);
            let shows = library.shows.unwrap_or(0);
            let kind = match collection {
                CollectionKind::Movies => Some(FolderKind::Movie),
                CollectionKind::TvShows => Some(FolderKind::Show),
                _ if library.is_locked() => None,
                _ => Some(FolderKind::Auto),
            };
            SuggestedFolder {
                kind,
                selected: match collection {
                    CollectionKind::Movies | CollectionKind::TvShows => true,
                    CollectionKind::Unknown => movies + shows > 0,
                    _ => false,
                },
                is_root: false,
                locked: library.is_locked(),
                subfolder_count: shows,
                video_count: movies,
                photo_count: 0,
                counts_known: library.movies.is_some() || library.shows.is_some(),
                path: library.path,
                name: library.name,
            }
        })
        .collect();
    FolderSuggestions {
        items,
        complete: true,
        listed: Vec::new(),
    }
}

/// One folder suggested during add-source setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedFolder {
    pub path: String,
    pub name: String,
    pub kind: Option<FolderKind>,
    pub selected: bool,
    #[serde(default)]
    pub is_root: bool,
    pub locked: bool,
    pub subfolder_count: u64,
    pub video_count: u64,
    pub photo_count: u64,
    /// False when the folder could not be inspected within the budget; counts
    /// are then unknown rather than zero.
    #[serde(default = "default_counts_known")]
    pub counts_known: bool,
}

/// Result of folder suggestion, including whether traversal finished within
/// the 40-call / 8-second budget.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FolderSuggestions {
    pub items: Vec<SuggestedFolder>,
    pub complete: bool,
    /// What the folders looked into hold, for search once the source is saved.
    #[serde(skip)]
    pub(crate) listed: Vec<ListedFolder>,
}

/// The folders and videos seen in one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedFolder {
    pub path: String,
    pub entries: Vec<BrowsedEntry>,
    /// Whether the listing reached its end.
    pub complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderCategory {
    Movie,
    Show,
    Anime,
    Documentary,
    Photo,
    Music,
    Backup,
    HomeVideo,
}

fn english_words(lower: &str) -> Vec<&str> {
    lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect()
}

fn has_english_phrase(words: &[&str], phrase: &str) -> bool {
    let needle: Vec<&str> = phrase.split_whitespace().collect();
    if needle.is_empty() || needle.len() > words.len() {
        return false;
    }
    words
        .windows(needle.len())
        .any(|window| window == needle.as_slice())
}

fn has_english_any(words: &[&str], phrases: &[&str]) -> bool {
    phrases
        .iter()
        .any(|phrase| has_english_phrase(words, phrase))
}

fn has_cjk_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| lower.contains(needle))
}

fn classify_folder(name: &str) -> Option<FolderCategory> {
    let lower = name.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    let words = english_words(&lower);

    if has_cjk_any(
        &lower,
        &[
            "动画",
            "动漫",
            "番剧",
            "番组",
            "新番",
            "動畫",
            "動漫",
            "アニメ",
        ],
    ) || has_english_any(&words, &["anime", "animation", "cartoon"])
    {
        return Some(FolderCategory::Anime);
    }
    if has_cjk_any(&lower, &["家庭录像", "家庭视频"])
        || has_english_any(
            &words,
            &[
                "home video",
                "home videos",
                "home movie",
                "home movies",
                "homevideo",
            ],
        )
    {
        return Some(FolderCategory::HomeVideo);
    }
    if has_cjk_any(
        &lower,
        &[
            "剧集",
            "电视剧",
            "连续剧",
            "美剧",
            "日剧",
            "韩剧",
            "英剧",
            "国产剧",
            "港剧",
            "台剧",
            "泰剧",
            "短剧",
            "综艺",
            "真人秀",
            "電視劇",
            "劇集",
            "ドラマ",
        ],
    ) || has_english_any(
        &words,
        &[
            "series",
            "tv series",
            "tv show",
            "tv shows",
            "shows",
            "variety",
            "sitcom",
        ],
    ) || lower == "tv"
    {
        return Some(FolderCategory::Show);
    }
    if has_cjk_any(&lower, &["纪录片"])
        || has_english_any(&words, &["documentary", "documentaries"])
    {
        return Some(FolderCategory::Documentary);
    }
    if has_cjk_any(&lower, &["电影", "影片", "電影", "映画"])
        || has_english_any(&words, &["movie", "movies", "film", "films"])
    {
        return Some(FolderCategory::Movie);
    }
    if has_cjk_any(&lower, &["照片", "相片", "图片", "写真", "寫真"])
        || has_english_any(
            &words,
            &["photo", "photos", "picture", "pictures", "image", "images"],
        )
    {
        return Some(FolderCategory::Photo);
    }
    if has_cjk_any(&lower, &["音乐", "歌曲", "音樂", "音楽"])
        || has_english_any(&words, &["music", "audio"])
    {
        return Some(FolderCategory::Music);
    }
    if has_cjk_any(&lower, &["备份", "備份"]) || has_english_any(&words, &["backup", "backups"])
    {
        return Some(FolderCategory::Backup);
    }
    None
}

fn category_kind(category: FolderCategory) -> (bool, Option<FolderKind>) {
    match category {
        FolderCategory::Movie => (true, Some(FolderKind::Movie)),
        FolderCategory::Show => (true, Some(FolderKind::Show)),
        FolderCategory::Anime | FolderCategory::Documentary => (true, Some(FolderKind::Auto)),
        FolderCategory::Photo
        | FolderCategory::Music
        | FolderCategory::Backup
        | FolderCategory::HomeVideo => (false, None),
    }
}

fn library_category(category: Option<FolderCategory>) -> Option<FolderCategory> {
    category.filter(|category| {
        matches!(
            category,
            FolderCategory::Movie
                | FolderCategory::Show
                | FolderCategory::Anime
                | FolderCategory::Documentary
        )
    })
}

fn is_disc_or_season_folder(name: &str) -> bool {
    let parsed = velox_naming::parse_folder(name.trim(), &["01.mkv"], FolderKind::Show);
    parsed.first().is_some_and(|media| {
        matches!(media.kind, velox_naming::ParsedKind::Disc)
            || matches!(
                media.numbering,
                velox_naming::Numbering::Season { .. } | velox_naming::Numbering::Special { .. }
            )
    })
}

pub(crate) fn source_root_name(
    parsed: &crate::address::ParsedAddress,
    real_path: Option<&std::path::Path>,
) -> Option<String> {
    match parsed.kind {
        velox_model::library::SourceKind::Local => real_path?
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string),
        velox_model::library::SourceKind::Smb => parsed
            .subpath
            .last()
            .cloned()
            .or_else(|| parsed.share.clone()),
        velox_model::library::SourceKind::Webdav => parsed.subpath.last().cloned(),
        _ => None,
    }
}

struct Inspection {
    folders: Vec<DirEntry>,
    subfolder_count: u64,
    video_count: u64,
    photo_count: u64,
    locked: bool,
    failed: bool,
    seen: Vec<BrowsedEntry>,
    seen_all: bool,
}

impl Inspection {
    fn empty() -> Self {
        Self {
            seen: Vec::new(),
            seen_all: false,
            folders: Vec::new(),
            subfolder_count: 0,
            video_count: 0,
            photo_count: 0,
            locked: false,
            failed: false,
        }
    }

    fn locked() -> Self {
        Self {
            locked: true,
            ..Self::empty()
        }
    }

    fn failed() -> Self {
        Self {
            failed: true,
            ..Self::empty()
        }
    }
}

fn inspection_from_error(
    error: velox_protocol::ProtocolError,
    account: Option<&str>,
    unauthorized_is_locked: bool,
) -> Inspection {
    let mapped = map_protocol_error(error, &[], account);
    match mapped {
        SourceError::PermissionDenied { .. } => Inspection::locked(),
        SourceError::WrongPassword if unauthorized_is_locked => Inspection::locked(),
        _ => Inspection::failed(),
    }
}

async fn inspect_folder(
    fs: &Arc<dyn FileSystem>,
    path: &str,
    account: Option<&str>,
    deadline: std::time::Duration,
    clock: &Arc<dyn Clock>,
    unauthorized_is_locked: bool,
) -> (Inspection, bool) {
    let listing = tokio::select! {
        _ = clock.sleep_until(deadline) => {
            return (Inspection::failed(), true);
        }
        result = fs.list(path) => result,
    };
    let mut listing = match listing {
        Ok(listing) => listing,
        Err(error) => {
            return (
                inspection_from_error(error, account, unauthorized_is_locked),
                false,
            )
        }
    };
    let mut result = Inspection::empty();
    loop {
        let next = tokio::select! {
            _ = clock.sleep_until(deadline) => {
                let seen = result.seen;
                return (Inspection { seen, ..Inspection::failed() }, true);
            }
            next = listing.next_batch() => next,
        };
        match next {
            Some(Ok(batch)) => {
                for entry in batch {
                    if entry.name == "." || entry.name == ".." {
                        continue;
                    }
                    result.seen.extend(browsed_entry(&entry));
                    if entry.kind == EntryKind::Directory {
                        if velox_scan::media::is_hidden_or_system_folder(&entry) {
                            continue;
                        }
                        result.subfolder_count += 1;
                        result.folders.push(entry);
                    } else if velox_scan::media::is_video_entry(&entry) {
                        result.video_count += 1;
                    } else if velox_scan::media::is_regular_named_entry(&entry)
                        && velox_scan::media::attachment_kind(&entry.name)
                            == Some(AttachmentKind::Image)
                    {
                        result.photo_count += 1;
                    }
                }
            }
            Some(Err(error)) => {
                let mapped = inspection_from_error(error, account, unauthorized_is_locked);
                if mapped.locked {
                    return (mapped, false);
                }
                result.failed = true;
                return (result, false);
            }
            None => break,
        }
    }
    result.seen_all = true;
    (result, false)
}

struct Node {
    path: String,
    name: String,
    depth: usize,
    inspection: Option<Inspection>,
    children: Vec<usize>,
}

fn subtree_has_recognized(nodes: &[Node], index: usize) -> bool {
    let node = &nodes[index];
    if classify_folder(&node.name).is_some() {
        return true;
    }
    node.children
        .iter()
        .any(|child| subtree_has_recognized(nodes, *child))
}

fn push_unknown_or_inspected(
    items: &mut Vec<SuggestedFolder>,
    node: &Node,
    category: Option<FolderCategory>,
) {
    if let Some(category) = category {
        let (selected, kind) = category_kind(category);
        let inspection = node
            .inspection
            .as_ref()
            .filter(|inspection| !inspection.failed && !inspection.locked);
        items.push(SuggestedFolder {
            path: node.path.clone(),
            name: node.name.clone(),
            kind,
            selected,
            is_root: false,
            locked: node
                .inspection
                .as_ref()
                .is_some_and(|inspection| inspection.locked),
            subfolder_count: inspection.map_or(0, |i| i.subfolder_count),
            video_count: inspection.map_or(0, |i| i.video_count),
            photo_count: inspection.map_or(0, |i| i.photo_count),
            counts_known: inspection.is_some(),
        });
        return;
    }
    match &node.inspection {
        Some(inspection) if inspection.locked => {
            items.push(SuggestedFolder {
                path: node.path.clone(),
                name: node.name.clone(),
                kind: None,
                selected: false,
                is_root: false,
                locked: true,
                subfolder_count: 0,
                video_count: 0,
                photo_count: 0,
                counts_known: false,
            });
        }
        Some(inspection) if inspection.failed => {
            items.push(SuggestedFolder {
                path: node.path.clone(),
                name: node.name.clone(),
                kind: None,
                selected: false,
                is_root: false,
                locked: false,
                subfolder_count: inspection.subfolder_count,
                video_count: inspection.video_count,
                photo_count: inspection.photo_count,
                counts_known: false,
            });
        }
        Some(inspection) => {
            items.push(SuggestedFolder {
                path: node.path.clone(),
                name: node.name.clone(),
                kind: if inspection.video_count > 0 {
                    Some(FolderKind::Auto)
                } else {
                    None
                },
                selected: false,
                is_root: false,
                locked: false,
                subfolder_count: inspection.subfolder_count,
                video_count: inspection.video_count,
                photo_count: inspection.photo_count,
                counts_known: true,
            });
        }
        None => {
            items.push(SuggestedFolder {
                path: node.path.clone(),
                name: node.name.clone(),
                kind: None,
                selected: false,
                is_root: false,
                locked: false,
                subfolder_count: 0,
                video_count: 0,
                photo_count: 0,
                counts_known: false,
            });
        }
    }
}

fn emit_node(nodes: &[Node], index: usize, items: &mut Vec<SuggestedFolder>) {
    let node = &nodes[index];
    let category = classify_folder(&node.name);
    if category.is_some() {
        push_unknown_or_inspected(items, node, category);
        return;
    }
    if let Some(inspection) = &node.inspection {
        if inspection.locked || inspection.failed {
            push_unknown_or_inspected(items, node, None);
            return;
        }
        if inspection.video_count > 0 {
            push_unknown_or_inspected(items, node, None);
            return;
        }
        if !node.children.is_empty()
            && node
                .children
                .iter()
                .any(|child| subtree_has_recognized(nodes, *child))
        {
            for child in &node.children {
                emit_node(nodes, *child, items);
            }
            return;
        }
    }
    push_unknown_or_inspected(items, node, None);
}

/// Suggests library folders using breadth-first traversal (up to four
/// concurrent list calls) with at most two levels below a source root (three
/// below a whole-server SMB root), within 40 list calls or 8 seconds.
pub async fn suggest_folders_with_fs(
    fs: Arc<dyn FileSystem>,
    smb_whole_server: bool,
    clock: Arc<dyn Clock>,
) -> FolderSuggestions {
    suggest_folders_with_options(fs, smb_whole_server, clock, None, true, None).await
}

pub(crate) async fn suggest_folders_with_options(
    fs: Arc<dyn FileSystem>,
    smb_whole_server: bool,
    clock: Arc<dyn Clock>,
    account: Option<String>,
    unauthorized_is_locked: bool,
    root_name: Option<String>,
) -> FolderSuggestions {
    let deadline = clock.now_monotonic() + SUGGEST_BUDGET;
    let max_depth = if smb_whole_server { 3usize } else { 2usize };
    let mut calls = 1usize;
    let mut budget_exhausted = false;
    let mut failed = false;

    let (root_inspection, root_timed_out) = inspect_folder(
        &fs,
        "",
        account.as_deref(),
        deadline,
        &clock,
        unauthorized_is_locked,
    )
    .await;
    if root_timed_out {
        budget_exhausted = true;
    }
    if root_inspection.failed || root_inspection.locked {
        failed = true;
    }
    let root_depth = if smb_whole_server { 0 } else { 1 };
    let mut nodes: Vec<Node> = vec![Node {
        path: String::new(),
        name: String::new(),
        depth: 0,
        inspection: Some(root_inspection),
        children: Vec::new(),
    }];
    let mut root_children = Vec::new();
    let root_folders = nodes[0]
        .inspection
        .as_ref()
        .map(|root| root.folders.clone())
        .unwrap_or_default();
    for folder in root_folders {
        let index = nodes.len();
        nodes.push(Node {
            path: folder.path,
            name: folder.name,
            depth: root_depth,
            inspection: None,
            children: Vec::new(),
        });
        root_children.push(index);
    }
    nodes[0].children = root_children.clone();
    let mut level = root_children;

    while !level.is_empty() && !budget_exhausted {
        let mut next_level = Vec::new();
        let mut cursor = 0usize;
        while cursor < level.len() {
            if budget_exhausted || calls >= MAX_LIST_CALLS || clock.now_monotonic() >= deadline {
                budget_exhausted = true;
                break;
            }
            let mut batch = Vec::new();
            while cursor < level.len() && batch.len() < CONCURRENT_LISTS {
                if calls >= MAX_LIST_CALLS || clock.now_monotonic() >= deadline {
                    budget_exhausted = true;
                    break;
                }
                let node_index = level[cursor];
                cursor += 1;
                calls += 1;
                batch.push(node_index);
            }
            if batch.is_empty() {
                break;
            }
            let mut handles = Vec::with_capacity(batch.len());
            for node_index in batch {
                let fs = Arc::clone(&fs);
                let clock = Arc::clone(&clock);
                let account = account.clone();
                let path = nodes[node_index].path.clone();
                handles.push(tokio::spawn(async move {
                    let (inspection, timed_out) = inspect_folder(
                        &fs,
                        &path,
                        account.as_deref(),
                        deadline,
                        &clock,
                        unauthorized_is_locked,
                    )
                    .await;
                    (node_index, inspection, timed_out)
                }));
            }
            for handle in handles {
                let (node_index, inspection, timed_out) = match handle.await {
                    Ok(result) => result,
                    Err(_) => {
                        failed = true;
                        continue;
                    }
                };
                if timed_out {
                    budget_exhausted = true;
                }
                if inspection.failed {
                    failed = true;
                }
                let folder_count = inspection.folders.len();
                let can_descend = !inspection.failed
                    && !inspection.locked
                    && inspection.video_count == 0
                    && classify_folder(&nodes[node_index].name).is_none()
                    && nodes[node_index].depth < max_depth
                    && folder_count > 0;
                let children_source = if can_descend {
                    inspection.folders.clone()
                } else {
                    Vec::new()
                };
                nodes[node_index].inspection = Some(inspection);
                if !children_source.is_empty() {
                    let child_depth = nodes[node_index].depth + 1;
                    let mut children = Vec::with_capacity(children_source.len());
                    for folder in children_source {
                        let child_index = nodes.len();
                        nodes.push(Node {
                            path: folder.path,
                            name: folder.name,
                            depth: child_depth,
                            inspection: None,
                            children: Vec::new(),
                        });
                        children.push(child_index);
                    }
                    nodes[node_index].children = children.clone();
                    next_level.extend(children);
                }
            }
            if budget_exhausted {
                break;
            }
        }
        level = next_level;
    }

    let mut items = Vec::new();
    let root_inspection = nodes[0].inspection.as_ref();
    let root_videos = root_inspection.map_or(0, |inspection| inspection.video_count);
    let recognized_child = nodes[0]
        .children
        .iter()
        .any(|child| classify_folder(&nodes[*child].name).is_some());
    let checked_children: Vec<&Inspection> = nodes[0]
        .children
        .iter()
        .filter_map(|child| nodes[*child].inspection.as_ref())
        .filter(|inspection| !inspection.failed && !inspection.locked)
        .collect();
    let qualifying_children = nodes[0]
        .children
        .iter()
        .filter_map(|child| {
            let inspection = nodes[*child].inspection.as_ref()?;
            if inspection.failed || inspection.locked {
                return None;
            }
            let qualifies = inspection.video_count > 0
                || is_disc_or_season_folder(&nodes[*child].name)
                || inspection
                    .folders
                    .iter()
                    .any(|folder| is_disc_or_season_folder(&folder.name));
            Some(qualifies)
        })
        .filter(|qualifies| *qualifies)
        .count();
    let root_category = library_category(root_name.as_deref().and_then(classify_folder));
    let root_name_value = root_name.unwrap_or_default();
    let push_root =
        |items: &mut Vec<SuggestedFolder>, name: &str, selected: bool, kind: Option<FolderKind>| {
            let inspection =
                root_inspection.filter(|inspection| !inspection.failed && !inspection.locked);
            items.push(SuggestedFolder {
                path: String::new(),
                name: name.to_string(),
                kind,
                selected,
                is_root: true,
                locked: root_inspection.is_some_and(|inspection| inspection.locked),
                subfolder_count: inspection.map_or(0, |inspection| inspection.subfolder_count),
                video_count: inspection.map_or(0, |inspection| inspection.video_count),
                photo_count: inspection.map_or(0, |inspection| inspection.photo_count),
                counts_known: inspection.is_some(),
            });
        };
    let root_only_kind = if let Some(category) = root_category {
        Some(category_kind(category).1.unwrap_or(FolderKind::Auto))
    } else if !recognized_child
        && (root_videos > 0
            || (!checked_children.is_empty()
                && qualifying_children * 5 >= checked_children.len() * 3))
    {
        Some(FolderKind::Auto)
    } else {
        None
    };
    if !smb_whole_server && root_only_kind.is_some() {
        let kind = root_only_kind;
        let from_name = root_category.is_some();
        push_root(
            &mut items,
            &root_name_value,
            true,
            if from_name {
                kind
            } else {
                Some(FolderKind::Auto)
            },
        );
    } else {
        for child in &nodes[0].children {
            emit_node(&nodes, *child, &mut items);
        }
        if !smb_whole_server {
            push_root(
                &mut items,
                &root_name_value,
                false,
                if root_videos > 0 {
                    Some(FolderKind::Auto)
                } else {
                    None
                },
            );
        }
    }
    let complete = !budget_exhausted && !failed;
    let listed = nodes
        .into_iter()
        .filter_map(|node| {
            let inspection = node.inspection?;
            let looked = inspection.seen_all || !inspection.seen.is_empty();
            looked.then_some(ListedFolder {
                path: node.path,
                entries: inspection.seen,
                complete: inspection.seen_all,
            })
        })
        .collect();
    FolderSuggestions {
        items,
        complete,
        listed,
    }
}

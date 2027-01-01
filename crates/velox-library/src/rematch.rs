//! Fixing what files were recognized as: searching, checking episode numbers
//! and applying the user's choice. Details are fetched first and written in
//! one transaction, so a failed fetch changes nothing.

mod episodes;

pub use episodes::{EditError, EpisodeEdit, EpisodeRow, EpisodeTable, RowProblem};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;
use tokio::task::JoinSet;
use tokio::time::{timeout_at, Instant};
use velox_metadata::{parse_folder, Numbering, ParsedMedia, TmdbClient, TmdbConfig, TmdbError};
use velox_model::library::{
    EpisodeScrape, FileDetail, FolderKind, SeasonScrape, ShowFile, ShowScrape, SourceKind,
};
use velox_storage::{CustomFilm, Rematch, RematchUndo, StorageError, VeloxDatabase};

/// Search hits that get their season counts looked up.
const SEASON_LOOKUPS: usize = 8;
/// How long a search waits for all of them.
const SEASON_WAIT: Duration = Duration::from_secs(2);
/// Seasons fetched together when a show is applied.
const SEASON_FETCHES: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum RematchError {
    #[error("the metadata service cannot be reached")]
    Unreachable,
    #[error("no metadata key is set")]
    NoKey,
    #[error("the metadata key was not accepted")]
    BadKey,
    #[error("not found")]
    NotFound,
    #[error("items from a media server are changed on the server")]
    NotEditable,
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Storage(StorageError),
}

impl From<StorageError> for RematchError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::NotFound { .. } => RematchError::NotFound,
            other => RematchError::Storage(other),
        }
    }
}

impl From<TmdbError> for RematchError {
    fn from(error: TmdbError) -> Self {
        match error {
            TmdbError::MissingCredential => RematchError::NoKey,
            TmdbError::Unauthorized => RematchError::BadKey,
            TmdbError::NotFound => RematchError::NotFound,
            _ => RematchError::Unreachable,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub tmdb_id: u64,
    pub movie: bool,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    /// Regular seasons of a show, when known.
    pub seasons: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SearchOutcome {
    /// Nothing was typed.
    Idle,
    Results(Vec<Candidate>),
    NoResults,
    NoSuchId {
        id: u64,
    },
    Unreachable,
    NoKey,
    BadKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    Valid,
    Invalid,
    Unreachable,
}

/// Tries a key without changing the one in use.
pub async fn check_key(config: TmdbConfig) -> KeyCheck {
    let client = match TmdbClient::new(config) {
        Ok(client) => client,
        Err(_) => return KeyCheck::Invalid,
    };
    match client.search_movie("a", None).await {
        Ok(_) => KeyCheck::Valid,
        Err(TmdbError::Unauthorized | TmdbError::MissingCredential) => KeyCheck::Invalid,
        Err(_) => KeyCheck::Unreachable,
    }
}

/// Reads an id out of a database link, `#123` or a long number.
fn typed_id(text: &str, movie: bool) -> Option<(u64, bool)> {
    let leading = |rest: &str| {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u64>().ok()
    };
    if let Some((_, path)) = text.split_once("themoviedb.org/") {
        for (prefix, is_movie) in [("movie/", true), ("tv/", false)] {
            if let Some((_, rest)) = path.split_once(prefix) {
                return leading(rest).map(|id| (id, is_movie));
            }
        }
        return None;
    }
    let (number, marked) = match text.strip_prefix('#') {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    // Short bare numbers are titles more often than ids.
    if number.is_empty()
        || !number.bytes().all(|b| b.is_ascii_digit())
        || (!marked && number.len() < 5)
    {
        return None;
    }
    number.parse().ok().map(|id| (id, movie))
}

fn release_year(date: Option<&str>) -> Option<u16> {
    date?.get(..4)?.parse().ok()
}

fn filled(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

async fn by_id(client: &TmdbClient, id: u64, movie: bool) -> Result<Candidate, TmdbError> {
    if movie {
        let details = client.movie_details(id).await?;
        Ok(Candidate {
            tmdb_id: id,
            movie: true,
            title: details.title.unwrap_or_default(),
            original_title: filled(details.original_title),
            year: release_year(details.release_date.as_deref()),
            overview: filled(details.overview),
            poster_path: filled(details.poster_path),
            seasons: Vec::new(),
        })
    } else {
        let details = client.tv_details(id).await?;
        let seasons = details
            .seasons
            .iter()
            .filter(|season| season.season_number > 0)
            .map(|season| (season.season_number, season.episode_count.unwrap_or(0)))
            .collect();
        Ok(Candidate {
            tmdb_id: id,
            movie: false,
            title: details.name.unwrap_or_default(),
            original_title: filled(details.original_name),
            year: release_year(details.first_air_date.as_deref()),
            overview: filled(details.overview),
            poster_path: filled(details.poster_path),
            seasons,
        })
    }
}

fn failed(error: TmdbError, id: Option<u64>) -> SearchOutcome {
    match (error, id) {
        (TmdbError::NotFound, Some(id)) => SearchOutcome::NoSuchId { id },
        (TmdbError::NotFound, None) => SearchOutcome::NoResults,
        (TmdbError::MissingCredential, _) => SearchOutcome::NoKey,
        (TmdbError::Unauthorized, _) => SearchOutcome::BadKey,
        _ => SearchOutcome::Unreachable,
    }
}

/// Searches by title and year, or looks up an id or link.
pub async fn search(
    client: Option<&TmdbClient>,
    text: &str,
    year: Option<u16>,
    movie: bool,
) -> SearchOutcome {
    let text = text.trim();
    if text.is_empty() {
        return SearchOutcome::Idle;
    }
    let Some(client) = client else {
        return SearchOutcome::NoKey;
    };
    if let Some((id, movie)) = typed_id(text, movie) {
        return match by_id(client, id, movie).await {
            Ok(candidate) => SearchOutcome::Results(vec![candidate]),
            Err(error) => failed(error, Some(id)),
        };
    }
    let found = if movie {
        client.search_movie(text, year).await
    } else {
        client.search_tv(text, year).await
    };
    let found = match found {
        Ok(found) if found.is_empty() => return SearchOutcome::NoResults,
        Ok(found) => found,
        Err(error) => return failed(error, None),
    };
    let mut candidates = Vec::with_capacity(found.len());
    for hit in found {
        candidates.push(Candidate {
            tmdb_id: hit.id,
            movie,
            title: hit.title,
            original_title: filled(hit.original_title),
            year: hit.year,
            overview: filled(hit.overview),
            poster_path: filled(hit.poster_path),
            seasons: Vec::new(),
        });
    }
    if !movie {
        add_seasons(client, &mut candidates).await;
    }
    SearchOutcome::Results(candidates)
}

/// Looks up the season counts of the first shows together. Those that do not
/// answer in time are listed without them.
async fn add_seasons(client: &TmdbClient, candidates: &mut [Candidate]) {
    let mut lookups = JoinSet::new();
    for (index, candidate) in candidates.iter().enumerate().take(SEASON_LOOKUPS) {
        let (client, id) = (client.clone(), candidate.tmdb_id);
        lookups.spawn(async move { (index, by_id(&client, id, false).await) });
    }
    let deadline = Instant::now() + SEASON_WAIT;
    while let Ok(Some(joined)) = timeout_at(deadline, lookups.join_next()).await {
        if let Ok((index, Ok(details))) = joined {
            candidates[index].seasons = details.seasons;
        }
    }
}

/// Whether a value is a poster path as the metadata service hands them out.
pub fn is_poster_path(path: &str) -> bool {
    path.len() > 1
        && path.starts_with('/')
        && !path.contains("..")
        && !path.contains("//")
        && !path.contains(['?', '#', '\\'])
}

fn is_server(kind: SourceKind) -> bool {
    matches!(
        kind,
        SourceKind::Jellyfin | SourceKind::Emby | SourceKind::Plex
    )
}

/// The chosen files the user may change, and how many belong to a server.
fn editable_files(
    db: &VeloxDatabase,
    file_ids: &[u64],
) -> Result<(Vec<FileDetail>, u32), RematchError> {
    if file_ids.is_empty() {
        return Err(RematchError::Invalid("no files were chosen".into()));
    }
    let mut kinds = HashMap::new();
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let mut server = 0;
    for &id in file_ids {
        if !seen.insert(id) {
            continue;
        }
        let detail = db.get_file_detail(id)?.ok_or(RematchError::NotFound)?;
        let source_id = detail.file.source_id;
        let kind = match kinds.get(&source_id) {
            Some(kind) => *kind,
            None => {
                let kind = db
                    .get_source(source_id)?
                    .ok_or(RematchError::NotFound)?
                    .kind;
                kinds.insert(source_id, kind);
                kind
            }
        };
        if is_server(kind) {
            server += 1;
        } else {
            files.push(detail);
        }
    }
    if files.is_empty() {
        return Err(RematchError::NotEditable);
    }
    Ok((files, server))
}

/// Reads each file name together with the others in its folder.
fn parse_files(files: &[FileDetail], kind: FolderKind) -> HashMap<u64, ParsedMedia> {
    let mut folders: BTreeMap<(u64, &str), Vec<&FileDetail>> = BTreeMap::new();
    for file in files {
        folders
            .entry((file.file.source_id, file.folder.as_str()))
            .or_default()
            .push(file);
    }
    let mut parsed = HashMap::new();
    for ((_, folder), group) in folders {
        let names: Vec<&str> = group.iter().map(|file| file.file_name.as_str()).collect();
        let together = parse_folder(folder, &names, kind);
        if together.len() == group.len() {
            parsed.extend(group.iter().map(|file| file.file.id).zip(together));
            continue;
        }
        for file in group {
            if let Some(one) = parse_folder(folder, &[file.file_name.as_str()], kind).pop() {
                parsed.insert(file.file.id, one);
            }
        }
    }
    parsed
}

/// Title and year to search for, read from a file name.
pub(crate) fn guess_from_file(folder: &str, file_name: &str) -> (String, Option<u16>) {
    let parsed = parse_folder(folder, &[file_name], FolderKind::Movie).pop();
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    match parsed {
        Some(parsed) if !parsed.display_name.trim().is_empty() => {
            (parsed.display_name, parsed.year)
        }
        other => (stem.to_string(), other.and_then(|parsed| parsed.year)),
    }
}

fn movie_links(
    db: &VeloxDatabase,
    files: &[FileDetail],
) -> Result<Vec<(u64, Option<u32>)>, RematchError> {
    let ids: Vec<u64> = files.iter().map(|file| file.file.id).collect();
    let current = db.movie_parts(&ids)?;
    let parsed = parse_files(files, FolderKind::Movie);
    Ok(ids
        .into_iter()
        .map(|id| {
            let part = current
                .get(&id)
                .copied()
                .unwrap_or_else(|| parsed.get(&id).and_then(|parsed| parsed.part));
            (id, part)
        })
        .collect())
}

/// Makes the files one film from the metadata service.
pub async fn apply_movie(
    db: &VeloxDatabase,
    client: Option<&TmdbClient>,
    file_ids: &[u64],
    tmdb_id: u64,
) -> Result<RematchUndo, RematchError> {
    let (files, _) = editable_files(db, file_ids)?;
    let client = client.ok_or(RematchError::NoKey)?;
    let scrape = client.scrape_movie(tmdb_id).await?;
    let files = movie_links(db, &files)?;
    Ok(db.rematch(&Rematch::Movie {
        files,
        scrape: Box::new(scrape),
    })?)
}

/// The starting table for giving files to a show.
pub async fn episode_table(
    db: &VeloxDatabase,
    client: Option<&TmdbClient>,
    file_ids: &[u64],
    tmdb_id: u64,
) -> Result<EpisodeTable, RematchError> {
    let (files, _) = editable_files(db, file_ids)?;
    let client = client.ok_or(RematchError::NoKey)?;
    let show = client.library_show(tmdb_id).await?;
    let seasons: Vec<(u32, u32)> = show
        .seasons
        .iter()
        .map(|season| (season.season_number, season.episode_count))
        .collect();
    let ids: Vec<u64> = files.iter().map(|file| file.file.id).collect();
    let linked = db.episodes_in_show(&ids, tmdb_id)?;
    let parsed = parse_files(&files, FolderKind::Show);
    let first_season = seasons
        .iter()
        .map(|(season, _)| *season)
        .filter(|season| *season > 0)
        .min()
        .unwrap_or(1);
    let rows = files
        .iter()
        .map(|file| {
            let id = file.file.id;
            let (mut season, mut episodes, mut special) = (first_season, Vec::new(), false);
            let mut special_number = None;
            match parsed.get(&id).map(|parsed| &parsed.numbering) {
                Some(Numbering::Season {
                    season: 0,
                    episodes: numbers,
                    ..
                }) => {
                    special = true;
                    special_number = numbers.first().copied();
                }
                Some(Numbering::Season {
                    season: named,
                    episodes: numbers,
                    ..
                }) => {
                    season = *named;
                    episodes = numbers.clone();
                }
                Some(Numbering::Running { episodes: numbers }) => episodes = numbers.clone(),
                Some(Numbering::Special { number, .. }) => {
                    special = true;
                    special_number = *number;
                }
                _ => {}
            }
            let here = linked.get(&id);
            if let Some(spots) = here {
                // What it is linked to now beats what its name says.
                let spot = spots[0];
                special = spot.0 == 0;
                special_number = special.then_some(spot.1);
                season = if special { first_season } else { spot.0 };
                episodes = spots
                    .iter()
                    .filter(|other| !special && other.0 == spot.0)
                    .map(|other| other.1)
                    .collect();
            }
            let first = episodes.iter().copied().min().filter(|n| *n > 0);
            let last = episodes.iter().copied().max();
            EpisodeRow {
                file_id: id,
                file_name: file.file_name.clone(),
                season,
                episode: first,
                last_episode: last.filter(|last| first.is_some_and(|first| *last > first)),
                special,
                special_number: special_number.filter(|n| *n > 0),
                excluded: false,
                converted_from: None,
                linked: here.map(|spots| spots[0]),
                problem: None,
            }
        })
        .collect();
    Ok(EpisodeTable::new(&seasons, rows))
}

/// Gives every row that is ready to its episode. The others stay as they are.
pub async fn apply_show(
    db: &VeloxDatabase,
    client: Option<&TmdbClient>,
    tmdb_id: u64,
    rows: &[EpisodeRow],
) -> Result<RematchUndo, RematchError> {
    let ids: Vec<u64> = rows.iter().map(|row| row.file_id).collect();
    let (files, _) = editable_files(db, &ids)?;
    let client = client.ok_or(RematchError::NoKey)?;
    let editable: HashSet<u64> = files.iter().map(|file| file.file.id).collect();
    let show = client.library_show(tmdb_id).await?;
    let table = EpisodeTable::new(
        &show
            .seasons
            .iter()
            .map(|season| (season.season_number, season.episode_count))
            .collect::<Vec<_>>(),
        rows.to_vec(),
    );
    let ready: Vec<&EpisodeRow> = table
        .rows
        .iter()
        .filter(|row| row.ready() && editable.contains(&row.file_id))
        .collect();
    if ready.is_empty() {
        return Err(RematchError::Invalid("no file has an episode".into()));
    }
    // Numbered specials go where they say. The others are placed after every
    // special that exists, so that none lands on another file or takes the
    // details of an episode it is not.
    let mut links = Vec::new();
    let mut numbered = Vec::new();
    let mut unnumbered = Vec::new();
    for row in ready {
        match (row.special, row.special_number, row.episode) {
            (true, Some(number), _) => numbered.push((row.file_id, number)),
            (true, None, _) => unnumbered.push(row.file_id),
            (false, _, Some(first)) => links.push(ShowFile {
                file_id: row.file_id,
                season_number: row.season,
                episode_numbers: (first..=row.last_episode.unwrap_or(first).max(first)).collect(),
            }),
            (false, _, None) => {}
        }
    }
    let changed: Vec<u64> = links
        .iter()
        .map(|link| link.file_id)
        .chain(numbered.iter().map(|(id, _)| *id))
        .chain(unnumbered.iter().copied())
        .collect();
    let described = show
        .seasons
        .iter()
        .filter(|season| season.season_number == 0)
        .map(|season| season.episode_count)
        .max()
        .unwrap_or(0);
    let mut last = numbered
        .iter()
        .map(|(_, number)| *number)
        .max()
        .unwrap_or(0)
        .max(described);
    if !unnumbered.is_empty() {
        last = last.max(db.last_special(tmdb_id, &changed)?);
    }
    for file_id in unnumbered {
        last += 1;
        numbered.push((file_id, last));
    }
    let titles = parse_files(&files, FolderKind::Show);
    let mut special_titles = Vec::new();
    for (file_id, number) in numbered {
        if let Some(file) = files.iter().find(|file| file.file.id == file_id) {
            special_titles.push((
                number,
                special_title(file, titles.get(&file_id), &show.scrape),
            ));
        }
        links.push(ShowFile {
            file_id,
            season_number: 0,
            episode_numbers: vec![number],
        });
    }

    let mut wanted: BTreeMap<u32, HashSet<u32>> = BTreeMap::new();
    for link in &links {
        wanted
            .entry(link.season_number)
            .or_default()
            .extend(link.episode_numbers.iter().copied());
    }
    let seasons = fetch_seasons(client, tmdb_id, wanted).await?;
    Ok(db.rematch(&Rematch::Show {
        files: links,
        scrape: Box::new(show.scrape),
        seasons,
        special_titles,
    })?)
}

/// What to call a special the metadata may not know: the label in its name,
/// else the tidied name. The file name is used when the tidied one only says
/// the show, or was taken from the folder and so would not tell files apart.
fn special_title(file: &FileDetail, parsed: Option<&ParsedMedia>, show: &ShowScrape) -> String {
    let stem = file
        .file_name
        .rsplit_once('.')
        .map_or(file.file_name.as_str(), |(stem, _)| stem);
    if let Some(Numbering::Special { label, .. }) = parsed.map(|parsed| &parsed.numbering) {
        if !label.trim().is_empty() {
            return label.trim().to_string();
        }
    }
    let name = parsed.map_or("", |parsed| parsed.display_name.trim());
    let letters = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let from_file = letters(stem).contains(&letters(name));
    let says_show = [Some(&show.title), show.original_title.as_ref()]
        .into_iter()
        .flatten()
        .any(|title| letters(title) == letters(name));
    if name.is_empty() || says_show || !from_file {
        stem.to_string()
    } else {
        name.to_string()
    }
}

/// Fetches the wanted episodes of each season, a few seasons at a time. One
/// failure fails them all.
async fn fetch_seasons(
    client: &TmdbClient,
    tmdb_id: u64,
    wanted: BTreeMap<u32, HashSet<u32>>,
) -> Result<Vec<(SeasonScrape, Vec<EpisodeScrape>)>, RematchError> {
    let mut waiting = wanted.into_iter();
    let mut running = JoinSet::new();
    let mut found = Vec::new();
    loop {
        while running.len() < SEASON_FETCHES {
            let Some((number, episodes)) = waiting.next() else {
                break;
            };
            let client = client.clone();
            running.spawn(async move {
                (
                    number,
                    episodes,
                    client.library_season(tmdb_id, number).await,
                )
            });
        }
        let Some(joined) = running.join_next().await else {
            break;
        };
        let (number, episodes, result) = joined.map_err(|_| RematchError::Unreachable)?;
        match result {
            Ok(season) => found.push((
                season.season,
                season
                    .episodes
                    .into_iter()
                    .filter(|episode| episodes.contains(&episode.episode_number))
                    .map(|episode| episode.scrape)
                    .collect(),
            )),
            // Many shows have no list of specials.
            Err(TmdbError::NotFound) if number == 0 => {}
            Err(error) => return Err(error.into()),
        }
    }
    found.sort_by_key(|(season, _): &(SeasonScrape, _)| season.season_number);
    Ok(found)
}

/// Makes the files one film the user described.
pub fn apply_custom(
    db: &VeloxDatabase,
    file_ids: &[u64],
    film: CustomFilm,
) -> Result<RematchUndo, RematchError> {
    if film.title.trim().is_empty() {
        return Err(RematchError::Invalid("a title is needed".into()));
    }
    let (files, _) = editable_files(db, file_ids)?;
    let files = movie_links(db, &files)?;
    Ok(db.rematch(&Rematch::Custom { files, film })?)
}

/// Moves files out of a film into a new one. The film keeps at least one.
pub fn split(
    db: &VeloxDatabase,
    movie_id: u64,
    file_ids: &[u64],
) -> Result<RematchUndo, RematchError> {
    let (files, _) = editable_files(db, file_ids)?;
    let chosen: HashSet<u64> = files.iter().map(|file| file.file.id).collect();
    let all = db.matched_files(true, movie_id)?;
    if !chosen
        .iter()
        .all(|id| all.iter().any(|file| file.file_id == *id))
    {
        return Err(RematchError::Invalid(
            "the files are not in this film".into(),
        ));
    }
    if chosen.len() >= all.len() {
        return Err(RematchError::Invalid("one file has to stay".into()));
    }
    let first = &files[0];
    let (title, year) = guess_from_file(&first.folder, &first.file_name);
    Ok(db.rematch(&Rematch::Split {
        movie_id,
        file_ids: files.iter().map(|file| file.file.id).collect(),
        title,
        year,
    })?)
}

/// Lets scans decide about the files again.
pub fn restore_auto(db: &VeloxDatabase, file_ids: &[u64]) -> Result<RematchUndo, RematchError> {
    let (files, _) = editable_files(db, file_ids)?;
    Ok(db.rematch(&Rematch::RestoreAuto {
        file_ids: files.iter().map(|file| file.file.id).collect(),
    })?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentFile {
    pub file_id: u64,
    pub file_name: String,
    pub size_bytes: u64,
    pub duration_ms: Option<u64>,
    pub episode: Option<(u32, u32)>,
    /// Its year or running time differs a lot from the others.
    pub odd: bool,
    /// False for a media server's file.
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentMatch {
    pub movie: bool,
    pub id: u64,
    pub tmdb_id: Option<u64>,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    /// The user chose it.
    pub manual: bool,
    /// False when every file belongs to a media server.
    pub editable: bool,
    pub server_files: u32,
    pub files: Vec<CurrentFile>,
}

/// What a movie or show in the library was recognized as.
pub fn current_match(
    db: &VeloxDatabase,
    movie: bool,
    id: u64,
) -> Result<CurrentMatch, RematchError> {
    let (tmdb_id, title, original_title, year, status, runtime_ms) = if movie {
        let item = db.get_movie(id)?.ok_or(RematchError::NotFound)?;
        (
            item.tmdb_id,
            item.title,
            item.original_title,
            item.year,
            item.match_status,
            item.runtime_ms,
        )
    } else {
        let item = db.get_show(id)?.ok_or(RematchError::NotFound)?;
        (
            item.tmdb_id,
            item.title,
            item.original_title,
            item.year,
            item.match_status,
            None,
        )
    };
    let mut seen = HashSet::new();
    let mut matched = db.matched_files(movie, id)?;
    matched.retain(|file| seen.insert(file.file_id));
    let mut files = Vec::new();
    let mut details = Vec::new();
    let mut kinds = HashMap::new();
    for entry in &matched {
        let Some(detail) = db.get_file_detail(entry.file_id)? else {
            continue;
        };
        let source_id = detail.file.source_id;
        if let std::collections::hash_map::Entry::Vacant(slot) = kinds.entry(source_id) {
            let source = db.get_source(source_id)?.ok_or(RematchError::NotFound)?;
            slot.insert(source.kind);
        }
        files.push(CurrentFile {
            file_id: entry.file_id,
            file_name: detail.file_name.clone(),
            size_bytes: detail.file.metadata.size_bytes,
            duration_ms: detail.file.metadata.duration_ms,
            episode: entry.episode,
            odd: false,
            editable: !is_server(kinds[&source_id]),
        });
        details.push(detail);
    }
    if movie && files.len() > 1 {
        let mut durations: Vec<u64> = files.iter().filter_map(|file| file.duration_ms).collect();
        durations.sort_unstable();
        let usual = runtime_ms.or_else(|| durations.get(durations.len() / 2).copied());
        let parsed = parse_files(&details, FolderKind::Movie);
        for file in &mut files {
            let named = parsed.get(&file.file_id);
            let other_year = matches!(
                (named.and_then(|parsed| parsed.year), year),
                (Some(a), Some(b)) if a.abs_diff(b) > 1
            );
            // A part of a film is meant to be shorter than the whole.
            let other_length = named.is_none_or(|parsed| parsed.part.is_none())
                && matches!(
                    (file.duration_ms, usual),
                    (Some(a), Some(b)) if b > 0 && a.abs_diff(b) * 100 > b * 15
                );
            file.odd = other_year || other_length;
        }
    }
    let server_files = files.iter().filter(|file| !file.editable).count() as u32;
    Ok(CurrentMatch {
        movie,
        id,
        tmdb_id,
        title,
        original_title,
        year,
        manual: status == velox_model::library::MatchStatus::Manual,
        editable: files.iter().any(|file| file.editable),
        server_files,
        files,
    })
}

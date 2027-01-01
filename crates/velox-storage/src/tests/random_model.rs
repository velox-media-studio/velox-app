use super::*;
use crate::FinishScanOptions;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use velox_model::library::{
    resolution_bucket, AttachmentKind, ConfirmedMove, FileMatchState, FileTarget, FolderAttachment,
    ImageKind, ItemProgress, MatchOrigin, MatchStatus, MediaRef, PlayState, ResolutionBucket,
    WATCHED_PERCENT,
};
use velox_model::HdrFormat;

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(
            seed.wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407)
                | 1,
        )
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

#[derive(Clone)]
struct MSource {
    name: String,
    removed: bool,
}

#[derive(Clone)]
struct MFile {
    source_id: u64,
    locator: String,
    in_library: bool,
    seen: bool,
    missing: bool,
    size: u64,
    modified: Option<i64>,
    etag: Option<String>,
    duration_ms: Option<u64>,
    width: Option<u32>,
    height: Option<u32>,
    hdr: Option<HdrFormat>,
    match_state: FileMatchState,
}

#[derive(Clone)]
struct MMovie {
    title: String,
    original_title: Option<String>,
    year: Option<u16>,
    overview: Option<String>,
    tmdb_id: Option<u64>,
    imdb_id: Option<String>,
    match_status: MatchStatus,
    genres: Vec<String>,
}

impl MMovie {
    fn snapshot(&self) -> ManualSnapshot {
        ManualSnapshot {
            title: self.title.clone(),
            original_title: self.original_title.clone(),
            year: self.year,
            overview: self.overview.clone(),
            tmdb_id: self.tmdb_id,
            imdb_id: self.imdb_id.clone(),
            match_status: self.match_status,
            genres: self.genres.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManualSnapshot {
    title: String,
    original_title: Option<String>,
    year: Option<u16>,
    overview: Option<String>,
    tmdb_id: Option<u64>,
    imdb_id: Option<String>,
    match_status: MatchStatus,
    genres: Vec<String>,
}

#[derive(Clone)]
struct MShow {
    year: Option<u16>,
    genres: Vec<String>,
}

#[derive(Clone)]
struct MEpisode {
    show_id: u64,
    season_id: u64,
    season_number: u32,
}

#[derive(Clone)]
struct MSeason {
    show_id: u64,
}

#[derive(Clone)]
struct MImage {
    owner: MediaRef,
    kind: ImageKind,
    remote_url: Option<String>,
    local_path: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    size_bytes: u64,
    last_used_at_epoch_sec: i64,
    user_generated: bool,
}

#[derive(Default)]
struct Model {
    sources: BTreeMap<u64, MSource>,
    files: BTreeMap<u64, MFile>,
    play: BTreeMap<u64, PlayState>,
    movies: BTreeMap<u64, MMovie>,
    manual_movies: BTreeMap<u64, ManualSnapshot>,
    shows: BTreeMap<u64, MShow>,
    seasons: BTreeMap<u64, MSeason>,
    episodes: BTreeMap<u64, MEpisode>,
    movie_links: BTreeMap<u64, u64>,
    episode_links: BTreeMap<u64, BTreeSet<u64>>,
    images: BTreeMap<u64, MImage>,
    attachments: BTreeMap<(u64, String), Vec<FolderAttachment>>,
    next_movie_key: u64,
    next_tmdb: u64,
}

impl Model {
    fn find_file_id(&self, source_id: u64, locator: &str) -> Option<u64> {
        self.files
            .iter()
            .find(|(_, file)| file.source_id == source_id && file.locator == locator)
            .map(|(id, _)| *id)
    }

    fn active_source_ids(&self) -> Vec<u64> {
        self.sources
            .iter()
            .filter(|(_, source)| !source.removed)
            .map(|(id, _)| *id)
            .collect()
    }

    fn visible_file(&self, file_id: u64) -> bool {
        let Some(file) = self.files.get(&file_id) else {
            return false;
        };
        if !file.in_library || file.missing {
            return false;
        }
        self.sources
            .get(&file.source_id)
            .is_some_and(|source| !source.removed)
    }

    fn files_for_movie(&self, movie_id: u64) -> Vec<u64> {
        self.movie_links
            .iter()
            .filter(|(_, linked)| **linked == movie_id)
            .map(|(file_id, _)| *file_id)
            .collect()
    }

    fn files_for_episode(&self, episode_id: u64) -> Vec<u64> {
        self.episode_links
            .iter()
            .filter(|(_, episodes)| episodes.contains(&episode_id))
            .map(|(file_id, _)| *file_id)
            .collect()
    }

    fn files_for_show(&self, show_id: u64) -> Vec<u64> {
        let mut files = BTreeSet::new();
        for (file_id, episodes) in &self.episode_links {
            if episodes.iter().any(|episode_id| {
                self.episodes
                    .get(episode_id)
                    .is_some_and(|episode| episode.show_id == show_id)
            }) {
                files.insert(*file_id);
            }
        }
        files.into_iter().collect()
    }

    fn files_for_season(&self, show_id: u64, season_number: u32) -> Vec<u64> {
        let mut files = BTreeSet::new();
        for (file_id, episodes) in &self.episode_links {
            if episodes.iter().any(|episode_id| {
                self.episodes.get(episode_id).is_some_and(|episode| {
                    episode.show_id == show_id && episode.season_number == season_number
                })
            }) {
                files.insert(*file_id);
            }
        }
        files.into_iter().collect()
    }

    fn remove_images_for(&mut self, owner: MediaRef) {
        self.images.retain(|_, image| image.owner != owner);
    }

    fn apply_progress_model_mark(&mut self, file_ids: &[u64], watched: bool, now: i64) {
        for file_id in file_ids {
            if watched {
                let file_duration = self.files.get(file_id).and_then(|f| f.duration_ms);
                if let Some(state) = self.play.get_mut(file_id) {
                    state.position_ms = 0;
                    state.watched = true;
                    if state.duration_ms == 0 {
                        state.duration_ms = file_duration.unwrap_or(0);
                    }
                    state.updated_at_epoch_sec = now;
                } else if self.files.contains_key(file_id) {
                    self.play.insert(
                        *file_id,
                        PlayState {
                            file_id: *file_id,
                            position_ms: 0,
                            duration_ms: file_duration.unwrap_or(0),
                            watched: true,
                            last_played_at_epoch_sec: None,
                            updated_at_epoch_sec: now,
                            from_device: None,
                        },
                    );
                }
            } else {
                self.play.remove(file_id);
            }
        }
    }

    fn apply_progress_model_save(
        &mut self,
        file_id: u64,
        position_ms: u64,
        duration_ms: u64,
        now: i64,
    ) {
        let previous = self.play.get(&file_id).cloned();
        let effective_duration = if duration_ms > 0 {
            duration_ms
        } else {
            previous
                .as_ref()
                .map(|state| state.duration_ms)
                .unwrap_or(0)
        };
        let watched = previous.as_ref().is_some_and(|state| state.watched)
            || (effective_duration > 0
                && position_ms.saturating_mul(100)
                    >= effective_duration.saturating_mul(WATCHED_PERCENT));
        self.play.insert(
            file_id,
            PlayState {
                file_id,
                position_ms,
                duration_ms: effective_duration,
                watched,
                last_played_at_epoch_sec: Some(now),
                updated_at_epoch_sec: now,
                from_device: None,
            },
        );
    }

    fn apply_model_links(
        &mut self,
        files: &[u64],
        target: &FileTarget,
        origin: MatchOrigin,
    ) -> (Vec<u64>, Vec<u64>) {
        let mut seen = HashSet::new();
        let mut accepted = Vec::new();
        let mut skipped = Vec::new();
        for file_id in files {
            if !seen.insert(*file_id) {
                continue;
            }
            let Some(file) = self.files.get(file_id) else {
                skipped.push(*file_id);
                continue;
            };
            if origin == MatchOrigin::Auto && file.match_state == FileMatchState::Manual {
                skipped.push(*file_id);
                continue;
            }
            accepted.push(*file_id);
        }
        let target = match target {
            FileTarget::Episodes(ids) if ids.is_empty() => FileTarget::None,
            other => other.clone(),
        };
        let mut old_movies = BTreeSet::new();
        let mut old_episodes = BTreeSet::new();
        let mut old_shows = BTreeSet::new();
        let mut target_movies = BTreeSet::new();
        let mut target_episodes = BTreeSet::new();
        let mut target_shows = BTreeSet::new();
        match &target {
            FileTarget::Movie(id) => {
                target_movies.insert(*id);
            }
            FileTarget::Episodes(ids) => {
                for id in ids {
                    target_episodes.insert(*id);
                    if let Some(episode) = self.episodes.get(id) {
                        target_shows.insert(episode.show_id);
                    }
                }
            }
            FileTarget::None => {}
        }
        for file_id in &accepted {
            if let Some(movie_id) = self.movie_links.remove(file_id) {
                old_movies.insert(movie_id);
            }
            if let Some(episodes) = self.episode_links.remove(file_id) {
                for episode_id in episodes {
                    old_episodes.insert(episode_id);
                    if let Some(episode) = self.episodes.get(&episode_id) {
                        old_shows.insert(episode.show_id);
                    }
                }
            }
        }
        for file_id in &accepted {
            match &target {
                FileTarget::None => {}
                FileTarget::Movie(movie_id) => {
                    self.movie_links.insert(*file_id, *movie_id);
                }
                FileTarget::Episodes(ids) => {
                    let set: BTreeSet<u64> = ids.iter().copied().collect();
                    self.episode_links.insert(*file_id, set);
                }
            }
            if let Some(file) = self.files.get_mut(file_id) {
                file.match_state = match origin {
                    MatchOrigin::Manual => FileMatchState::Manual,
                    MatchOrigin::Auto => FileMatchState::Auto,
                };
            }
        }
        for movie_id in old_movies {
            if target_movies.contains(&movie_id)
                || self.movie_links.values().any(|id| *id == movie_id)
            {
                continue;
            }
            self.movies.remove(&movie_id);
            self.manual_movies.remove(&movie_id);
            self.remove_images_for(MediaRef::Movie(movie_id));
        }
        let old_episode_list: Vec<u64> = old_episodes.into_iter().collect();
        for episode_id in &old_episode_list {
            if target_episodes.contains(episode_id)
                || self
                    .episode_links
                    .values()
                    .any(|episodes| episodes.contains(episode_id))
            {
                continue;
            }
            self.episodes.remove(episode_id);
            self.remove_images_for(MediaRef::Episode(*episode_id));
        }
        let mut affected_shows = old_shows.clone();
        affected_shows.extend(target_shows.iter().copied());
        for show_id in old_shows {
            if target_shows.contains(&show_id) {
                continue;
            }
            let has_links = self.episode_links.values().any(|episodes| {
                episodes.iter().any(|episode_id| {
                    self.episodes
                        .get(episode_id)
                        .is_some_and(|episode| episode.show_id == show_id)
                })
            });
            if has_links || !self.shows.contains_key(&show_id) {
                continue;
            }
            self.remove_images_for(MediaRef::Show(show_id));
            let removed_seasons: Vec<u64> = self
                .seasons
                .iter()
                .filter(|(_, season)| season.show_id == show_id)
                .map(|(id, _)| *id)
                .collect();
            for season_id in removed_seasons {
                self.remove_images_for(MediaRef::Season(season_id));
                self.seasons.remove(&season_id);
            }
            let removed_episodes: Vec<u64> = self
                .episodes
                .iter()
                .filter(|(_, episode)| episode.show_id == show_id)
                .map(|(id, _)| *id)
                .collect();
            for episode_id in removed_episodes {
                self.remove_images_for(MediaRef::Episode(episode_id));
                self.episodes.remove(&episode_id);
            }
            self.shows.remove(&show_id);
        }
        for show_id in affected_shows {
            if !self.shows.contains_key(&show_id) {
                continue;
            }
            let empty_seasons: Vec<u64> = self
                .seasons
                .iter()
                .filter(|(season_id, season)| {
                    season.show_id == show_id
                        && !self
                            .episodes
                            .values()
                            .any(|episode| episode.season_id == **season_id)
                })
                .map(|(id, _)| *id)
                .collect();
            for season_id in empty_seasons {
                self.remove_images_for(MediaRef::Season(season_id));
                self.seasons.remove(&season_id);
            }
        }
        (accepted, skipped)
    }

    fn save_image_model(&mut self, image_id: u64, owner: MediaRef, input: &ImageInput, now: i64) {
        let still_empty = self
            .images
            .get(&image_id)
            .and_then(|image| image.local_path.clone());
        let existing_id = self
            .images
            .iter()
            .filter(|(_, image)| {
                image.owner == owner
                    && image.kind == input.kind
                    && image.remote_url == input.remote_url
                    && (input.remote_url.is_some() || image.local_path == input.local_path)
            })
            .map(|(id, _)| *id)
            .min();
        let target_id = existing_id.unwrap_or(image_id);
        if let Some(existing) = self.images.get_mut(&target_id) {
            existing.user_generated = input.kind == ImageKind::PauseFrame;
            existing.last_used_at_epoch_sec = input.last_used_at_epoch_sec.unwrap_or(now);
            if input.local_path.is_some() {
                existing.local_path = input.local_path.clone();
                existing.width = input.width;
                existing.height = input.height;
                existing.size_bytes = input.size_bytes;
            }
        } else {
            self.images.insert(
                target_id,
                MImage {
                    owner,
                    kind: input.kind,
                    remote_url: input.remote_url.clone(),
                    local_path: input.local_path.clone(),
                    width: input.width,
                    height: input.height,
                    size_bytes: input.size_bytes,
                    last_used_at_epoch_sec: input.last_used_at_epoch_sec.unwrap_or(now),
                    user_generated: input.kind == ImageKind::PauseFrame,
                },
            );
        }
        let _ = still_empty;
    }

    fn evict_images_model(&mut self, max_total_bytes: u64) -> (BTreeSet<String>, u64, u64) {
        let mut groups: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for (id, image) in &self.images {
            if let Some(path) = &image.local_path {
                groups.entry(path.clone()).or_default().push(*id);
            }
        }
        struct Group {
            path: String,
            size: u64,
            last_used: i64,
            first_id: u64,
            ids: Vec<u64>,
        }
        let mut evictable = Vec::new();
        for (path, ids) in groups {
            let all_evictable = ids.iter().all(|id| {
                let image = &self.images[id];
                !image.user_generated && image.remote_url.is_some()
            });
            if !all_evictable {
                continue;
            }
            let size = ids
                .iter()
                .map(|id| self.images[id].size_bytes)
                .max()
                .unwrap_or(0);
            let last_used = ids
                .iter()
                .map(|id| self.images[id].last_used_at_epoch_sec)
                .max()
                .unwrap_or(0);
            let first_id = ids.iter().copied().min().unwrap_or(0);
            evictable.push(Group {
                path,
                size,
                last_used,
                first_id,
                ids,
            });
        }
        evictable.sort_by_key(|group| (group.last_used, group.first_id));
        let mut total: u64 = evictable.iter().map(|group| group.size).sum();
        let mut paths = BTreeSet::new();
        let mut bytes = 0_u64;
        for group in evictable {
            if total <= max_total_bytes {
                break;
            }
            for id in &group.ids {
                if let Some(image) = self.images.get_mut(id) {
                    image.local_path = None;
                    image.size_bytes = 0;
                }
            }
            total = total.saturating_sub(group.size);
            paths.insert(group.path);
            bytes += group.size;
        }
        (paths, bytes, total)
    }
}

fn effectively_watched(state: &PlayState) -> bool {
    state.watched
        || (state.duration_ms > 0
            && state.position_ms.saturating_mul(100)
                >= state.duration_ms.saturating_mul(WATCHED_PERCENT))
}

fn expected_progress(model: &Model, file_ids: &[u64]) -> Option<ItemProgress> {
    let mut any_watched = false;
    let mut latest: Option<(Option<i64>, i64, u64, PlayState)> = None;
    for file_id in file_ids {
        let Some(state) = model.play.get(file_id) else {
            continue;
        };
        any_watched |= effectively_watched(state);
        let key = (
            state.last_played_at_epoch_sec,
            state.updated_at_epoch_sec,
            *file_id,
        );
        let replace = match &latest {
            None => true,
            Some((last, updated, fid, _)) => {
                let old_key = (last.unwrap_or(i64::MIN), *updated, *fid);
                let new_compare = (key.0.unwrap_or(i64::MIN), key.1, key.2);
                match (key.0.is_some(), last.is_some()) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => new_compare > old_key,
                }
            }
        };
        if replace {
            latest = Some((
                state.last_played_at_epoch_sec,
                state.updated_at_epoch_sec,
                *file_id,
                state.clone(),
            ));
        }
    }
    let (last_played, _, _, state) = latest?;
    Some(ItemProgress {
        file_id: state.file_id,
        position_ms: state.position_ms,
        duration_ms: state.duration_ms,
        watched: any_watched,
        last_played_at_epoch_sec: last_played,
    })
}

fn expected_show_state(model: &Model, show_id: u64) -> Option<(bool, Option<i64>)> {
    let episodes: Vec<u64> = model
        .episodes
        .iter()
        .filter(|(_, episode)| episode.show_id == show_id)
        .map(|(id, _)| *id)
        .collect();
    let mut played_episodes: HashMap<u64, (bool, Option<i64>)> = HashMap::new();
    for episode_id in &episodes {
        let files = model.files_for_episode(*episode_id);
        let mut has_state = false;
        let mut watched = false;
        let mut last_played: Option<i64> = None;
        for file_id in files {
            if let Some(state) = model.play.get(&file_id) {
                has_state = true;
                watched |= effectively_watched(state);
                if let Some(value) = state.last_played_at_epoch_sec {
                    last_played = Some(last_played.map_or(value, |old| old.max(value)));
                }
            }
        }
        if has_state {
            played_episodes.insert(*episode_id, (watched, last_played));
        }
    }
    if played_episodes.is_empty() {
        return None;
    }
    let show_last = played_episodes.values().filter_map(|(_, last)| *last).max();
    let mut reg_total = 0_u64;
    let mut reg_watched = 0_u64;
    let mut total = 0_u64;
    let mut watched_total = 0_u64;
    for episode_id in &episodes {
        let episode = &model.episodes[episode_id];
        let visible = model
            .files_for_episode(*episode_id)
            .into_iter()
            .any(|file_id| model.visible_file(file_id));
        if !visible {
            continue;
        }
        total += 1;
        let watched = played_episodes
            .get(episode_id)
            .is_some_and(|(watched, _)| *watched);
        if watched {
            watched_total += 1;
        }
        if episode.season_number != 0 {
            reg_total += 1;
            if watched {
                reg_watched += 1;
            }
        }
    }
    let watched = if reg_total > 0 {
        reg_watched == reg_total
    } else if total > 0 {
        watched_total == total
    } else {
        false
    };
    Some((watched, show_last))
}

fn verify_all(db: &VeloxDatabase, model: &Model) {
    let conn = db.read_conn().expect("read conn");

    // Play states.
    {
        let mut stmt = conn
            .prepare(
                "SELECT file_id, position_ms, duration_ms, watched,
                        last_played_at_epoch_sec, updated_at_epoch_sec
                 FROM play_states ORDER BY file_id",
            )
            .expect("prepare play states");
        let rows = stmt
            .query_map([], |row| {
                Ok(PlayState {
                    file_id: row.get::<_, i64>(0)? as u64,
                    position_ms: row.get::<_, i64>(1)?.max(0) as u64,
                    duration_ms: row.get::<_, i64>(2)?.max(0) as u64,
                    watched: row.get::<_, i64>(3)? != 0,
                    last_played_at_epoch_sec: row.get(4)?,
                    updated_at_epoch_sec: row.get(5)?,
                    from_device: None,
                })
            })
            .expect("query play states");
        let mut actual = BTreeMap::new();
        for row in rows {
            let state = row.expect("play state row");
            actual.insert(state.file_id, state);
        }
        assert_eq!(&actual, &model.play, "play states diverged");
    }

    // Movie progress from the public view.
    {
        let mut stmt = conn
            .prepare(
                "SELECT movie_id, file_id, position_ms, duration_ms, watched,
                        last_played_at_epoch_sec FROM movie_play",
            )
            .expect("prepare movie play");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    ItemProgress {
                        file_id: row.get::<_, i64>(1)? as u64,
                        position_ms: row.get::<_, i64>(2)?.max(0) as u64,
                        duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                        watched: row.get::<_, i64>(4)? != 0,
                        last_played_at_epoch_sec: row.get(5)?,
                    },
                ))
            })
            .expect("query movie play");
        let mut actual = BTreeMap::new();
        for row in rows {
            let (id, progress) = row.expect("movie play row");
            actual.insert(id, progress);
        }
        let mut expected = BTreeMap::new();
        for movie_id in model.movies.keys() {
            let files = model.files_for_movie(*movie_id);
            if let Some(progress) = expected_progress(model, &files) {
                expected.insert(*movie_id, progress);
            }
        }
        assert_eq!(actual, expected, "movie progress diverged");
    }

    // Episode progress from the public view.
    {
        let mut stmt = conn
            .prepare(
                "SELECT episode_id, file_id, position_ms, duration_ms, watched,
                        last_played_at_epoch_sec FROM episode_play",
            )
            .expect("prepare episode play");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    ItemProgress {
                        file_id: row.get::<_, i64>(1)? as u64,
                        position_ms: row.get::<_, i64>(2)?.max(0) as u64,
                        duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                        watched: row.get::<_, i64>(4)? != 0,
                        last_played_at_epoch_sec: row.get(5)?,
                    },
                ))
            })
            .expect("query episode play");
        let mut actual = BTreeMap::new();
        for row in rows {
            let (id, progress) = row.expect("episode play row");
            actual.insert(id, progress);
        }
        let mut expected = BTreeMap::new();
        for episode_id in model.episodes.keys() {
            let files = model.files_for_episode(*episode_id);
            if let Some(progress) = expected_progress(model, &files) {
                expected.insert(*episode_id, progress);
            }
        }
        assert_eq!(actual, expected, "episode progress diverged");
    }

    // Show watched state.
    {
        let sql = format!(
            "WITH {} SELECT show_id, watched, last_played_at_epoch_sec FROM show_state",
            crate::visibility::show_state_cte(None)
        );
        let mut stmt = conn.prepare(&sql).expect("prepare show state");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    (row.get::<_, i64>(1)? != 0, row.get::<_, Option<i64>>(2)?),
                ))
            })
            .expect("query show state");
        let mut actual = BTreeMap::new();
        for row in rows {
            let (id, state) = row.expect("show state row");
            actual.insert(id, state);
        }
        let mut expected = BTreeMap::new();
        for show_id in model.shows.keys() {
            if let Some(state) = expected_show_state(model, *show_id) {
                expected.insert(*show_id, state);
            }
        }
        assert_eq!(actual, expected, "show state diverged");
    }

    // Manual movie metadata snapshots.
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, title, original_title, year, overview, tmdb_id, imdb_id, match_status
                 FROM movies",
            )
            .expect("prepare movies");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                ))
            })
            .expect("query movies");
        let mut db_manual_ids = BTreeSet::new();
        let mut db_movies = HashMap::new();
        for row in rows {
            let row = row.expect("movie row");
            if row.7 == "manual" {
                db_manual_ids.insert(row.0);
            }
            db_movies.insert(row.0, row);
        }
        assert_eq!(
            db_manual_ids,
            model.manual_movies.keys().copied().collect::<BTreeSet<_>>(),
            "manual movie set diverged"
        );
        let mut genres: HashMap<u64, Vec<String>> = HashMap::new();
        {
            let mut gstmt = conn
                .prepare("SELECT movie_id, genre FROM movie_genres ORDER BY genre COLLATE NOCASE")
                .expect("prepare movie genres");
            let grows = gstmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)? as u64, row.get::<_, String>(1)?))
                })
                .expect("query movie genres");
            for row in grows {
                let (id, genre) = row.expect("genre row");
                genres.entry(id).or_default().push(genre);
            }
        }
        for (movie_id, snapshot) in &model.manual_movies {
            let row = db_movies.get(movie_id).expect("manual movie exists");
            let actual = ManualSnapshot {
                title: row.1.clone(),
                original_title: row.2.clone(),
                year: row.3.map(|value| value.max(0) as u16),
                overview: row.4.clone(),
                tmdb_id: row.5.map(|value| value.max(0) as u64),
                imdb_id: row.6.clone(),
                match_status: if row.7 == "manual" {
                    MatchStatus::Manual
                } else if row.7 == "auto" {
                    MatchStatus::Auto
                } else {
                    MatchStatus::Unmatched
                },
                genres: genres.get(movie_id).cloned().unwrap_or_default(),
            };
            assert_eq!(&actual, snapshot, "manual movie metadata changed");
        }
    }

    // Images and local paths.
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, owner_type, owner_id, kind, remote_url, local_path,
                        width, height, size_bytes, last_used_at_epoch_sec, user_generated
                 FROM images ORDER BY id",
            )
            .expect("prepare images");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, i64>(8)? as u64,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)? != 0,
                ))
            })
            .expect("query images");
        let mut actual = BTreeMap::new();
        for row in rows {
            let row = row.expect("image row");
            let owner = match row.1.as_str() {
                "movie" => MediaRef::Movie(row.2),
                "show" => MediaRef::Show(row.2),
                "season" => MediaRef::Season(row.2),
                "episode" => MediaRef::Episode(row.2),
                "person" => MediaRef::Person(row.2),
                "file" => MediaRef::File(row.2),
                other => panic!("unknown owner {other}"),
            };
            let kind = crate::util::image_kind_from_str(&row.3).expect("kind");
            actual.insert(
                row.0,
                MImage {
                    owner,
                    kind,
                    remote_url: row.4,
                    local_path: row.5,
                    width: row.6.map(|value| value.max(0) as u32),
                    height: row.7.map(|value| value.max(0) as u32),
                    size_bytes: row.8,
                    last_used_at_epoch_sec: row.9,
                    user_generated: row.10,
                },
            );
        }
        assert_eq!(actual.len(), model.images.len(), "image count diverged");
        for (id, expected) in &model.images {
            let actual = actual
                .get(id)
                .unwrap_or_else(|| panic!("missing image {id}"));
            assert_eq!(actual.owner, expected.owner, "image owner {id}");
            assert_eq!(actual.kind, expected.kind, "image kind {id}");
            assert_eq!(actual.remote_url, expected.remote_url, "image remote {id}");
            assert_eq!(actual.local_path, expected.local_path, "image local {id}");
            assert_eq!(actual.width, expected.width, "image width {id}");
            assert_eq!(actual.height, expected.height, "image height {id}");
            assert_eq!(actual.size_bytes, expected.size_bytes, "image size {id}");
            assert_eq!(
                actual.last_used_at_epoch_sec, expected.last_used_at_epoch_sec,
                "image used {id}"
            );
            assert_eq!(
                actual.user_generated, expected.user_generated,
                "image user {id}"
            );
        }
        let mut stmt = conn
            .prepare("SELECT DISTINCT local_path FROM images WHERE local_path IS NOT NULL ORDER BY local_path")
            .expect("prepare paths");
        let db_paths: BTreeSet<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .expect("paths")
            .map(|row| row.expect("path row"))
            .collect();
        let model_paths: BTreeSet<String> = model
            .images
            .values()
            .filter_map(|image| image.local_path.clone())
            .collect();
        assert_eq!(db_paths, model_paths, "image paths diverged");
    }
    drop(conn);

    // Library page total and facets.
    let visible_movies: BTreeSet<u64> = model
        .movies
        .keys()
        .copied()
        .filter(|movie_id| {
            model
                .files_for_movie(*movie_id)
                .into_iter()
                .any(|file_id| model.visible_file(file_id))
        })
        .collect();
    let visible_shows: BTreeSet<u64> = model
        .shows
        .keys()
        .copied()
        .filter(|show_id| {
            model
                .files_for_show(*show_id)
                .into_iter()
                .any(|file_id| model.visible_file(file_id))
        })
        .collect();

    // File rows match the reference model.
    {
        let conn = db.read_conn().expect("read conn for files");
        let mut stmt = conn
            .prepare(
                "SELECT id, source_id, locator, in_library, missing_since_epoch_sec,
                        match_state FROM files ORDER BY id",
            )
            .expect("prepare files");
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                    row.get::<_, Option<i64>>(4)?.is_some(),
                    crate::util::file_match_state_from_str(&row.get::<_, String>(5)?),
                ))
            })
            .expect("query files");
        let mut actual = BTreeMap::new();
        for row in rows {
            let (id, source_id, locator, in_library, missing, match_state) = row.expect("file row");
            actual.insert(id, (source_id, locator, in_library, missing, match_state));
        }
        assert_eq!(actual.len(), model.files.len(), "file count diverged");
        for (id, file) in &model.files {
            let row = actual
                .get(id)
                .unwrap_or_else(|| panic!("missing file row {id}"));
            assert_eq!(row.0, file.source_id, "file source {id}");
            assert_eq!(row.1, file.locator, "file locator {id}");
            assert_eq!(row.2, file.in_library, "file membership {id}");
            assert_eq!(row.3, file.missing, "file missing {id}");
            let expected_state = match file.match_state {
                FileMatchState::Pending => Some(FileMatchState::Pending),
                FileMatchState::Auto => Some(FileMatchState::Auto),
                FileMatchState::Manual => Some(FileMatchState::Manual),
                FileMatchState::Ignored => Some(FileMatchState::Ignored),
            };
            assert_eq!(row.4, expected_state, "file match state {id}");
        }
    }

    // Folder attachments match the reference model.
    {
        let conn = db.read_conn().expect("read conn for attachments");
        let mut stmt = conn
            .prepare(
                "SELECT source_id, folder, name, kind, size_bytes,
                        modified_at_epoch_sec, etag
                 FROM folder_attachments ORDER BY source_id, folder, name",
            )
            .expect("prepare attachments");
        let rows = stmt
            .query_map([], |row| {
                let source_id = row.get::<_, i64>(0)? as u64;
                let folder: String = row.get(1)?;
                let name: String = row.get(2)?;
                let kind_raw: String = row.get(3)?;
                let kind = AttachmentKind::from_db_str(&kind_raw)
                    .ok_or_else(|| crate::util::invalid_column(3, "unknown attachment kind"))?;
                Ok((
                    (source_id, folder),
                    FolderAttachment {
                        name,
                        kind,
                        size_bytes: row.get::<_, i64>(4)?.max(0) as u64,
                        modified_at_epoch_sec: row.get(5)?,
                        etag: row.get(6)?,
                    },
                ))
            })
            .expect("query attachments");
        let mut actual: BTreeMap<(u64, String), Vec<FolderAttachment>> = BTreeMap::new();
        for row in rows {
            let (key, attachment) = row.expect("attachment row");
            actual.entry(key).or_default().push(attachment);
        }
        assert_eq!(actual, model.attachments, "folder attachments diverged");
    }

    let page = db
        .get_library_page(&LibraryQuery {
            limit: 1,
            ..Default::default()
        })
        .expect("library page");
    assert_eq!(
        page.total,
        (visible_movies.len() + visible_shows.len()) as u64,
        "library total diverged"
    );

    let facets = db.get_library_facets().expect("facets");
    let facet_map = |list: &[FacetCount]| -> BTreeMap<String, u64> {
        list.iter()
            .map(|facet| (facet.value.clone(), facet.count))
            .collect()
    };
    let mut expected_types = BTreeMap::new();
    expected_types.insert("movie".to_string(), visible_movies.len() as u64);
    expected_types.insert("show".to_string(), visible_shows.len() as u64);
    assert_eq!(
        facet_map(&facets.types),
        expected_types,
        "type facets diverged"
    );

    let mut movie_watched: HashMap<u64, bool> = HashMap::new();
    for movie_id in &visible_movies {
        let files = model.files_for_movie(*movie_id);
        let watched = expected_progress(model, &files).is_some_and(|p| p.watched);
        movie_watched.insert(*movie_id, watched);
    }
    let mut show_watched: HashMap<u64, bool> = HashMap::new();
    for show_id in &visible_shows {
        let watched = expected_show_state(model, *show_id).is_some_and(|(w, _)| w);
        show_watched.insert(*show_id, watched);
    }
    let watched_count = movie_watched.values().filter(|v| **v).count() as u64
        + show_watched.values().filter(|v| **v).count() as u64;
    let total_items = (visible_movies.len() + visible_shows.len()) as u64;
    let mut expected_watched = BTreeMap::new();
    expected_watched.insert("watched".to_string(), watched_count);
    expected_watched.insert("unwatched".to_string(), total_items - watched_count);
    assert_eq!(
        facet_map(&facets.watched),
        expected_watched,
        "watched facets diverged"
    );

    let mut source_items: HashMap<u64, BTreeSet<(u8, u64)>> = HashMap::new();
    let mut genre_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut year_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut resolution_counts = BTreeMap::new();
    let mut hdr_counts = BTreeMap::new();
    let mut add_resolution = |bucket: ResolutionBucket| {
        let name = bucket.as_str().to_string().to_string();
        *resolution_counts.entry(name).or_insert(0) += 1;
    };
    let mut add_hdr = |hdr: HdrFormat| {
        let name = crate::util::hdr_str(hdr).to_string().to_string();
        *hdr_counts.entry(name).or_insert(0) += 1;
    };
    for movie_id in &visible_movies {
        let movie = &model.movies[movie_id];
        if let Some(year) = movie.year {
            *year_counts.entry(year.to_string()).or_insert(0) += 1;
        }
        for genre in &movie.genres {
            *genre_counts.entry(genre.to_lowercase()).or_insert(0) += 1;
        }
        let mut buckets = BTreeSet::new();
        let mut hdrs = BTreeSet::new();
        for file_id in model.files_for_movie(*movie_id) {
            let file = &model.files[&file_id];
            if !model.visible_file(file_id) {
                continue;
            }
            source_items
                .entry(file.source_id)
                .or_default()
                .insert((0, *movie_id));
            if let Some(bucket) = resolution_bucket(file.width, file.height) {
                buckets.insert(bucket.as_str());
            }
            if let Some(hdr) = file.hdr {
                hdrs.insert(crate::util::hdr_str(hdr));
            }
        }
        for bucket in buckets {
            let bucket = ResolutionBucket::from_facet_value(bucket).unwrap();
            add_resolution(bucket);
        }
        for hdr_name in hdrs {
            let hdr = crate::util::hdr_from_str(hdr_name).unwrap();
            add_hdr(hdr);
        }
    }
    for show_id in &visible_shows {
        let show = &model.shows[show_id];
        if let Some(year) = show.year {
            *year_counts.entry(year.to_string()).or_insert(0) += 1;
        }
        for genre in &show.genres {
            *genre_counts.entry(genre.to_lowercase()).or_insert(0) += 1;
        }
        let mut buckets = BTreeSet::new();
        let mut hdrs = BTreeSet::new();
        for file_id in model.files_for_show(*show_id) {
            let file = &model.files[&file_id];
            if !model.visible_file(file_id) {
                continue;
            }
            source_items
                .entry(file.source_id)
                .or_default()
                .insert((1, *show_id));
            if let Some(bucket) = resolution_bucket(file.width, file.height) {
                buckets.insert(bucket.as_str());
            }
            if let Some(hdr) = file.hdr {
                hdrs.insert(crate::util::hdr_str(hdr));
            }
        }
        for bucket in buckets {
            let bucket = ResolutionBucket::from_facet_value(bucket).unwrap();
            add_resolution(bucket);
        }
        for hdr_name in hdrs {
            let hdr = crate::util::hdr_from_str(hdr_name).unwrap();
            add_hdr(hdr);
        }
    }
    let db_genres: BTreeMap<String, u64> = facets
        .genres
        .iter()
        .map(|facet| (facet.value.to_lowercase(), facet.count))
        .collect();
    assert_eq!(db_genres, genre_counts, "genre facets diverged");
    let db_years: BTreeMap<String, u64> = facets
        .years
        .iter()
        .map(|facet| (facet.value.clone(), facet.count))
        .collect();
    assert_eq!(db_years, year_counts, "year facets diverged");
    let db_res: BTreeMap<String, u64> = facets
        .resolutions
        .iter()
        .map(|facet| (facet.value.clone(), facet.count))
        .collect();
    assert_eq!(db_res, resolution_counts, "resolution facets diverged");
    let db_hdr: BTreeMap<String, u64> = facets
        .hdr_formats
        .iter()
        .map(|facet| (facet.value.clone(), facet.count))
        .collect();
    assert_eq!(db_hdr, hdr_counts, "hdr facets diverged");
    let mut expected_sources = BTreeMap::new();
    for (source_id, source) in &model.sources {
        if source.removed {
            continue;
        }
        let count = source_items
            .get(source_id)
            .map(|items| items.len() as u64)
            .unwrap_or(0);
        expected_sources.insert(*source_id, count);
    }
    let db_sources: BTreeMap<u64, u64> = facets
        .sources
        .iter()
        .map(|facet| (facet.source_id, facet.count))
        .collect();
    assert_eq!(db_sources, expected_sources, "source facets diverged");
}

fn run_seed_model(seed: u64) {
    let db = VeloxDatabase::open(":memory:").expect("open memory db");
    let mut rng = Rng::new(seed.wrapping_add(0x51A7_C0DE));
    let mut model = Model {
        next_movie_key: 1,
        next_tmdb: 100_000 + seed * 10_000,
        ..Default::default()
    };
    let now_base = 2_000_000_i64 + (seed as i64) * 1_000_000;
    let mut now = now_base;

    let mut source_inputs = Vec::new();
    for (name, suffix) in [("model-a", "a"), ("model-b", "b")] {
        let input = SourceInput {
            kind: SourceKind::Local,
            name: name.to_string(),
            address: format!("/model-random/{seed}/{suffix}"),
            options: "read_only=true".to_string(),
            credential_ref: Some(format!("keychain:{name}")),
        };
        let source = db.create_source(&input).expect("create source");
        model.sources.insert(
            source.id,
            MSource {
                name: source.name.clone(),
                removed: false,
            },
        );
        source_inputs.push((source.id, input));
    }
    let source_a = source_inputs[0].0;
    let source_b = source_inputs[1].0;
    let source_a_input = source_inputs[0].1.clone();
    let source_b_input = source_inputs[1].1.clone();

    let initial_scans = [
        (
            source_a,
            vec![
                scanned("root.mkv", file_meta(100)),
                scanned("sub/a.mkv", file_meta(101)),
                scanned("sub/b.mkv", file_meta(102)),
                scanned("movie/a.mkv", file_meta(103)),
                scanned("movie/b.mkv", file_meta(104)),
                ScannedFile {
                    locator: "large/model.mkv".to_string(),
                    size_bytes: 2 * 1024 * 1024,
                    modified_at_epoch_sec: Some(1_700_000_000),
                    etag: Some("large-initial".to_string()),
                },
            ],
        ),
        (
            source_b,
            vec![
                scanned("remote.mkv", file_meta(105)),
                scanned("pod/a.mkv", file_meta(106)),
            ],
        ),
    ];
    for (source_id, files) in initial_scans {
        let session = db.begin_scan(source_id).expect("begin initial");
        db.write_scan_batch(session.id, &files)
            .expect("initial batch");
        db.finish_scan(session.id, false, &[])
            .expect("finish initial");
        for item in &files {
            let file_id: u64 = db
                .read_conn()
                .expect("read")
                .query_row(
                    "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
                    params![source_id as i64, item.locator],
                    |row| row.get::<_, i64>(0),
                )
                .expect("initial file id") as u64;
            model.files.insert(
                file_id,
                MFile {
                    source_id,
                    locator: item.locator.clone(),
                    in_library: true,
                    seen: true,
                    missing: false,
                    size: item.size_bytes,
                    modified: item.modified_at_epoch_sec,
                    etag: item.etag.clone(),
                    duration_ms: None,
                    width: None,
                    height: None,
                    hdr: None,
                    match_state: FileMatchState::Pending,
                },
            );
        }
    }

    // One registered file that is outside the library until scanned.
    let registered_id = db
        .register_file(source_a, "registered/home.mkv")
        .expect("register file");
    model.files.insert(
        registered_id,
        MFile {
            source_id: source_a,
            locator: "registered/home.mkv".to_string(),
            in_library: false,
            seen: false,
            missing: false,
            size: 0,
            modified: None,
            etag: None,
            duration_ms: None,
            width: None,
            height: None,
            hdr: None,
            match_state: FileMatchState::Pending,
        },
    );

    // Initial shows and episodes (bounded pool).
    let mut show_ids = Vec::new();
    for (index, (title, year, genre)) in [
        ("Model Show Alpha", 2001u16, "Drama"),
        ("Model Show Beta", 2004u16, "Comedy"),
        ("Model Show Gamma", 2008u16, "Action"),
    ]
    .into_iter()
    .enumerate()
    {
        let tmdb = model.next_tmdb;
        model.next_tmdb += 1;
        let scrape = show_scrape(title, Some(tmdb));
        let mut scrape = scrape;
        scrape.year = Some(year);
        scrape.genres = vec![genre.to_string()];
        let show = db.test_write_show_scrape(&scrape).expect("initial show");
        model.shows.insert(
            show.id,
            MShow {
                year: show.year,
                genres: scrape.genres.clone(),
            },
        );
        show_ids.push(show.id);
        for number in 1..=4_u32 {
            let tmdb = model.next_tmdb;
            model.next_tmdb += 1;
            let ep_scrape = episode_scrape(number, &format!("{title} E{number}"), Some(tmdb));
            let season_number = (index as u32 % 3) + 1;
            let episode = db
                .write_episode_scrape(show.id, season_number, &ep_scrape)
                .expect("initial episode");
            model
                .seasons
                .entry(episode.season_id)
                .or_insert(MSeason { show_id: show.id });
            model.episodes.insert(
                episode.id,
                MEpisode {
                    show_id: show.id,
                    season_id: episode.season_id,
                    season_number,
                },
            );
        }
    }

    // One initial manual movie with a known snapshot, and one auto movie.
    let root_file = model.find_file_id(source_a, "root.mkv").expect("root file");
    let mut manual_scrape = movie_scrape("Manual Model Film", Some(model.next_tmdb));
    model.next_tmdb += 1;
    manual_scrape.year = Some(1999);
    manual_scrape.overview = Some("Manual overview".to_string());
    manual_scrape.genres = vec!["Drama".to_string()];
    let manual_outcome = db
        .write_movie_match(&[root_file], &manual_scrape, MatchOrigin::Manual)
        .expect("initial manual movie");
    let manual_movie = manual_outcome.item.expect("manual movie item");
    let expected_linked = model.apply_model_links(
        &[root_file],
        &FileTarget::Movie(manual_movie.id),
        MatchOrigin::Manual,
    );
    assert_eq!(
        expected_linked.0.into_iter().collect::<BTreeSet<_>>(),
        manual_outcome
            .linked
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
    );
    model.movies.insert(
        manual_movie.id,
        MMovie {
            title: manual_movie.title.clone(),
            original_title: manual_movie.original_title.clone(),
            year: manual_movie.year,
            overview: manual_movie.overview.clone(),
            tmdb_id: manual_movie.tmdb_id,
            imdb_id: manual_movie.imdb_id.clone(),
            match_status: manual_movie.match_status,
            genres: manual_scrape.genres.clone(),
        },
    );
    model
        .manual_movies
        .insert(manual_movie.id, model.movies[&manual_movie.id].snapshot());

    let auto_file = model
        .find_file_id(source_a, "movie/a.mkv")
        .expect("auto file");
    let mut auto_scrape = movie_scrape("Auto Model Film", Some(model.next_tmdb));
    model.next_tmdb += 1;
    auto_scrape.year = Some(2005);
    auto_scrape.overview = Some("Auto overview".to_string());
    auto_scrape.genres = vec!["Action".to_string()];
    let auto_outcome = db
        .write_movie_match(&[auto_file], &auto_scrape, MatchOrigin::Auto)
        .expect("initial auto movie");
    let auto_movie = auto_outcome.item.expect("auto movie item");
    model.apply_model_links(
        &[auto_file],
        &FileTarget::Movie(auto_movie.id),
        MatchOrigin::Auto,
    );
    model.movies.insert(
        auto_movie.id,
        MMovie {
            title: auto_movie.title.clone(),
            original_title: auto_movie.original_title.clone(),
            year: auto_movie.year,
            overview: auto_movie.overview.clone(),
            tmdb_id: auto_movie.tmdb_id,
            imdb_id: auto_movie.imdb_id.clone(),
            match_status: auto_movie.match_status,
            genres: auto_scrape.genres.clone(),
        },
    );

    verify_all(&db, &model);

    for step in 0..500_u32 {
        now += 1;
        let op = rng.below(100);
        match op {
            0..=19 => {
                let file_ids: Vec<u64> = model.files.keys().copied().collect();
                let file_id = file_ids[rng.below(file_ids.len())];
                let duration = match rng.below(4) {
                    0 => 0,
                    1 => 600_000,
                    _ => 2_400_000,
                };
                let position = if rng.below(4) == 0 {
                    rng.below(120_000) as u64
                } else {
                    rng.below(duration.max(1) as usize + 200_000) as u64
                };
                db.save_play_state(file_id, position, duration, false, now)
                    .expect("save state");
                model.apply_progress_model_save(file_id, position, duration, now);
            }
            20..=29 => {
                let watched = rng.below(2) == 0;
                let choice = rng.below(5);
                let (files, apply) = if choice == 0 {
                    let ids: Vec<u64> = model.files.keys().copied().collect();
                    let file_id = ids[rng.below(ids.len())];
                    db.mark_file_watched_at(file_id, watched, now)
                        .expect("mark file");
                    (vec![file_id], true)
                } else if choice == 1 && !model.movies.is_empty() {
                    let ids: Vec<u64> = model.movies.keys().copied().collect();
                    let movie_id = ids[rng.below(ids.len())];
                    db.mark_movie_watched_at(movie_id, watched, now)
                        .expect("mark movie");
                    (model.files_for_movie(movie_id), true)
                } else if choice == 2 && !model.episodes.is_empty() {
                    let ids: Vec<u64> = model.episodes.keys().copied().collect();
                    let episode_id = ids[rng.below(ids.len())];
                    db.mark_episode_watched_at(episode_id, watched, now)
                        .expect("mark episode");
                    (model.files_for_episode(episode_id), true)
                } else if choice == 3 && !model.shows.is_empty() {
                    let ids: Vec<u64> = model.shows.keys().copied().collect();
                    let show_id = ids[rng.below(ids.len())];
                    db.mark_show_watched_at(show_id, watched, now)
                        .expect("mark show");
                    (model.files_for_show(show_id), true)
                } else if !model.episodes.is_empty() {
                    let ids: Vec<u64> = model.episodes.keys().copied().collect();
                    let episode_id = ids[rng.below(ids.len())];
                    let episode = model.episodes[&episode_id].clone();
                    db.mark_season_watched_at(episode.show_id, episode.season_number, watched, now)
                        .expect("mark season");
                    (
                        model.files_for_season(episode.show_id, episode.season_number),
                        true,
                    )
                } else {
                    (Vec::new(), false)
                };
                if apply {
                    model.apply_progress_model_mark(&files, watched, now);
                }
            }
            30..=43 => {
                let mut all_files: Vec<u64> = model.files.keys().copied().collect();
                all_files.sort_unstable();
                if !all_files.is_empty() {
                    let count = 1 + rng.below(3.min(all_files.len()));
                    let mut subset = Vec::new();
                    for _ in 0..count {
                        let file_id = all_files[rng.below(all_files.len())];
                        if !subset.contains(&file_id) {
                            subset.push(file_id);
                        }
                    }
                    let target_choice = rng.below(3);
                    let target = if target_choice == 0 || model.movies.is_empty() {
                        FileTarget::None
                    } else if target_choice == 1 && !model.movies.is_empty() {
                        let ids: Vec<u64> = model.movies.keys().copied().collect();
                        FileTarget::Movie(ids[rng.below(ids.len())])
                    } else if !model.episodes.is_empty() {
                        let ids: Vec<u64> = model.episodes.keys().copied().collect();
                        let count = 1 + rng.below(ids.len().min(2));
                        let mut episodes = Vec::new();
                        for _ in 0..count {
                            let id = ids[rng.below(ids.len())];
                            if !episodes.contains(&id) {
                                episodes.push(id);
                            }
                        }
                        FileTarget::Episodes(episodes)
                    } else {
                        FileTarget::None
                    };
                    let origin = if rng.below(10) < 6 {
                        MatchOrigin::Auto
                    } else {
                        MatchOrigin::Manual
                    };
                    let outcome = db.link_files(&subset, &target, origin).expect("link files");
                    let model_target = match &target {
                        FileTarget::None => FileTarget::None,
                        FileTarget::Movie(id) => FileTarget::Movie(*id),
                        FileTarget::Episodes(ids) => FileTarget::Episodes(ids.clone()),
                    };
                    let (linked, skipped) = model.apply_model_links(&subset, &model_target, origin);
                    let outcome_linked: BTreeSet<u64> = outcome.linked.into_iter().collect();
                    let outcome_skipped: BTreeSet<u64> = outcome.skipped.into_iter().collect();
                    assert_eq!(
                        linked.into_iter().collect::<BTreeSet<_>>(),
                        outcome_linked,
                        "link linked outcome diverged"
                    );
                    assert_eq!(
                        skipped.into_iter().collect::<BTreeSet<_>>(),
                        outcome_skipped,
                        "link skipped outcome diverged"
                    );
                }
            }
            44..=53 => {
                let special = (step == 5 || step % 31 == 0) && !model.manual_movies.is_empty();
                if special {
                    let (manual_id, snapshot) = model
                        .manual_movies
                        .iter()
                        .next()
                        .map(|(id, snap)| (*id, snap.clone()))
                        .unwrap();
                    let candidate = model
                        .files
                        .iter()
                        .find(|(file_id, file)| {
                            !model.movie_links.contains_key(file_id)
                                && file.match_state != FileMatchState::Manual
                        })
                        .map(|(id, _)| *id);
                    if let Some(file_id) = candidate {
                        let scrape = MovieScrape {
                            title: snapshot.title.clone(),
                            original_title: Some("Auto Original Overwrite".to_string()),
                            sort_title: None,
                            year: snapshot.year,
                            overview: Some("AUTO OVERWRITE".to_string()),
                            runtime_ms: Some(999_999),
                            rating: Some(1.0),
                            genres: vec!["AutoGenre".to_string()],
                            tmdb_id: None,
                            imdb_id: None,
                            people: Vec::new(),
                            images: Vec::new(),
                        };
                        let outcome = db
                            .write_movie_match(&[file_id], &scrape, MatchOrigin::Auto)
                            .expect("special auto overwrite");
                        assert_eq!(outcome.item.as_ref().map(|movie| movie.id), Some(manual_id));
                        model.apply_model_links(
                            &[file_id],
                            &FileTarget::Movie(manual_id),
                            MatchOrigin::Auto,
                        );
                    }
                } else if model.movies.len() < 8 {
                    model.next_movie_key += 1;
                    let key = model.next_movie_key;
                    let origin = if rng.below(2) == 0 {
                        MatchOrigin::Manual
                    } else {
                        MatchOrigin::Auto
                    };
                    let tmdb = model.next_tmdb;
                    model.next_tmdb += 1;
                    let title = format!("Model Movie {key}");
                    let overview = format!("Model overview {key}");
                    let original = format!("Model original {key}");
                    let year = 1990 + (key % 20) as u16;
                    let genres = if origin == MatchOrigin::Manual {
                        vec!["Drama".to_string()]
                    } else {
                        vec!["Action".to_string()]
                    };
                    let scrape = MovieScrape {
                        title: title.clone(),
                        original_title: Some(original.clone()),
                        sort_title: None,
                        year: Some(year),
                        overview: Some(overview.clone()),
                        runtime_ms: Some(600_000),
                        rating: Some(7.0),
                        genres: genres.clone(),
                        tmdb_id: Some(tmdb),
                        imdb_id: None,
                        people: Vec::new(),
                        images: Vec::new(),
                    };
                    let all_files: Vec<u64> = model.files.keys().copied().collect();
                    if !all_files.is_empty() {
                        let count = 1 + rng.below(2.min(all_files.len()));
                        let mut subset = Vec::new();
                        for _ in 0..count {
                            let file_id = all_files[rng.below(all_files.len())];
                            if !subset.contains(&file_id) {
                                subset.push(file_id);
                            }
                        }
                        let outcome = db
                            .write_movie_match(&subset, &scrape, origin)
                            .expect("movie scrape");
                        if let Some(item) = outcome.item {
                            let was_existing = model.movies.contains_key(&item.id);
                            let (linked, _) = model.apply_model_links(
                                &subset,
                                &FileTarget::Movie(item.id),
                                origin,
                            );
                            assert_eq!(
                                linked.into_iter().collect::<BTreeSet<_>>(),
                                outcome.linked.iter().copied().collect::<BTreeSet<_>>()
                            );
                            if !was_existing {
                                let movie = MMovie {
                                    title,
                                    original_title: Some(original),
                                    year: Some(year),
                                    overview: Some(overview),
                                    tmdb_id: Some(tmdb),
                                    imdb_id: None,
                                    match_status: if origin == MatchOrigin::Manual {
                                        MatchStatus::Manual
                                    } else {
                                        MatchStatus::Auto
                                    },
                                    genres,
                                };
                                if origin == MatchOrigin::Manual {
                                    model.manual_movies.insert(item.id, movie.snapshot());
                                }
                                model.movies.insert(item.id, movie);
                            }
                        } else {
                            assert!(outcome.linked.is_empty());
                        }
                    }
                }
            }
            54..=63 => {
                if rng.below(2) == 0 {
                    let show_ids: Vec<u64> = model.shows.keys().copied().collect();
                    if !show_ids.is_empty() {
                        let show_id = show_ids[rng.below(show_ids.len())];
                        let season_number = (1 + rng.below(3)) as u32;
                        let title = if rng.below(2) == 0 {
                            Some(format!("Season {season_number} title"))
                        } else {
                            None
                        };
                        let overview = if rng.below(2) == 0 {
                            Some(format!("Season {season_number} overview"))
                        } else {
                            None
                        };
                        let season = db
                            .write_season_scrape(
                                show_id,
                                &SeasonScrape {
                                    season_number,
                                    title,
                                    overview,
                                    images: Vec::new(),
                                },
                            )
                            .expect("season scrape");
                        model.seasons.insert(season.id, MSeason { show_id });
                    }
                } else {
                    let show_ids: Vec<u64> = model.shows.keys().copied().collect();
                    if !show_ids.is_empty() {
                        let show_id = show_ids[rng.below(show_ids.len())];
                        let season_number = (1 + rng.below(3)) as u32;
                        let episode_number = (1 + rng.below(4)) as u32;
                        let tmdb = model.next_tmdb;
                        model.next_tmdb += 1;
                        let title = format!("Scraped Episode {step}");
                        let scrape = EpisodeScrape {
                            episode_number,
                            title: title.clone(),
                            original_title: None,
                            overview: Some(format!("Episode overview {step}")),
                            runtime_ms: Some(1_500_000),
                            rating: Some(7.5),
                            tmdb_id: Some(tmdb),
                            people: Vec::new(),
                            images: Vec::new(),
                        };
                        let episode = db
                            .write_episode_scrape(show_id, season_number, &scrape)
                            .expect("episode scrape");
                        model
                            .seasons
                            .entry(episode.season_id)
                            .or_insert(MSeason { show_id });
                        model.episodes.insert(
                            episode.id,
                            MEpisode {
                                show_id,
                                season_id: episode.season_id,
                                season_number,
                            },
                        );
                    }
                }
            }
            64..=75 => {
                if rng.below(3) == 0 {
                    let limit_choices = [0_u64, 50, 100, 500, 100_000, u64::MAX / 2];
                    let limit = limit_choices[rng.below(limit_choices.len())];
                    let (paths, bytes, remaining) = model.evict_images_model(limit);
                    let result = db.evict_images(limit).expect("evict images");
                    let actual_paths: BTreeSet<String> = result
                        .evicted
                        .iter()
                        .filter_map(|image| image.local_path.clone())
                        .collect();
                    assert_eq!(actual_paths, paths, "evicted paths diverged");
                    assert_eq!(result.evicted_bytes, bytes, "evicted bytes diverged");
                    assert_eq!(
                        result.remaining_bytes, remaining,
                        "remaining bytes diverged"
                    );
                } else {
                    let mut owners = Vec::new();
                    owners.push(MediaRef::File(
                        *model.files.keys().next().expect("some file"),
                    ));
                    if !model.movies.is_empty() {
                        let ids: Vec<u64> = model.movies.keys().copied().collect();
                        owners.push(MediaRef::Movie(ids[rng.below(ids.len())]));
                    }
                    if !model.shows.is_empty() {
                        let ids: Vec<u64> = model.shows.keys().copied().collect();
                        owners.push(MediaRef::Show(ids[rng.below(ids.len())]));
                    }
                    if !model.episodes.is_empty() {
                        let ids: Vec<u64> = model.episodes.keys().copied().collect();
                        owners.push(MediaRef::Episode(ids[rng.below(ids.len())]));
                    }
                    let owner = owners[rng.below(owners.len())];
                    let kind = match owner {
                        MediaRef::File(_) => {
                            let choices = [
                                ImageKind::Poster,
                                ImageKind::Backdrop,
                                ImageKind::PauseFrame,
                            ];
                            choices[rng.below(choices.len())]
                        }
                        _ => {
                            if rng.below(2) == 0 {
                                ImageKind::Poster
                            } else {
                                ImageKind::Backdrop
                            }
                        }
                    };
                    if kind == ImageKind::PauseFrame {
                        let file_id = owner.owner_id();
                        let local_path = format!("cache/pause-{file_id}.jpg");
                        let size = 40 + rng.below(100) as u64;
                        let old_path = db
                            .save_pause_frame(file_id, &local_path, Some(640), Some(360), size)
                            .expect("save pause frame");
                        if let Some(old) = old_path {
                            assert_ne!(old, local_path);
                        }
                        model.images.retain(|_, image| {
                            !(image.owner == owner && image.kind == ImageKind::PauseFrame)
                        });
                        let record = db
                            .get_file_pause_frame(file_id)
                            .expect("get pause")
                            .expect("pause row");
                        model.images.insert(
                            record.id,
                            MImage {
                                owner,
                                kind: ImageKind::PauseFrame,
                                remote_url: None,
                                local_path: Some(local_path),
                                width: Some(640),
                                height: Some(360),
                                size_bytes: size,
                                last_used_at_epoch_sec: record.last_used_at_epoch_sec,
                                user_generated: true,
                            },
                        );
                        continue;
                    }
                    let input = {
                        let idx = rng.below(4);
                        let remote = Some(format!("https://example.invalid/img-{idx}.jpg"));
                        let local = if rng.below(2) == 0 {
                            Some(format!("cache/img-{idx}.jpg"))
                        } else {
                            None
                        };
                        ImageInput {
                            kind,
                            remote_url: remote,
                            local_path: local,
                            width: Some(300),
                            height: Some(450),
                            size_bytes: 10 + rng.below(300) as u64,
                            last_used_at_epoch_sec: Some(now),
                        }
                    };
                    let record = db.save_image(owner, &input).expect("save image");
                    model.save_image_model(record.id, owner, &input, now);
                }
            }
            76..=81 => {
                let file_ids: Vec<u64> = model.files.keys().copied().collect();
                let file_id = file_ids[rng.below(file_ids.len())];
                let widths = [
                    None,
                    Some(1280),
                    Some(1920),
                    Some(2560),
                    Some(3840),
                    Some(640),
                ];
                let heights = [
                    None,
                    Some(720),
                    Some(1080),
                    Some(1400),
                    Some(2100),
                    Some(480),
                ];
                let hdrs = [
                    None,
                    Some(HdrFormat::Sdr),
                    Some(HdrFormat::Hdr10),
                    Some(HdrFormat::Hlg),
                ];
                let width = widths[rng.below(widths.len())];
                let height = heights[rng.below(heights.len())];
                let hdr = hdrs[rng.below(hdrs.len())];
                let probe = FileProbe {
                    duration_ms: Some(600_000),
                    width,
                    height,
                    video_codec: Some("hevc".to_string()),
                    hdr_format: hdr,
                    audio_codec: Some("aac".to_string()),
                    audio_channels: Some(2),
                    bit_rate_bps: None,
                    has_atmos: false,
                    tracks: Vec::new(),
                    frame_rate_milli: None,
                    has_hdr10_plus: false,
                    best_audio: None,
                    best_audio_channels: None,
                };
                db.write_file_probe(file_id, &probe).expect("probe");
                if let Some(file) = model.files.get_mut(&file_id) {
                    file.duration_ms = Some(600_000);
                    file.width = width;
                    file.height = height;
                    file.hdr = hdr;
                }
            }
            82..=86 => {
                let active = model.active_source_ids();
                let source_id = active[rng.below(active.len())];
                let locator = format!("registered/step-{step}.mkv");
                let file_id = db
                    .register_file(source_id, &locator)
                    .expect("register random");
                model.files.insert(
                    file_id,
                    MFile {
                        source_id,
                        locator,
                        in_library: false,
                        seen: false,
                        missing: false,
                        size: 0,
                        modified: None,
                        etag: None,
                        duration_ms: None,
                        width: None,
                        height: None,
                        hdr: None,
                        match_state: FileMatchState::Pending,
                    },
                );
            }
            87..=91 => {
                let active = model.active_source_ids();
                if !active.is_empty() {
                    let source_id = active[rng.below(active.len())];
                    if rng.below(6) == 0
                        && model.files.values().any(|file| file.source_id == source_id)
                    {
                        let blocked = db.begin_scan(source_id).expect("blocked empty begin");
                        let finish = db
                            .finish_scan(blocked.id, false, &[])
                            .expect("blocked empty finish");
                        assert!(finish.empty_scan_skipped);
                        assert_eq!(finish.files_marked_missing, 0);
                    }
                    let mut scope_folders: Vec<String> = model
                        .files
                        .values()
                        .filter(|file| file.source_id == source_id && file.size < 1024 * 1024)
                        .map(|file| match file.locator.rfind('/') {
                            Some(index) => file.locator[..index].to_string(),
                            None => String::new(),
                        })
                        .collect();
                    scope_folders.sort();
                    scope_folders.dedup();
                    scope_folders.retain(|folder| !folder.is_empty());
                    let scope = if rng.below(4) == 0 && !scope_folders.is_empty() {
                        scope_folders[rng.below(scope_folders.len())].clone()
                    } else {
                        String::new()
                    };
                    let mut candidates: Vec<u64> = model
                        .files
                        .iter()
                        .filter(|(_, file)| {
                            file.source_id == source_id
                                && (scope.is_empty()
                                    || file.locator == scope
                                    || file
                                        .locator
                                        .strip_prefix(&scope)
                                        .is_some_and(|rest| rest.starts_with('/')))
                        })
                        .map(|(id, _)| *id)
                        .collect();
                    candidates.sort_unstable();
                    if !candidates.is_empty() {
                        let mut chosen = Vec::new();
                        let take = 1 + rng.below(candidates.len());
                        for _ in 0..take {
                            let id = candidates[rng.below(candidates.len())];
                            if !chosen.contains(&id) {
                                chosen.push(id);
                            }
                        }
                        // Keep the large file alive in whole-source scans so move
                        // recognition always has a stable candidate.
                        if scope.is_empty() {
                            if let Some((id, _)) = model.files.iter().find(|(_, file)| {
                                file.source_id == source_id && file.size >= 1024 * 1024
                            }) {
                                if !chosen.contains(id) {
                                    chosen.push(*id);
                                }
                            }
                        }
                        if rng.below(4) == 0 {
                            let locator = if scope.is_empty() {
                                format!("new/step-{step}.mkv")
                            } else {
                                format!("{scope}/new-step-{step}.mkv")
                            };
                            let session = if scope.is_empty() {
                                db.begin_scan(source_id).expect("scan new begin")
                            } else {
                                db.begin_scan_in_scope(source_id, &scope)
                                    .expect("scan scoped new begin")
                            };
                            let mut files = Vec::new();
                            for id in &chosen {
                                let file = &model.files[id];
                                files.push(make_scanned(file, rng.below(3) == 0, now));
                            }
                            files.push(ScannedFile {
                                locator: locator.clone(),
                                size_bytes: 200 + step as u64,
                                modified_at_epoch_sec: Some(1_700_000_000 + step as i64),
                                etag: Some(format!("new-etag-{step}")),
                            });
                            db.write_scan_batch(session.id, &files)
                                .expect("scan new batch");
                            db.finish_scan(session.id, false, &[])
                                .expect("scan new finish");
                            let scanned_set: HashSet<String> =
                                files.iter().map(|f| f.locator.clone()).collect();
                            for item in &files {
                                let file_id = model
                                    .find_file_id(source_id, &item.locator)
                                    .unwrap_or_else(|| {
                                        db.read_conn()
                                            .expect("read")
                                            .query_row(
                                                "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
                                                params![source_id as i64, item.locator],
                                                |row| row.get::<_, i64>(0),
                                            )
                                            .expect("scanned file id") as u64
                                    });
                                update_file_after_scan(&mut model, file_id, source_id, item);
                            }
                            mark_missing_after_scan_scoped(
                                &mut model,
                                source_id,
                                &scope,
                                &scanned_set,
                            );
                        } else {
                            let session = if scope.is_empty() {
                                db.begin_scan(source_id).expect("scan begin")
                            } else {
                                db.begin_scan_in_scope(source_id, &scope)
                                    .expect("scan scoped begin")
                            };
                            let mut files = Vec::new();
                            for id in &chosen {
                                let file = &model.files[id];
                                files.push(make_scanned(file, rng.below(3) == 0, now));
                            }
                            db.write_scan_batch(session.id, &files).expect("scan batch");
                            db.finish_scan(session.id, false, &[]).expect("scan finish");
                            let scanned_set: HashSet<String> =
                                files.iter().map(|f| f.locator.clone()).collect();
                            for id in &chosen {
                                let locator = model.files[id].locator.clone();
                                let item = files
                                    .iter()
                                    .find(|f| f.locator == locator)
                                    .expect("scanned item")
                                    .clone();
                                update_file_after_scan(&mut model, *id, source_id, &item);
                            }
                            mark_missing_after_scan_scoped(
                                &mut model,
                                source_id,
                                &scope,
                                &scanned_set,
                            );
                        }
                    }
                }
            }
            92..=94 => {
                let active = model.active_source_ids();
                if !active.is_empty() {
                    let source_id = active[rng.below(active.len())];
                    let mut folders: Vec<String> = model
                        .files
                        .values()
                        .filter(|file| file.source_id == source_id)
                        .map(|file| match file.locator.rfind('/') {
                            Some(index) => file.locator[..index].to_string(),
                            None => String::new(),
                        })
                        .collect();
                    folders.push(String::new());
                    folders.sort();
                    folders.dedup();
                    let folder = folders[rng.below(folders.len())].clone();
                    let names = ["a.srt", "b.ass", "info.nfo", "tvshow.nfo", "poster.jpg"];
                    let mut attachments = Vec::new();
                    let count = rng.below(4);
                    for index in 0..count {
                        let name = names[rng.below(names.len())];
                        if attachments
                            .iter()
                            .any(|item: &FolderAttachment| item.name == name)
                        {
                            continue;
                        }
                        let kind = match name.rsplit('.').next().unwrap_or("") {
                            "nfo" => AttachmentKind::Nfo,
                            "jpg" => AttachmentKind::Image,
                            _ => AttachmentKind::Subtitle,
                        };
                        attachments.push(FolderAttachment {
                            name: name.to_string(),
                            kind,
                            size_bytes: 10 + rng.below(50) as u64,
                            modified_at_epoch_sec: Some(now - rng.below(10) as i64),
                            etag: Some(format!("att-{step}-{index}")),
                        });
                    }
                    attachments.sort_by(|a, b| a.name.cmp(&b.name));
                    db.replace_folder_attachments(source_id, &folder, &attachments)
                        .expect("replace attachments");
                    apply_attachment_model(&mut model, source_id, &folder, attachments);
                }
            }
            95..=97 => {
                let active = model.active_source_ids();
                let candidate = active.into_iter().find_map(|source_id| {
                    model
                        .files
                        .iter()
                        .filter(|(_, file)| file.source_id == source_id && file.size >= 1024 * 1024)
                        .map(|(id, file)| (*id, source_id, file.clone()))
                        .next()
                });
                if let Some((old_id, source_id, old_file)) = candidate {
                    if rng.below(3) == 0 && !old_file.missing {
                        let missing_scan = db.begin_scan(source_id).expect("missing scan begin");
                        db.finish_scan(missing_scan.id, true, &[])
                            .expect("missing scan finish");
                        mark_missing_after_scan_scoped(&mut model, source_id, "", &HashSet::new());
                    }
                    let old_file = model.files[&old_id].clone();
                    let locator = format!("moved/step-{step}.mkv");
                    let modified = old_file
                        .modified
                        .map(|value| value + rng.below(2) as i64)
                        .unwrap_or(1_700_000_000);
                    let new_file = ScannedFile {
                        locator: locator.clone(),
                        size_bytes: old_file.size,
                        modified_at_epoch_sec: old_file.modified.map(|_| modified),
                        etag: Some(format!("moved-etag-{step}")),
                    };
                    let session = db.begin_scan(source_id).expect("move scan begin");
                    db.write_scan_batch(session.id, std::slice::from_ref(&new_file))
                        .expect("move scan batch");
                    let candidates = db
                        .find_move_candidates(session.id)
                        .expect("move candidates");
                    let matching = candidates
                        .into_iter()
                        .find(|candidate| candidate.old_file_id == old_id);
                    if let Some(candidate) = matching {
                        let finish = db
                            .finish_scan_with_options(
                                session.id,
                                &FinishScanOptions {
                                    moves: vec![ConfirmedMove {
                                        old_file_id: candidate.old_file_id,
                                        new_file_id: candidate.new_file_id,
                                    }],
                                    ..Default::default()
                                },
                            )
                            .expect("move finish");
                        assert_eq!(finish.files_moved, 1);
                        let scanned_set: HashSet<String> = [locator.clone()].into_iter().collect();
                        let file = model.files.get_mut(&old_id).unwrap();
                        file.locator = locator;
                        file.size = new_file.size_bytes;
                        file.modified = new_file.modified_at_epoch_sec;
                        file.etag = new_file.etag.clone();
                        file.in_library = true;
                        file.missing = false;
                        file.seen = true;
                        if file.match_state == FileMatchState::Auto {
                            file.match_state = FileMatchState::Pending;
                        }
                        mark_missing_after_scan_scoped(&mut model, source_id, "", &scanned_set);
                    } else {
                        db.abort_scan(session.id).expect("abort unexpected move");
                    }
                }
            }
            98..=99 => {
                let active = model.active_source_ids();
                if active.len() < model.sources.len() {
                    let removed_id = model
                        .sources
                        .iter()
                        .find(|(_, source)| source.removed)
                        .map(|(id, _)| *id)
                        .unwrap();
                    let input = if removed_id == source_a {
                        source_a_input.clone()
                    } else {
                        source_b_input.clone()
                    };
                    let restored = db.create_source(&input).expect("restore source");
                    assert_eq!(restored.id, removed_id);
                    let source = model.sources.get_mut(&removed_id).unwrap();
                    source.removed = false;
                    source.name = restored.name.clone();
                } else {
                    let source_id = active[rng.below(active.len())];
                    db.remove_source(source_id).expect("remove source");
                    model.sources.get_mut(&source_id).unwrap().removed = true;
                    model.attachments.retain(|(sid, _), _| *sid != source_id);
                }
            }
            _ => unreachable!("op is below 100"),
        }
        verify_all(&db, &model);
    }
}

fn make_scanned(file: &MFile, change: bool, now: i64) -> ScannedFile {
    let mut size = file.size;
    let mut modified = file.modified;
    let mut etag = file.etag.clone();
    if change {
        match (size + now as u64) % 3 {
            0 => {
                size += 1;
            }
            1 => {
                modified = Some(now);
            }
            _ => {
                if modified.is_none() {
                    etag = Some(format!("etag-{now}"));
                } else {
                    modified = Some(modified.unwrap() + 1);
                }
            }
        }
    }
    ScannedFile {
        locator: file.locator.clone(),
        size_bytes: size,
        modified_at_epoch_sec: modified,
        etag,
    }
}

fn update_file_after_scan(model: &mut Model, file_id: u64, source_id: u64, item: &ScannedFile) {
    let Some(file) = model.files.get_mut(&file_id) else {
        model.files.insert(
            file_id,
            MFile {
                source_id,
                locator: item.locator.clone(),
                in_library: true,
                seen: true,
                missing: false,
                size: item.size_bytes,
                modified: item.modified_at_epoch_sec,
                etag: item.etag.clone(),
                duration_ms: None,
                width: None,
                height: None,
                hdr: None,
                match_state: FileMatchState::Pending,
            },
        );
        return;
    };
    if !file.seen {
        file.seen = true;
        file.in_library = true;
        file.missing = false;
        file.size = item.size_bytes;
        file.modified = item.modified_at_epoch_sec;
        file.etag = item.etag.clone();
        file.duration_ms = None;
        file.width = None;
        file.height = None;
        file.hdr = None;
        return;
    }
    let changed = file.size != item.size_bytes
        || file.modified != item.modified_at_epoch_sec
        || (file.modified.is_none()
            && item.modified_at_epoch_sec.is_none()
            && file.etag.as_deref() != item.etag.as_deref());
    file.size = item.size_bytes;
    file.modified = item.modified_at_epoch_sec;
    file.etag = item.etag.clone();
    file.in_library = true;
    file.missing = false;
    if changed {
        file.duration_ms = None;
        file.width = None;
        file.height = None;
        file.hdr = None;
    }
}

fn mark_missing_after_scan_scoped(
    model: &mut Model,
    source_id: u64,
    scope: &str,
    scanned: &HashSet<String>,
) {
    for file in model.files.values_mut() {
        if file.source_id != source_id {
            continue;
        }
        if !scope.is_empty()
            && !(file.locator == scope
                || file
                    .locator
                    .strip_prefix(scope)
                    .is_some_and(|rest| rest.starts_with('/')))
        {
            continue;
        }
        if file.in_library && file.seen && !file.missing && !scanned.contains(&file.locator) {
            file.missing = true;
        }
    }
}

fn apply_attachment_model(
    model: &mut Model,
    source_id: u64,
    folder: &str,
    mut attachments: Vec<FolderAttachment>,
) {
    attachments.sort_by(|a, b| a.name.cmp(&b.name));
    attachments.dedup_by(|a, b| a.name == b.name);
    let key = (source_id, folder.to_string());
    let old = model.attachments.remove(&key).unwrap_or_default();
    if old == attachments {
        if !old.is_empty() {
            model.attachments.insert(key, old);
        }
        return;
    }
    let nfo_map = |list: &[FolderAttachment]| {
        let mut map = BTreeMap::new();
        for item in list {
            if item.kind == AttachmentKind::Nfo {
                map.insert(
                    item.name.to_lowercase(),
                    (
                        item.size_bytes,
                        item.modified_at_epoch_sec,
                        item.etag.clone(),
                    ),
                );
            }
        }
        map
    };
    let old_nfos = nfo_map(&old);
    let new_nfos = nfo_map(&attachments);
    if old_nfos != new_nfos {
        let tvshow_changed = old_nfos.get("tvshow.nfo") != new_nfos.get("tvshow.nfo");
        for file in model.files.values_mut() {
            if file.source_id != source_id || file.match_state != FileMatchState::Auto {
                continue;
            }
            let folder_match = if tvshow_changed {
                if folder.is_empty() {
                    true
                } else {
                    match file.locator.rfind('/') {
                        Some(index) => {
                            let file_folder = &file.locator[..index];
                            file_folder == folder
                                || file_folder
                                    .strip_prefix(folder)
                                    .is_some_and(|rest| rest.starts_with('/'))
                        }
                        None => false,
                    }
                }
            } else {
                match file.locator.rfind('/') {
                    Some(index) => &file.locator[..index] == folder,
                    None => folder.is_empty(),
                }
            };
            if folder_match {
                file.match_state = FileMatchState::Pending;
            }
        }
    }
    if !attachments.is_empty() {
        model.attachments.insert(key, attachments);
    }
}

#[test]
fn randomized_model_matches_progress_facets_metadata_and_images() {
    let _serial = serial_test_guard();
    for seed in 0..20_u64 {
        run_seed_model(seed);
    }
}

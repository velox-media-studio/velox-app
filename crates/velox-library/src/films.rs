//! Films that bring their own NFO are told apart by what the NFO says, not by
//! their file names.

use crate::plan::{
    confidence_rank, display_folder_for, file_name_of, primary_title, FolderNfos, GroupFile,
    MatchGroup,
};
use std::collections::{HashMap, HashSet};
use velox_metadata::naming::ExternalIds;
use velox_metadata::{
    base_file_stem, normalize_title, parse_folder, NfoMetadata, NfoRootKind, ParsedKind,
};
use velox_model::library::{FolderKind, ReviewTarget};

type TitleKey = (String, Option<u16>);

#[derive(Default)]
struct Film {
    tmdb: Option<u64>,
    imdb: Option<String>,
    tvdb: Option<u64>,
    files: Vec<GroupFile>,
}

impl Film {
    fn has_ids(&self) -> bool {
        self.tmdb.is_some() || self.imdb.is_some() || self.tvdb.is_some()
    }

    /// Whether a file with these ids can be this film: `None` when the ids
    /// say nothing and the title and year decide.
    fn same_ids(&self, ids: &ExternalIds) -> Option<bool> {
        let file_has_ids = ids.tmdb.is_some() || ids.imdb.is_some() || ids.tvdb.is_some();
        if !file_has_ids || !self.has_ids() {
            return None;
        }
        let pairs = [
            self.tmdb.zip(ids.tmdb).map(|(a, b)| a == b),
            self.imdb
                .as_ref()
                .zip(ids.imdb.as_ref())
                .map(|(a, b)| a == b),
            self.tvdb.zip(ids.tvdb).map(|(a, b)| a == b),
        ];
        Some(pairs.contains(&Some(true)) && !pairs.contains(&Some(false)))
    }

    fn add_ids(&mut self, ids: &ExternalIds) {
        self.tmdb = self.tmdb.or(ids.tmdb);
        self.imdb = self.imdb.take().or_else(|| ids.imdb.clone());
        self.tvdb = self.tvdb.or(ids.tvdb);
    }
}

fn own_film_nfo(item: &GroupFile) -> Option<&NfoMetadata> {
    item.nfo
        .as_ref()
        .filter(|nfo| !item.show_rule && nfo.kind == Some(NfoRootKind::Movie))
}

/// An already matched film whose NFO was not read this time.
fn is_unread_film(item: &GroupFile) -> bool {
    !item.is_pending
        && !item.show_rule
        && item.unread_own_nfo
        && item
            .links
            .as_ref()
            .is_some_and(|link| link.movie_id.is_some() && link.episodes.is_empty())
}

fn file_ids(item: &GroupFile, nfo: &NfoMetadata) -> ExternalIds {
    ExternalIds {
        tmdb: nfo.tmdb_id.or(item.parsed.ids.tmdb),
        imdb: nfo
            .imdb_id
            .clone()
            .or_else(|| item.parsed.ids.imdb.clone())
            .filter(|value| !value.trim().is_empty()),
        tvdb: nfo.tvdb_id.or(item.parsed.ids.tvdb),
    }
}

fn stem_key(item: &GroupFile) -> Option<(String, String)> {
    let name = file_name_of(item.file.shown_path());
    let stem = normalize_title(&base_file_stem(name, item.parsed.part.is_some()));
    (!stem.is_empty()).then(|| (item.file.folder.clone(), stem))
}

/// Groups files that have their own film NFO into films.
fn cluster(mut items: Vec<GroupFile>) -> Vec<Film> {
    // Files with ids come first, so that one without ids joins them.
    items.sort_by_cached_key(|item| {
        let has_ids = own_film_nfo(item).is_some_and(|nfo| {
            let ids = file_ids(item, nfo);
            ids.tmdb.is_some() || ids.imdb.is_some() || ids.tvdb.is_some()
        });
        (!has_ids, item.file.locator.clone())
    });
    let mut films: Vec<Film> = Vec::new();
    let mut by_tmdb: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut by_imdb: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_tvdb: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut by_title: HashMap<TitleKey, Vec<usize>> = HashMap::new();
    for item in items {
        let Some(nfo) = own_film_nfo(&item) else {
            continue;
        };
        let ids = file_ids(&item, nfo);
        let title = nfo
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| primary_title(&item.parsed));
        let key = (normalize_title(&title), nfo.year.or(item.parsed.year));
        let by_id = ids
            .tmdb
            .and_then(|id| by_tmdb.get(&id))
            .into_iter()
            .chain(ids.imdb.as_ref().and_then(|id| by_imdb.get(id)))
            .chain(ids.tvdb.and_then(|id| by_tvdb.get(&id)))
            .flatten()
            .copied()
            .find(|index| films[*index].same_ids(&ids) == Some(true));
        let found = by_id.or_else(|| {
            by_title.get(&key).and_then(|list| {
                list.iter()
                    .copied()
                    .find(|index| films[*index].same_ids(&ids).is_none())
            })
        });
        let index = found.unwrap_or_else(|| {
            films.push(Film::default());
            films.len() - 1
        });
        if let Some(id) = ids.tmdb {
            by_tmdb.entry(id).or_default().push(index);
        }
        if let Some(id) = &ids.imdb {
            by_imdb.entry(id.clone()).or_default().push(index);
        }
        if let Some(id) = ids.tvdb {
            by_tvdb.entry(id).or_default().push(index);
        }
        by_title.entry(key).or_default().push(index);
        films[index].add_ids(&ids);
        films[index].files.push(item);
    }
    films
}

/// Reads a file that looked like an episode as a film.
fn read_as_film(item: &mut GroupFile) {
    if item.parsed.kind != ParsedKind::Episode {
        return;
    }
    let name = file_name_of(item.file.shown_path());
    if let Some(parsed) = parse_folder(&item.file.folder, &[name], FolderKind::Movie).pop() {
        item.parsed = parsed;
    }
}

fn film_group(base: &MatchGroup, mut files: Vec<GroupFile>) -> Option<MatchGroup> {
    files.sort_by(|a, b| a.file.locator.cmp(&b.file.locator));
    files.iter_mut().for_each(read_as_film);
    let first = files.iter().find(|item| item.is_pending)?;
    let title = primary_title(&first.parsed);
    let folder = display_folder_for(&first.file.folder, &first.parsed);
    let nfos = || files.iter().filter_map(own_film_nfo);
    let nfo = nfos()
        .find(|nfo| nfo.title.is_some())
        .or_else(|| nfos().next())
        .cloned();
    let mut confidence = first.parsed.confidence;
    for item in &files {
        if confidence_rank(item.parsed.confidence) > confidence_rank(confidence) {
            confidence = item.parsed.confidence;
        }
    }
    Some(MatchGroup {
        source_id: base.source_id,
        folder,
        show_root: None,
        target: ReviewTarget::Movie,
        title: title.clone(),
        display_title: title,
        year: files.iter().find_map(|item| item.parsed.year),
        ids: ExternalIds::default(),
        parsed_ids: ExternalIds::default(),
        nfo_ids: ExternalIds::default(),
        id_conflict: None,
        query_key: String::new(),
        confidence,
        files,
        nfo,
        episode_nfos: HashMap::new(),
        season_nfos: HashMap::new(),
        mixed_folder: base.mixed_folder,
        sole_feature: base.sole_feature,
        parsed_seasons: Vec::new(),
        season_max_episodes: Vec::new(),
        max_running_number: None,
        query_titles: Vec::new(),
        separated: Vec::new(),
    })
}

/// Takes the films with their own NFO out of `group`. A file without one goes
/// with a film whose name differs only by quality, edition or part markers;
/// everything else stays in the original group.
pub(crate) fn split_own_films(mut group: MatchGroup, folder_nfos: FolderNfos) -> Vec<MatchGroup> {
    if !group.files.iter().any(|item| own_film_nfo(item).is_some()) {
        return vec![group];
    }
    let (with_nfo, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut group.files)
        .into_iter()
        .partition(|item| own_film_nfo(item).is_some());
    let mut films = cluster(with_nfo);
    let mut names: HashMap<(String, String), usize> = HashMap::new();
    for (index, film) in films.iter().enumerate() {
        for key in film.files.iter().filter_map(stem_key) {
            names.entry(key).or_insert(index);
        }
    }
    let episode_files: HashSet<u64> = group.episode_nfos.keys().copied().collect();
    let (unread, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(is_unread_film);
    let mut remaining = Vec::new();
    for item in unread.into_iter().chain(rest) {
        let without_nfo =
            !item.show_rule && item.nfo.is_none() && !episode_files.contains(&item.file.id);
        let key = stem_key(&item);
        match key.as_ref().and_then(|key| names.get(key)) {
            Some(index) if without_nfo => films[*index].files.push(item),
            _ if is_unread_film(&item) => {
                if let Some(key) = key {
                    names.entry(key).or_insert(films.len());
                }
                films.push(Film {
                    files: vec![item],
                    ..Film::default()
                });
            }
            _ => remaining.push(item),
        }
    }
    let mut groups: Vec<MatchGroup> = films
        .into_iter()
        .filter_map(|film| film_group(&group, film.files))
        .collect();
    groups.sort_by(|a, b| a.files[0].file.locator.cmp(&b.files[0].file.locator));
    if remaining.iter().any(|item| item.is_pending) {
        group.files = remaining;
        if group.target != ReviewTarget::Show {
            group.nfo = group
                .files
                .iter()
                .find_map(|item| item.nfo.clone())
                .or_else(|| folder_nfos.movie.filter(|_| !group.mixed_folder))
                .or_else(|| {
                    folder_nfos
                        .tvshow
                        .filter(|_| group.target == ReviewTarget::Unknown)
                });
        }
        groups.push(group);
    }
    mark_separated(&mut groups);
    groups
}

fn movie_of(item: &GroupFile) -> Option<u64> {
    item.links.as_ref().and_then(|link| link.movie_id)
}

/// Notes the files whose movie is shared by more than one of the groups.
fn mark_separated(groups: &mut [MatchGroup]) {
    let mut first_group: HashMap<u64, usize> = HashMap::new();
    let mut shared: HashSet<u64> = HashSet::new();
    for (index, group) in groups.iter().enumerate() {
        for movie in group.files.iter().filter_map(movie_of) {
            if *first_group.entry(movie).or_insert(index) != index {
                shared.insert(movie);
            }
        }
    }
    for group in groups {
        group.separated = group
            .files
            .iter()
            .filter(|item| item.is_pending && movie_of(item).is_some_and(|id| shared.contains(&id)))
            .map(|item| item.file.id)
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(tmdb: Option<u64>, imdb: Option<&str>) -> ExternalIds {
        ExternalIds {
            tmdb,
            imdb: imdb.map(str::to_string),
            tvdb: None,
        }
    }

    #[test]
    fn ids_must_share_one_and_contradict_none() {
        let mut film = Film::default();
        film.add_ids(&ids(Some(1), Some("tt1")));
        assert_eq!(film.same_ids(&ids(Some(1), None)), Some(true));
        assert_eq!(film.same_ids(&ids(Some(1), Some("tt2"))), Some(false));
        assert_eq!(film.same_ids(&ids(Some(2), Some("tt1"))), Some(false));
        assert_eq!(film.same_ids(&ids(Some(2), None)), Some(false));
        assert_eq!(film.same_ids(&ids(None, None)), None);
        assert_eq!(Film::default().same_ids(&ids(Some(1), None)), None);
    }
}

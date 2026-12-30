//! Matches the image files beside the videos to library items. Only names are
//! looked at; nothing is read from the source.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use velox_metadata::{
    find_episode_images, find_movie_images, find_season_images, find_show_images,
    season_folder_title,
};
use velox_model::library::{ArtworkVideo, FolderAttachment, ImageKind, MediaRef, SidecarImage};
use velox_storage::{StorageError, VeloxDatabase};

type Folders = BTreeMap<String, Vec<FolderAttachment>>;

/// Records the local posters, backdrops, logos and stills of a source's
/// library items, and drops those whose file or item is gone. Returns true when
/// something changed; only then does the library revision move.
///
/// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
pub fn sync_local_artwork(db: &VeloxDatabase, source_id: u64) -> Result<bool, StorageError> {
    db.sync_sidecar_images(source_id, plan)
}

fn parent(folder: &str) -> &str {
    folder.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn base(folder: &str) -> &str {
    folder.rsplit('/').next().unwrap_or(folder)
}

/// The folder that stands for a video: above the disc structure, if in one.
fn artwork_folder(folder: &str) -> &str {
    let mut start = 0;
    for part in folder.split('/') {
        if matches!(part, "BDMV" | "VIDEO_TS") {
            return &folder[..start.max(1) - 1];
        }
        start += part.len() + 1;
    }
    folder
}

/// Whether `folder` holds one season of the show kept in its parent.
fn is_season_folder(folder: &str) -> bool {
    let Some(title) = season_folder_title(base(folder)) else {
        return false;
    };
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let title = plain(&title);
    title.is_empty() || plain(base(parent(folder))).contains(&title)
}

/// What the videos directly in one folder are.
#[derive(Default)]
struct Contents {
    movies: BTreeSet<u64>,
    unmatched: usize,
    seasons: BTreeSet<(u64, u64)>,
}

struct Found<'a> {
    folders: &'a Folders,
    images: Vec<SidecarImage>,
}

impl Found<'_> {
    fn names(&self, folder: &str) -> Vec<&str> {
        self.folders
            .get(folder)
            .map(|files| files.iter().map(|file| file.name.as_str()).collect())
            .unwrap_or_default()
    }

    /// Records `matches`, found by name in `folder`, best first.
    fn add(&mut self, owner: MediaRef, folder: &str, matches: Vec<(ImageKind, String)>) {
        for (rank, (kind, name)) in matches.into_iter().enumerate() {
            let (folder, name) = match name.strip_prefix("../") {
                Some(name) => (parent(folder), name),
                None => (folder, name.as_str()),
            };
            self.add_file(owner, kind, folder, name, rank as u32);
        }
    }

    fn add_file(&mut self, owner: MediaRef, kind: ImageKind, folder: &str, name: &str, rank: u32) {
        let Some(file) = self
            .folders
            .get(folder)
            .and_then(|files| files.iter().find(|file| file.name == name))
        else {
            return;
        };
        let path = if folder.is_empty() {
            name.to_string()
        } else {
            format!("{folder}/{name}")
        };
        self.images.push(SidecarImage {
            owner,
            kind,
            path,
            size_bytes: file.size_bytes,
            modified_at_epoch_sec: file.modified_at_epoch_sec,
            etag: file.etag.clone(),
            rank,
        });
    }
}

fn plan(videos: &[ArtworkVideo], folders: &Folders) -> Vec<SidecarImage> {
    let mut contents: HashMap<&str, Contents> = HashMap::new();
    for video in videos {
        let entry = contents.entry(artwork_folder(&video.folder)).or_default();
        if let Some(movie) = video.movie_id {
            entry.movies.insert(movie);
        } else if video.episodes.is_empty() {
            entry.unmatched += 1;
        }
        for episode in &video.episodes {
            entry.seasons.insert((episode.show_id, episode.season_id));
        }
    }

    let mut found = Found {
        folders,
        images: Vec::new(),
    };
    // Which shows keep their files in or under each folder taken for a show's.
    let mut show_folders: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    // (show, season, season number) to the folders its episodes are in.
    let mut seasons: BTreeMap<(u64, u64, u32), BTreeSet<&str>> = BTreeMap::new();

    for video in videos {
        let folder = artwork_folder(&video.folder);
        let names = found.names(folder);
        if let Some(movie) = video.movie_id {
            let here = &contents[folder];
            let shared = here.movies.len() + here.unmatched > 1 || !here.seasons.is_empty();
            let matches = find_movie_images(&video.name, &names, shared);
            found.add(MediaRef::Movie(movie), folder, matches);
            continue;
        }
        if video.episodes.is_empty() {
            continue;
        }
        let stills = find_episode_images(&video.name, &names);
        let show_folder = if is_season_folder(folder) {
            parent(folder)
        } else {
            folder
        };
        for episode in &video.episodes {
            found.add(
                MediaRef::Episode(episode.episode_id),
                folder,
                stills.clone(),
            );
            show_folders
                .entry(show_folder)
                .or_default()
                .insert(episode.show_id);
            seasons
                .entry((episode.show_id, episode.season_id, episode.season_number))
                .or_default()
                .insert(folder);
        }
    }

    // A folder's plain `poster.jpg` speaks for a show only when nothing else
    // lives there.
    let belongs_to = |folder: &str, show: u64| {
        show_folders
            .get(folder)
            .is_some_and(|shows| shows.len() == 1 && shows.contains(&show))
            && contents.get(folder).is_none_or(|here| {
                here.movies.is_empty() && here.seasons.iter().all(|(id, _)| *id == show)
            })
    };

    for (folder, shows) in &show_folders {
        for show in shows {
            if belongs_to(folder, *show) {
                let matches = find_show_images(&found.names(folder));
                found.add(MediaRef::Show(*show), folder, matches);
            }
        }
    }

    for ((show, season, number), episode_folders) in &seasons {
        for folder in episode_folders {
            let separate = is_season_folder(folder);
            let show_folder = if separate { parent(folder) } else { folder };
            let show_entries = if belongs_to(show_folder, *show) {
                found.names(show_folder)
            } else {
                Vec::new()
            };
            let only_this_season = contents.get(folder).is_some_and(|here| {
                here.movies.is_empty() && here.seasons.iter().eq([(*show, *season)].iter())
            });
            let season_entries = if separate && only_this_season {
                found.names(folder)
            } else {
                Vec::new()
            };
            for (rank, (kind, name)) in find_season_images(*number, &show_entries, &season_entries)
                .into_iter()
                .enumerate()
            {
                let (at, name) = match name.strip_prefix("../") {
                    Some(name) => (show_folder, name),
                    None => (*folder, name.as_str()),
                };
                found.add_file(MediaRef::Season(*season), kind, at, name, rank as u32);
            }
        }
    }
    found.images
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disc_and_season_folders() {
        assert_eq!(artwork_folder("Films/A/BDMV/STREAM"), "Films/A");
        assert_eq!(artwork_folder("BDMV/STREAM"), "");
        assert_eq!(artwork_folder("Films/A"), "Films/A");
        assert!(is_season_folder("Shows/Harbor Light/Season 1"));
        assert!(is_season_folder(
            "Shows/Harbor Light/Harbor.Light.S02.1080p"
        ));
        assert!(is_season_folder("Shows/Harbor Light/Specials"));
        assert!(!is_season_folder("Shows/Harbor Light S02"));
        assert!(!is_season_folder("Shows/Harbor Light"));
    }
}

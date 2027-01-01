//! Where the session reads and keeps the tracks chosen for what is playing.

use std::sync::Arc;

use velox_model::tracks::TrackScope;
use velox_session::bars::{Bars, CropRect, FoundBars};
use velox_session::{Recalled, ResolvedMedia, TrackMemory, TrackWrite};
use velox_storage::{FileBars, StorageError, VeloxDatabase};

/// The memory of one file of a source.
struct FileMemory {
    db: Arc<VeloxDatabase>,
    source_id: u64,
    /// From the source root; empty at the root.
    folder: String,
    file_id: Option<u64>,
}

/// Gives a file that is about to play its memory.
pub(super) fn remembering(
    media: ResolvedMedia,
    db: &Arc<VeloxDatabase>,
    source_id: u64,
    path: &str,
    file_id: Option<u64>,
) -> ResolvedMedia {
    let mut segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    segments.pop();
    media.with_track_memory(Arc::new(FileMemory {
        db: Arc::clone(db),
        source_id,
        folder: segments.join("/"),
        file_id,
    }))
}

impl FileMemory {
    /// Looked up each time, so that a match made meanwhile counts.
    fn scope(&self) -> Result<TrackScope, StorageError> {
        if let Some(file_id) = self.file_id {
            if let Some(scope) = self.db.track_scope(file_id)? {
                return Ok(scope);
            }
        }
        Ok(TrackScope::Folder {
            source_id: self.source_id,
            folder: self.folder.clone(),
        })
    }

    fn read(&self) -> Result<Recalled, StorageError> {
        let choices = self.db.track_choices(&self.scope()?)?;
        let (audio_delay_ms, subtitle_delay_ms) = match self.file_id {
            Some(file_id) => self.db.file_delays(file_id)?,
            None => (0, 0),
        };
        Ok(Recalled {
            choices,
            audio_delay_ms,
            subtitle_delay_ms,
        })
    }

    fn keep(&self, write: TrackWrite) -> Result<(), StorageError> {
        match write {
            TrackWrite::Choice(slot, choice) => {
                self.db.save_track_choice(&self.scope()?, slot, &choice)
            }
            TrackWrite::Forget => self.db.forget_track_choices(&self.scope()?),
            // A file without a record has nowhere to keep a delay.
            TrackWrite::AudioDelay(delay_ms) => match self.file_id {
                Some(file_id) => self.db.set_file_audio_delay(file_id, delay_ms),
                None => Ok(()),
            },
            TrackWrite::SubtitleDelay(delay_ms) => match self.file_id {
                Some(file_id) => self.db.set_file_subtitle_delay(file_id, delay_ms),
                None => Ok(()),
            },
            TrackWrite::Bars(found) => match self.file_id {
                Some(file_id) => self.db.set_file_bars(file_id, &to_row(found)),
                None => Ok(()),
            },
        }
    }
}

fn to_row(found: FoundBars) -> FileBars {
    let Bars {
        top,
        bottom,
        left,
        right,
    } = found.bars;
    FileBars {
        top,
        bottom,
        left,
        right,
        crop: found
            .rect
            .map_or([0; 4], |rect| [rect.x, rect.y, rect.width, rect.height]),
    }
}

fn from_row(row: FileBars) -> FoundBars {
    let [x, y, width, height] = row.crop;
    FoundBars {
        bars: Bars {
            top: row.top,
            bottom: row.bottom,
            left: row.left,
            right: row.right,
        },
        rect: (width > 0 && height > 0).then_some(CropRect {
            x,
            y,
            width,
            height,
        }),
    }
}

impl TrackMemory for FileMemory {
    fn recall(&self) -> Recalled {
        self.read().unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the remembered tracks");
            Recalled::default()
        })
    }

    fn bars(&self) -> Option<FoundBars> {
        match self.db.file_bars(self.file_id?) {
            Ok(row) => row.map(from_row),
            Err(error) => {
                tracing::warn!(%error, "could not read the kept black bars");
                None
            }
        }
    }

    fn write(&self, write: TrackWrite) -> Result<(), String> {
        self.keep(write).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use velox_model::library::{SourceInput, SourceKind};
    use velox_model::tracks::{TrackChoice, TrackSlot};

    fn database(name: &str) -> (std::path::PathBuf, Arc<VeloxDatabase>, u64) {
        let dir =
            std::env::temp_dir().join(format!("velox-track-memory-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let db = VeloxDatabase::open(dir.join("library.sqlite")).expect("database");
        let source = db
            .create_source(&SourceInput {
                kind: SourceKind::Local,
                name: "films".into(),
                address: "/nowhere/films".into(),
                options: String::new(),
                credential_ref: None,
            })
            .expect("source");
        (dir, Arc::new(db), source.id)
    }

    fn memory(db: &Arc<VeloxDatabase>, source_id: u64, folder: &str) -> FileMemory {
        FileMemory {
            db: Arc::clone(db),
            source_id,
            folder: folder.into(),
            file_id: None,
        }
    }

    #[test]
    fn a_file_without_a_record_is_remembered_by_its_folder() {
        let (dir, db, source) = database("folder");
        let here = memory(&db, source, "trips/day one");
        here.write(TrackWrite::Choice(TrackSlot::Subtitle, TrackChoice::Off))
            .expect("write");
        // It has nowhere to keep a delay, which is not a failure.
        here.write(TrackWrite::AudioDelay(100)).expect("delay");

        let neighbour = memory(&db, source, "trips/day one").recall();
        assert_eq!(neighbour.choices.subtitle, Some(TrackChoice::Off));
        assert_eq!(neighbour.audio_delay_ms, 0);
        assert!(memory(&db, source, "trips").recall().choices.is_empty());

        here.write(TrackWrite::Forget).expect("forget");
        assert!(here.recall().choices.is_empty());
        drop((here, db));
        let _ = std::fs::remove_dir_all(dir);
    }
}

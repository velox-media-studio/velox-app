//! A fake player with the habits of the real one: commands run later and in
//! order, events overtake property changes, property values are read late and
//! coalesced, and an old file lingers until the next one starts.

use super::super::*;
use super::sources::{FileFacts, Sources};
use std::collections::BTreeSet;
use velox_player::{EndFileReason, MediaTrack, PlayerEvent, SubtitleRole, TrackType};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Eof,
    Buffering,
    Seekable,
    Duration,
    Position,
    Cache,
    Tracks,
    Title,
    Fence,
}

const FILE_SLOTS: [Slot; 8] = [
    Slot::Eof,
    Slot::Buffering,
    Slot::Seekable,
    Slot::Duration,
    Slot::Position,
    Slot::Cache,
    Slot::Tracks,
    Slot::Title,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    Opening,
    /// Loaded, or seeking: nothing is audible until playback restarts.
    Restarting,
    Running,
}

#[derive(Debug)]
pub struct File {
    pub entry: i64,
    pub params: LoadParams,
    pub facts: FileFacts,
    pub stage: Stage,
    pub position: u64,
    pub eof: bool,
    /// The last byte of a healthy source was read.
    pub delivered: bool,
    pub buffering: bool,
    seek_queued: Option<u64>,
    pub tracks: Vec<MediaTrack>,
}

#[derive(Debug, Default)]
pub struct FakePlayer {
    pub queued: Option<(i64, LoadParams)>,
    pub file: Option<File>,
    stopping: bool,
    entries: i64,
    pub paused: bool,
    pub speed: f64,
    pub volume: f64,
    pub muted: bool,
    pub video: bool,
    /// Duration of the previous file, still reported while the next one opens.
    old_duration: Option<u64>,
    fence: u64,
    /// Width, height, and frame rate of the picture of files loaded from now.
    pub size: Option<(u32, u32, f64)>,
    events: VecDeque<PlayerEvent>,
    changed: BTreeSet<Slot>,
}

pub fn track(id: i64, track_type: TrackType, lang: &str) -> MediaTrack {
    let kind = match track_type {
        TrackType::Video => "video",
        TrackType::Audio => "audio",
        TrackType::Subtitle => "sub",
    };
    let json = format!(
        r#"[{{"id":{id},"type":"{kind}","lang":"{lang}","selected":{}}}]"#,
        id == 1
    );
    velox_player::parse_track_list(&json)
        .unwrap_or_default()
        .remove(0)
}

impl FakePlayer {
    pub fn new() -> Self {
        Self {
            speed: 1.0,
            volume: 100.0,
            video: true,
            ..Self::default()
        }
    }

    fn change_all(&mut self) {
        self.changed.extend(FILE_SLOTS);
    }

    pub fn has_signals(&self) -> bool {
        !self.events.is_empty() || !self.changed.is_empty()
    }

    /// Will change by itself, without any time passing.
    pub fn is_busy(&self) -> bool {
        self.queued.is_some()
            || self.stopping
            || self.file.as_ref().is_some_and(|file| {
                file.seek_queued.is_some()
                    || file.stage == Stage::Opening
                    || (file.stage == Stage::Restarting && !file.buffering)
            })
    }

    /// Still holds the current file open; false once told to drop it.
    pub fn is_reading(&self) -> bool {
        !self.stopping && self.queued.is_none()
    }

    pub fn audible(&self) -> Option<&File> {
        self.file.as_ref().filter(|file| {
            self.is_reading()
                && !self.paused
                && file.stage == Stage::Running
                && !file.eof
                && !file.buffering
        })
    }

    /// Executes one command. `fail` makes it fail if it is one that may.
    pub fn run(&mut self, command: &PlayerCommand, fail: bool) -> Result<PlayerReply, String> {
        self.start_seek();
        let refused = Err("refused".to_string());
        let open = self
            .file
            .as_mut()
            .filter(|file| file.stage != Stage::Opening && !self.stopping);
        match command {
            PlayerCommand::Load(params) => {
                // Written before the load itself, so they survive its failure.
                self.speed = params.speed;
                self.volume = params.volume;
                self.muted = params.muted;
                if fail {
                    return refused;
                }
                self.entries += 1;
                self.queued = Some((self.entries, (**params).clone()));
                return Ok(PlayerReply::Entry(self.entries));
            }
            PlayerCommand::Stop => {
                self.queued = None;
                self.stopping = self.file.is_some();
            }
            PlayerCommand::SetPaused(paused) => self.paused = *paused,
            // Nothing here waits for data by time.
            PlayerCommand::SetCacheWait(_) => {}
            PlayerCommand::SetVolume(volume) => self.volume = *volume,
            _ if fail && !matches!(command, PlayerCommand::Query(_) | PlayerCommand::Fence(_)) => {
                return refused;
            }
            PlayerCommand::SetSpeed(speed) => self.speed = *speed,
            PlayerCommand::SetMuted(muted) => self.muted = *muted,
            PlayerCommand::SetVideo(video) => self.video = *video != VideoTrack::Off,
            PlayerCommand::SetAudio(id) => {
                if let Some(file) = open {
                    select(&mut file.tracks, TrackType::Audio, Some(*id));
                    self.changed.insert(Slot::Tracks);
                }
            }
            PlayerCommand::SetSubtitle(id) => {
                if let Some(file) = open {
                    select(&mut file.tracks, TrackType::Subtitle, *id);
                    self.changed.insert(Slot::Tracks);
                }
            }
            PlayerCommand::Seek { target, .. } => match open {
                Some(file) if file.facts.seekable => {
                    let position = match target {
                        SeekTarget::Absolute(ms) => *ms,
                        SeekTarget::Relative(ms) => file.position.saturating_add_signed(*ms),
                    };
                    file.seek_queued = Some(position.min(file.facts.last_frame()));
                }
                _ => return refused,
            },
            PlayerCommand::AddSubtitle {
                path, select: pick, ..
            } => match open {
                Some(file) => {
                    let id = file
                        .tracks
                        .iter()
                        .filter(|t| t.track_type == TrackType::Subtitle);
                    let id = id.count() as i64 + 1;
                    let mut added = track(id, TrackType::Subtitle, "und");
                    added.is_selected = false;
                    added.is_external = true;
                    added.external_filename = Some(path.clone());
                    file.tracks.push(added);
                    if *pick {
                        select(&mut file.tracks, TrackType::Subtitle, Some(id));
                    }
                    self.changed.insert(Slot::Tracks);
                }
                None => return refused,
            },
            PlayerCommand::AddAudio {
                url, select: pick, ..
            } => match open {
                Some(file) => {
                    let id = file
                        .tracks
                        .iter()
                        .filter(|t| t.track_type == TrackType::Audio);
                    let id = id.count() as i64 + 1;
                    let mut added = track(id, TrackType::Audio, "und");
                    added.is_selected = false;
                    added.is_external = true;
                    added.external_filename = Some(url.clone());
                    file.tracks.push(added);
                    if *pick {
                        select(&mut file.tracks, TrackType::Audio, Some(id));
                    }
                    self.changed.insert(Slot::Tracks);
                }
                None => return refused,
            },
            PlayerCommand::Query(kind) => {
                let mut props: Vec<Prop> = FILE_SLOTS
                    .iter()
                    .filter(|slot| {
                        *kind == QueryKind::Full
                            || matches!(slot, Slot::Eof | Slot::Duration | Slot::Position)
                    })
                    .map(|slot| self.read(*slot))
                    .collect();
                let busy = |file: &File| file.stage != Stage::Running;
                props.push(Prop::Seeking(self.file.as_ref().is_some_and(busy)));
                return Ok(PlayerReply::Props(props));
            }
            PlayerCommand::Fence(number) => {
                self.fence = *number;
                self.changed.insert(Slot::Fence);
            }
            PlayerCommand::SetSecondarySubtitle(id) => {
                if let Some(file) = open {
                    select_as(&mut file.tracks, SubtitleRole::Secondary, *id);
                    self.changed.insert(Slot::Tracks);
                }
            }
            PlayerCommand::Run(args) => match (args[0].as_str(), open) {
                ("af-command", _) => {}
                // A frame forward is played, so nothing announces it.
                ("frame-step", Some(file)) => {
                    file.position = (file.position + 40).min(file.facts.last_frame());
                    self.changed.insert(Slot::Position);
                }
                ("frame-back-step", Some(file)) => {
                    file.seek_queued = Some(file.position.saturating_sub(40));
                }
                ("sub-seek", Some(file)) if file.facts.seekable => {
                    let step = if args[1] == "-1" { -2000 } else { 2000 };
                    let position = file.position.saturating_add_signed(step);
                    file.seek_queued = Some(position.min(file.facts.last_frame()));
                }
                _ => return refused,
            },
            PlayerCommand::SetAudioDelay(_)
            | PlayerCommand::SetSubtitleDelay(_)
            | PlayerCommand::SetSubtitlesHidden(_)
            | PlayerCommand::ReloadAudio
            | PlayerCommand::SetOption { .. } => {}
        }
        Ok(PlayerReply::Done)
    }

    fn start_seek(&mut self) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        if let Some(target) = file.seek_queued.take() {
            file.position = target;
            file.eof = false;
            file.delivered = false;
            file.buffering = false;
            file.stage = Stage::Restarting;
            self.events.push_back(PlayerEvent::Seek);
            self.changed
                .extend([Slot::Eof, Slot::Position, Slot::Buffering]);
        }
    }

    pub fn end_file(&mut self, reason: EndFileReason, error_code: i64) {
        let Some(file) = self.file.take() else {
            return;
        };
        self.stopping = false;
        self.old_duration = file.facts.shown_duration();
        self.events.push_back(PlayerEvent::EndFile {
            entry_id: file.entry,
            reason,
            error_code,
        });
        self.change_all();
    }

    /// One turn of the player's own loop, `elapsed` later.
    pub fn turn(&mut self, elapsed: u64, sources: &Sources) {
        if self.file.is_some() && (self.stopping || self.queued.is_some()) {
            self.end_file(EndFileReason::Stop, 0);
            return;
        }
        if let Some((entry, params)) = self.queued.take() {
            let facts = sources.facts(&params.url);
            self.events
                .push_back(PlayerEvent::StartFile { entry_id: entry });
            self.paused = params.paused;
            self.video = params.video;
            self.file = Some(File {
                entry,
                stage: Stage::Opening,
                position: params.start_ms.unwrap_or(0).min(facts.last_frame()),
                params,
                facts,
                eof: false,
                delivered: false,
                buffering: false,
                seek_queued: None,
                tracks: Vec::new(),
            });
            self.change_all();
            return;
        }
        self.start_seek();
        let Some(file) = self.file.as_mut() else {
            return;
        };
        // Where the data stops right now, and whether the player sees an end.
        let (limit, cut) = sources.reach(&file.params.url, file.position, &file.facts);
        match file.stage {
            Stage::Opening if file.facts.broken || cut => {
                self.end_file(EndFileReason::Error, -13);
            }
            Stage::Opening => {
                file.stage = Stage::Restarting;
                file.tracks = vec![
                    track(1, TrackType::Video, "und"),
                    track(1, TrackType::Audio, "en"),
                    track(2, TrackType::Audio, "ja"),
                    track(1, TrackType::Subtitle, "en"),
                    track(2, TrackType::Subtitle, "ja"),
                ];
                if let Some((width, height, fps)) = self.size {
                    file.tracks[0].width = Some(width);
                    file.tracks[0].height = Some(height);
                    file.tracks[0].fps = Some(fps);
                }
                for (kind, choice) in [
                    (TrackType::Audio, file.params.audio),
                    (TrackType::Subtitle, file.params.subtitle),
                ] {
                    match choice {
                        LoadTrack::Auto => {}
                        LoadTrack::Off => select(&mut file.tracks, kind, None),
                        LoadTrack::Id(id) => select(&mut file.tracks, kind, Some(id)),
                    }
                }
                if !file.params.video {
                    select(&mut file.tracks, TrackType::Video, None);
                }
                if let LoadTrack::Id(id) = file.params.secondary_subtitle {
                    select_as(&mut file.tracks, SubtitleRole::Secondary, Some(id));
                }
                self.old_duration = None;
                self.events.push_back(PlayerEvent::FileLoaded);
                self.change_all();
            }
            Stage::Restarting => {
                file.stage = Stage::Running;
                self.events.push_back(PlayerEvent::PlaybackRestart);
                self.changed.extend([Slot::Position, Slot::Cache]);
            }
            Stage::Running if self.paused || file.eof || elapsed == 0 => {}
            Stage::Running => {
                let before = (file.position, file.buffering);
                let moved = file.position + (elapsed as f64 * self.speed) as u64;
                file.position = moved.min(limit);
                file.buffering = false;
                if moved >= limit {
                    let last = file.facts.last_frame();
                    if limit == last || cut {
                        file.eof = true;
                        file.delivered = limit == last && !cut;
                        self.changed.insert(Slot::Eof);
                    } else {
                        file.buffering = true;
                    }
                }
                if before.0 != file.position {
                    self.changed.extend([Slot::Position, Slot::Cache]);
                }
                if before.1 != file.buffering {
                    self.changed.insert(Slot::Buffering);
                }
            }
        }
    }

    fn read(&self, slot: Slot) -> Prop {
        let file = self.file.as_ref();
        let open = file.filter(|file| file.stage != Stage::Opening);
        match slot {
            Slot::Eof => Prop::EofReached(open.is_some_and(|file| file.eof)),
            Slot::Buffering => Prop::Buffering(open.is_some_and(|file| file.buffering)),
            Slot::Seekable => Prop::Seekable(open.is_some_and(|file| file.facts.seekable)),
            Slot::Duration => Prop::Duration(match open {
                Some(file) => file.facts.shown_duration(),
                None => self.old_duration,
            }),
            Slot::Position => Prop::Position(open.map(|file| file.position)),
            Slot::Cache => Prop::CacheEnd(open.map(|file| file.position + 10_000)),
            Slot::Tracks => Prop::Tracks(open.map(|f| f.tracks.clone()).unwrap_or_default()),
            Slot::Title => Prop::Title(open.map(|file| file.params.title.clone())),
            Slot::Fence => unreachable!("a fence is not a file property"),
        }
    }

    /// Next signal in delivery order: all events, then changed properties with
    /// the value they have now.
    pub fn take_signal(&mut self, pick: usize) -> Option<PlayerSignal> {
        if let Some(event) = self.events.pop_front() {
            return Some(PlayerSignal::Event(event));
        }
        let slot = *self.changed.iter().nth(pick % self.changed.len().max(1))?;
        self.changed.remove(&slot);
        Some(match slot {
            Slot::Fence => PlayerSignal::Fence(self.fence),
            slot => PlayerSignal::Prop(self.read(slot)),
        })
    }
}

fn select(tracks: &mut [MediaTrack], kind: TrackType, id: Option<i64>) {
    if kind == TrackType::Subtitle {
        return select_as(tracks, SubtitleRole::Primary, id);
    }
    for track in tracks.iter_mut().filter(|t| t.track_type == kind) {
        track.is_selected = Some(track.id) == id;
    }
}

/// A subtitle shows in one role only; the newest choice wins.
fn select_as(tracks: &mut [MediaTrack], role: SubtitleRole, id: Option<i64>) {
    for track in tracks
        .iter_mut()
        .filter(|t| t.track_type == TrackType::Subtitle)
    {
        let has_role =
            track.is_selected && track.subtitle_role.unwrap_or(SubtitleRole::Primary) == role;
        if Some(track.id) == id {
            track.is_selected = true;
            track.subtitle_role = Some(role);
        } else if has_role {
            track.is_selected = false;
            track.subtitle_role = None;
        }
    }
}

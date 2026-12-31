//! Remembered track choices: what is recalled for a media, how it is applied
//! to the file being played, and what is written when the user chooses.
//!
//! Only the user's own choices are written. A recalled choice is applied to a
//! slot until the user (or a retry keeping what plays) settles it.

use super::attempt::Content;
use super::player::Sent;
use super::subtitle_rules::{stem, RemoteCandidate};
use super::subtitles::Wish;
use super::track_match::{
    best_match, describe, describe_subtitle_file, file_tag, language_of, place, player_languages,
};
use super::*;
use crate::subtitles::{classify_subtitle_suffix, split_relative_path};
use velox_model::tracks::{TrackChoice, TrackDescription, TrackSlot};
use velox_player::{MediaTrack, SubtitleRole, TrackType};

#[derive(Debug, Default)]
struct Slots<T> {
    audio: T,
    subtitle: T,
    secondary: T,
}

impl<T> Slots<T> {
    fn get_mut(&mut self, slot: TrackSlot) -> &mut T {
        match slot {
            TrackSlot::Audio => &mut self.audio,
            TrackSlot::Subtitle => &mut self.subtitle,
            TrackSlot::SecondarySubtitle => &mut self.secondary,
        }
    }
}

/// Belongs to the content, so it survives a reload and a retry.
#[derive(Debug, Default)]
pub(super) struct Memory {
    recalled: Option<Box<Recalled>>,
    /// The media was asked once; asking again changes nothing.
    asked: bool,
    /// Slots the recalled choice no longer has a say in.
    settled: Slots<bool>,
    /// Chosen before the tracks were known, to be written once they are.
    unwritten: Slots<Option<Option<i64>>>,
    audio_delay_set: bool,
    subtitle_delay_set: bool,
    unwritten_audio_delay: bool,
    unwritten_subtitle_delay: bool,
    forget: bool,
}

impl Memory {
    pub fn settle(&mut self, slot: TrackSlot) {
        *self.settled.get_mut(slot) = true;
    }

    /// Before a media is resolved again: whatever is selected now is restored
    /// as it is, so the recalled choice must not replace it.
    pub fn settle_playing(&mut self, audio: Option<i64>, subtitle: &Wish, secondary: &Wish) {
        self.settled.audio |= audio.is_some();
        self.settled.subtitle |= *subtitle != Wish::Auto;
        self.settled.secondary |= *secondary != Wish::Auto;
    }

    /// The recalled choice for a slot, while it still has a say.
    fn choice(&self, slot: TrackSlot) -> Option<&TrackChoice> {
        let settled = match slot {
            TrackSlot::Audio => self.settled.audio,
            TrackSlot::Subtitle => self.settled.subtitle,
            TrackSlot::SecondarySubtitle => self.settled.secondary,
        };
        let choice = self.recalled.as_ref()?.choices.slot(slot);
        choice.filter(|_| !settled)
    }

    fn wanted(&self, slot: TrackSlot) -> Option<&TrackDescription> {
        match self.choice(slot)? {
            TrackChoice::Track(wanted) => Some(wanted),
            TrackChoice::Off => None,
        }
    }

    /// Among downloads of the same language, the one tagged like the
    /// remembered file comes first.
    pub fn put_remembered_tag_first(&self, video: &str, candidates: &mut [RemoteCandidate]) {
        let Some(wanted) = self.wanted(TrackSlot::Subtitle) else {
            return;
        };
        let Some(tag) = wanted.external_tag.as_deref() else {
            return;
        };
        let video = stem(split_relative_path(video).1);
        candidates.sort_by_key(|candidate| {
            let language = language_of(candidate.tags.language.as_deref(), None);
            let same = language == wanted.language
                && file_tag(&candidate.sort_name, video).as_deref() == Some(tag);
            !same
        });
    }
}

/// What the load can be told ahead of knowing the tracks.
#[derive(Debug, Default)]
pub(super) struct LoadHints {
    pub audio: LoadTrack,
    pub subtitle: LoadTrack,
    pub secondary: LoadTrack,
    pub audio_languages: Option<String>,
    pub subtitle_languages: Option<String>,
}

/// The remembered language ahead of the preferred ones.
fn languages(wanted: &TrackDescription, preferred: &[String]) -> Option<String> {
    let mut codes = player_languages(wanted.language.as_deref()?);
    codes.extend(preferred.iter().cloned());
    Some(codes.join(","))
}

impl Content {
    /// Takes what the media remembers, the first time it is asked.
    pub(super) fn take_recalled(&mut self, recalled: Option<Box<Recalled>>) {
        if self.memory.asked {
            return;
        }
        let Some(mut recalled) = recalled else {
            return;
        };
        if self.memory.forget {
            recalled.choices = Default::default();
        }
        self.memory.asked = true;
        if !self.memory.audio_delay_set {
            self.audio_delay_ms = recalled.audio_delay_ms;
        }
        if !self.memory.subtitle_delay_set {
            self.subtitle_delay_ms = recalled.subtitle_delay_ms;
        }
        self.memory.recalled = Some(recalled);
        // Off needs no tracks to be known.
        if self.memory.choice(TrackSlot::Subtitle) == Some(&TrackChoice::Off)
            && self.subtitle == Wish::Auto
        {
            self.subtitle = Wish::Off;
        }
    }

    /// Track numbers when the file is the one the choice was made in, else
    /// the language.
    pub(super) fn load_hints(&self, file_id: Option<u64>, config: &PlayerConfig) -> LoadHints {
        let mut hints = LoadHints::default();
        let same_file = |wanted: &TrackDescription| {
            file_id.is_some() && wanted.file_id == file_id && !wanted.external
        };
        if let Some(wanted) = self.memory.wanted(TrackSlot::Audio) {
            if self.audio.is_none() {
                if same_file(wanted) {
                    hints.audio = LoadTrack::Id(wanted.track_id);
                } else {
                    hints.audio_languages = languages(wanted, &config.preferred_audio_languages);
                }
            }
        }
        if let Some(wanted) = self.memory.wanted(TrackSlot::Subtitle) {
            if self.subtitle == Wish::Auto {
                if same_file(wanted) {
                    hints.subtitle = LoadTrack::Id(wanted.track_id);
                } else {
                    let preferred = &config.subtitle.preferred_languages;
                    hints.subtitle_languages = languages(wanted, preferred);
                }
            }
        }
        if let Some(wanted) = self.memory.wanted(TrackSlot::SecondarySubtitle) {
            let id = LoadTrack::Id(wanted.track_id);
            if self.secondary == Wish::Auto && same_file(wanted) && hints.subtitle != id {
                hints.secondary = id;
            }
        }
        hints
    }

    /// Every subtitle that could be selected now, described.
    fn subtitle_candidates(&self, tracks: &[MediaTrack]) -> Vec<(Wish, TrackDescription)> {
        let video = stem(split_relative_path(&self.filename).1);
        let mut candidates: Vec<(Wish, TrackDescription)> = Vec::new();
        for track in tracks {
            if track.track_type != TrackType::Subtitle {
                continue;
            }
            // Files prepared here are described from what is known of them,
            // whether or not the player has them yet.
            let ours = track.external_filename.as_deref().is_some_and(|path| {
                self.subtitles
                    .files
                    .iter()
                    .any(|added| added.file.path == path)
            });
            if !ours {
                candidates.push((Wish::Track(track.id), describe(track)));
            }
        }
        for added in &self.subtitles.files {
            let title = Some(added.title()).filter(|title| !title.is_empty());
            let name = added.sort_name();
            let tag = file_tag(name, video);
            let tagged = classify_subtitle_suffix(tag.as_deref().unwrap_or_default());
            let codec = [name, &added.file.path]
                .iter()
                .find_map(|name| name.rsplit_once('.').map(|(_, ext)| ext));
            let forced = added.forced() || tagged.forced;
            let mut description = describe_subtitle_file(title, added.language(), codec, forced);
            description.external_tag = tag;
            candidates.push((Wish::File(added.file.file), description));
        }
        // The same order every time, however downloads arrive.
        candidates.sort_by(|a, b| {
            let key = |d: &TrackDescription| (d.external, d.external_tag.clone(), d.track_id);
            key(&a.1).cmp(&key(&b.1))
        });
        let mut numbered: Vec<(usize, TrackDescription)> = candidates
            .iter()
            .enumerate()
            .map(|(index, (_, description))| (index, description.clone()))
            .collect();
        place(&mut numbered);
        for (index, description) in numbered {
            candidates[index].1 = description;
        }
        candidates
    }

    /// The player's number for a subtitle, once it has one.
    fn track_of(&self, wish: &Wish, tracks: &[MediaTrack]) -> Option<i64> {
        match wish {
            Wish::Track(id) => Some(*id),
            Wish::File(file) => {
                let added = self.subtitles.files.iter().find(|a| a.file.file == *file)?;
                let path = Some(added.file.path.as_str());
                tracks
                    .iter()
                    .filter(|track| track.track_type == TrackType::Subtitle)
                    .find(|track| track.external_filename.as_deref() == path)
                    .map(|track| track.id)
            }
            Wish::Auto | Wish::Off => None,
        }
    }
}

fn audio_candidates(tracks: &[MediaTrack]) -> Vec<(i64, TrackDescription)> {
    let audio = tracks.iter().filter(|t| t.track_type == TrackType::Audio);
    let mut candidates: Vec<_> = audio.map(|t| (t.id, describe(t))).collect();
    place(&mut candidates);
    candidates
}

fn selected_subtitle(tracks: &[MediaTrack], role: SubtitleRole) -> Option<i64> {
    let selected = tracks.iter().find(|track| {
        track.track_type == TrackType::Subtitle
            && track.is_selected
            && (track.subtitle_role == Some(SubtitleRole::Secondary))
                == (role == SubtitleRole::Secondary)
    });
    selected.map(|track| track.id)
}

impl<R: Clone> SessionCore<R> {
    /// Subtitle languages for ranking companion files: the remembered one
    /// first. `downloads` also counts the second subtitle's language, after
    /// the preferred ones.
    pub(super) fn subtitle_preferences(&self, downloads: bool) -> Vec<String> {
        let preferred = &self.config.subtitle.preferred_languages;
        let Some(attempt) = &self.attempt else {
            return preferred.clone();
        };
        let memory = &attempt.content.memory;
        let language = |slot| memory.wanted(slot).and_then(|w| w.language.clone());
        let mut all: Vec<String> = language(TrackSlot::Subtitle).into_iter().collect();
        all.extend(preferred.iter().cloned());
        if downloads {
            all.extend(language(TrackSlot::SecondarySubtitle));
        }
        all
    }

    /// Selects what stands for the recalled choices among the tracks and
    /// subtitle files known now. Without a match nothing is touched.
    pub(super) fn apply_memory(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        if !attempt.ready || content.restore.is_some() || attempt.mirror.tracks.is_empty() {
            return;
        }
        let file_id = attempt.origin.file_id;
        let tracks = &attempt.mirror.tracks;
        let mut commands = Vec::new();

        let audio = content.memory.wanted(TrackSlot::Audio);
        let audio = audio.filter(|_| content.audio.is_none());
        let audio = audio.and_then(|w| best_match(w, &audio_candidates(tracks), file_id));

        let (wishes, candidates): (Vec<Wish>, Vec<(usize, TrackDescription)>) = content
            .subtitle_candidates(tracks)
            .into_iter()
            .enumerate()
            .map(|(index, (wish, description))| (wish, (index, description)))
            .unzip();
        let pick = |slot| {
            let wanted = content.memory.wanted(slot)?;
            best_match(wanted, &candidates, file_id).map(|index| wishes[index].clone())
        };
        let primary = pick(TrackSlot::Subtitle);
        let mut secondary = pick(TrackSlot::SecondarySubtitle);

        let primary_track = match &primary {
            Some(wish) => content.track_of(wish, tracks),
            None => selected_subtitle(tracks, SubtitleRole::Primary),
        };
        // Two selections of one subtitle leave only the first.
        let doubled = secondary.as_ref().is_some_and(|wish| {
            let shown = primary.as_ref().unwrap_or(&content.subtitle);
            wish == shown
                || content
                    .track_of(wish, tracks)
                    .is_some_and(|id| Some(id) == primary_track)
        });
        if doubled {
            secondary = None;
        }

        let selected_audio = velox_player::selected_audio(tracks);
        let selected_primary = selected_subtitle(tracks, SubtitleRole::Primary);
        let selected_secondary = selected_subtitle(tracks, SubtitleRole::Secondary);

        if let Some(id) = audio {
            content.audio = Some(id);
            if selected_audio != Some(id) {
                commands.push((PlayerCommand::SetAudio(id), Sent::Audio(None)));
            }
        }
        if let Some(wish) = primary {
            let id = content.track_of(&wish, &attempt.mirror.tracks);
            content.subtitle = wish;
            if let Some(id) = id.filter(|id| Some(*id) != selected_primary) {
                let sent = Sent::SubtitleTrack(SubtitleRole::Primary, Wish::Auto);
                commands.push((PlayerCommand::SetSubtitle(Some(id)), sent));
            }
        }
        if let Some(wish) = secondary {
            let id = content.track_of(&wish, &attempt.mirror.tracks);
            content.secondary = wish;
            if let Some(id) = id.filter(|id| Some(*id) != selected_secondary) {
                attempt.secondary_sent = Some(id);
                let sent = Sent::SubtitleTrack(SubtitleRole::Secondary, Wish::Off);
                commands.push((PlayerCommand::SetSecondarySubtitle(Some(id)), sent));
            }
        } else if doubled
            && content
                .memory
                .wanted(TrackSlot::SecondarySubtitle)
                .is_some()
        {
            content.secondary = Wish::Auto;
            if selected_secondary.is_some() {
                attempt.secondary_sent = None;
                let sent = Sent::SubtitleTrack(SubtitleRole::Secondary, Wish::Auto);
                commands.push((PlayerCommand::SetSecondarySubtitle(None), sent));
            }
        }

        for (command, sent) in commands {
            match (&command, self.attempt.as_mut()) {
                (PlayerCommand::SetAudio(id), Some(attempt)) => attempt.mirror.select_audio(*id),
                (PlayerCommand::SetSubtitle(id), Some(attempt)) => {
                    attempt.mirror.select_subtitle(*id, SubtitleRole::Primary);
                }
                (PlayerCommand::SetSecondarySubtitle(id), Some(attempt)) => {
                    attempt.mirror.select_subtitle(*id, SubtitleRole::Secondary);
                }
                _ => {}
            }
            self.dirty = true;
            self.send(command, sent);
        }
    }

    /// The user selected a track, or turned subtitles off with `None`.
    pub(super) fn remember_choice(&mut self, slot: TrackSlot, id: Option<i64>) {
        let remember = self.config.remember_tracks;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        attempt.content.memory.settle(slot);
        if remember {
            *attempt.content.memory.unwritten.get_mut(slot) = Some(id);
            self.flush_memory();
        }
    }

    pub(super) fn remember_audio_delay(&mut self) {
        let remember = self.config.remember_tracks;
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.content.memory.audio_delay_set = true;
            attempt.content.memory.unwritten_audio_delay = remember;
            self.flush_memory();
        }
    }

    pub(super) fn remember_subtitle_delay(&mut self) {
        let remember = self.config.remember_tracks;
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.content.memory.subtitle_delay_set = true;
            attempt.content.memory.unwritten_subtitle_delay = remember;
            self.flush_memory();
        }
    }

    /// What plays stays as it is; only what is kept goes.
    pub(super) fn forget_choices(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let memory = &mut attempt.content.memory;
        memory.forget = true;
        memory.unwritten = Slots::default();
        if let Some(recalled) = memory.recalled.as_mut() {
            recalled.choices = Default::default();
        }
        self.flush_memory();
    }

    /// Writes what can be written by now: delays need the media, track
    /// choices need its tracks too.
    pub(super) fn flush_memory(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let Some(media) = content.media else {
            return;
        };
        let mut writes = Vec::new();
        if std::mem::take(&mut content.memory.forget) {
            // Kept as the answer, so that a late recall cannot bring it back.
            content.memory.asked = true;
            writes.push(TrackWrite::Forget);
        }
        if std::mem::take(&mut content.memory.unwritten_audio_delay) {
            writes.push(TrackWrite::AudioDelay(content.audio_delay_ms));
        }
        if std::mem::take(&mut content.memory.unwritten_subtitle_delay) {
            writes.push(TrackWrite::SubtitleDelay(content.subtitle_delay_ms));
        }
        let tracks_known = attempt.ready && !attempt.mirror.tracks.is_empty();
        for slot in [
            TrackSlot::Audio,
            TrackSlot::Subtitle,
            TrackSlot::SecondarySubtitle,
        ] {
            let Some(id) = *content.memory.unwritten.get_mut(slot) else {
                continue;
            };
            let choice = match id {
                None => Some(TrackChoice::Off),
                Some(_) if !tracks_known => continue,
                Some(id) => {
                    let tracks = &attempt.mirror.tracks;
                    let found = if slot == TrackSlot::Audio {
                        let candidates = audio_candidates(tracks);
                        candidates.into_iter().find(|(track, _)| *track == id)
                    } else {
                        let candidates = content.subtitle_candidates(tracks);
                        let found = candidates
                            .into_iter()
                            .find(|(wish, _)| content.track_of(wish, tracks) == Some(id));
                        found.map(|(_, description)| (id, description))
                    };
                    found.map(|(id, mut description)| {
                        description.track_id = id;
                        description.file_id = attempt.origin.file_id;
                        TrackChoice::Track(description)
                    })
                }
            };
            *content.memory.unwritten.get_mut(slot) = None;
            writes.extend(choice.map(|choice| TrackWrite::Choice(slot, choice)));
        }
        for write in writes {
            self.emit(Effect::Remember { media, write });
        }
    }
}

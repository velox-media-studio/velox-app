//! Picture, sound, and subtitle settings, frame and line steps, and the A-B
//! loop.
//!
//! Settings are whole values: the core works out what changed. They belong to
//! the session, so they outlast files, retries, and reloads; the loop belongs
//! to the content of one file.

use super::attempt::Phase;
use super::player::Sent;
use super::track_match::language_of;
use super::*;
use velox_player::{
    config::subtitle_font, config::SubtitleFont, needs_light_rendering, placed_properties,
    selected_secondary_subtitle, selected_subtitle, HwDecodeMode, MediaTrack, PictureSettings,
    SeekMode, SoundSettings, SubtitlePlacement, SubtitleStyle, TrackType, VideoFit,
    LIGHT_RENDERING,
};
use velox_preview::bars::{BarsReport, CropRect, FoundBars};

/// Least time between two rounds of changes, so that a dragged slider does not
/// send every value it passes.
pub(super) const ADJUST_INTERVAL_MS: u64 = 100;
/// When to ask for the position after a step the player takes by itself.
const JUMP_CHECK_MS: u64 = 300;
/// The player loops only when it runs into the end point. A loop end set this
/// close ahead of the shown position, or behind it, starts the loop by a seek.
const LOOP_MARGIN_MS: u64 = 500;
/// How far a local file is read ahead for the lines of an embedded subtitle.
/// Less than a network stream, which has drops to ride out.
const SUBTITLE_AHEAD_SECS: u32 = 30;
/// The player stops decoding at the loop end a little before it gets there, and
/// taking the end away then does not make it read on: it reports the end of the
/// file. Measured at one video frame for a file without sound; this leaves room
/// for the queues of a real output, which grow with the speed.
const LOOP_RELEASE_MS: u64 = 1_000;

const NOT_LOADED: CommandError = CommandError::InvalidState("no media is loaded");
const NOT_SEEKABLE: CommandError = CommandError::InvalidState("stream is not seekable");

pub(super) struct Adjust {
    /// HDR and hardware decoding are not read from here but from the config.
    pub(super) picture: PictureSettings,
    pub sound: SoundSettings,
    pub style: SubtitleStyle,
    pub placement: SubtitlePlacement,
    /// Property values the player has.
    pub(super) sent: BTreeMap<&'static str, String>,
    /// The sound the text of the filter chain describes. A seek rebuilds the
    /// filters from it and forgets what commands changed since.
    written: SoundSettings,
    /// The sound the running filters have.
    applied: SoundSettings,
    /// A command to a filter failed, so `applied` is a guess.
    stale: bool,
    loop_sent: [String; 2],
    /// Whether the player reads ahead for an embedded subtitle.
    reading_ahead: bool,
    /// Light rendering was written for a file the player may still hold.
    light_held: bool,
    /// `hdr-compute-peak` changed in the config while light rendering was
    /// held, and has yet to be written.
    peak_owed: bool,
    next_send: u64,
    waiting: bool,
    jump_check: Option<u64>,
    /// The last step or line jump sent.
    step: Option<CommandId>,
}

impl Adjust {
    pub fn new(config: &PlayerConfig) -> Self {
        let picture = PictureSettings::default();
        let style = SubtitleStyle::default();
        let placement = SubtitlePlacement::default();
        // What the player was created with.
        let font = SubtitleFont::named(config.subtitle.font_family.clone());
        let sent = placed_properties(&picture, &style, placement, &font, false)
            .into_iter()
            .chain([("video-crop", String::new())])
            .collect();
        Self {
            picture,
            sound: SoundSettings::default(),
            style,
            placement,
            sent,
            written: SoundSettings::default(),
            applied: SoundSettings::default(),
            stale: false,
            loop_sent: ["no".into(), "no".into()],
            reading_ahead: false,
            light_held: false,
            peak_owed: false,
            next_send: 0,
            waiting: false,
            jump_check: None,
            step: None,
        }
    }
}

fn check_range(field: Option<&'static str>) -> Result<(), CommandError> {
    match field {
        Some(field) => Err(CommandError::invalid(field, "out of range")),
        None => Ok(()),
    }
}

fn seconds(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

impl<R: Clone> SessionCore<R> {
    pub(super) fn check_adjust(&self, command: &AdjustCommand) -> Result<(), CommandError> {
        match command {
            AdjustCommand::Picture(picture) => check_range(picture.invalid_field()),
            AdjustCommand::Sound(sound) => check_range(sound.invalid_field()),
            AdjustCommand::SubtitleStyle(style) => check_range(style.invalid_field()),
            AdjustCommand::SubtitlePlacement(placement) => check_range(placement.invalid_field()),
            AdjustCommand::StepFrame { backward } => self.check_step(*backward),
            AdjustCommand::StepSubtitle { .. } => self.check_step(true),
            AdjustCommand::SetLoopStart(ms) => {
                let end = self.check_loop_point(*ms)?.end_ms;
                match end.is_some_and(|end| *ms >= end) {
                    true => Err(CommandError::invalid(
                        "loop start",
                        "must be before the loop end",
                    )),
                    false => Ok(()),
                }
            }
            AdjustCommand::SetLoopEnd(ms) => match self.check_loop_point(*ms)?.start_ms {
                Some(start) if *ms > start => Ok(()),
                Some(_) => Err(CommandError::invalid(
                    "loop end",
                    "must be after the loop start",
                )),
                None => Err(CommandError::invalid(
                    "loop end",
                    "set the loop start first",
                )),
            },
            AdjustCommand::ClearLoop => Ok(()),
        }
    }

    fn check_step(&self, needs_seek: bool) -> Result<(), CommandError> {
        let attempt = self.attempt.as_ref().ok_or(NOT_LOADED)?;
        if !attempt.is_open() || attempt.unloaded {
            return Err(NOT_LOADED);
        }
        match needs_seek && !attempt.mirror.seekable {
            true => Err(NOT_SEEKABLE),
            false => Ok(()),
        }
    }

    fn check_loop_point(&self, ms: u64) -> Result<velox_player::AbLoop, CommandError> {
        let attempt = self
            .attempt
            .as_ref()
            .filter(|a| !matches!(a.phase, Phase::OpenFailed(_)))
            .ok_or(NOT_LOADED)?;
        if attempt.is_open() && attempt.ready && !attempt.mirror.seekable {
            return Err(NOT_SEEKABLE);
        }
        match attempt.mirror.duration_ms {
            Some(duration) if ms > duration => Err(CommandError::invalid(
                "loop point",
                "is past the end of the file",
            )),
            _ => Ok(attempt.content.ab_loop),
        }
    }

    pub(super) fn run_adjust(&mut self, command: AdjustCommand) {
        self.dirty = true;
        match command {
            AdjustCommand::Picture(picture) => {
                self.retry_refused();
                let mut config = self.config.clone();
                config.enable_hdr_passthrough = picture.hdr_passthrough;
                config.hwdec = match (picture.hardware_decoding, config.hwdec) {
                    (false, _) => Some(HwDecodeMode::SoftwareOnly),
                    (true, Some(HwDecodeMode::SoftwareOnly)) => None,
                    (true, other) => other,
                };
                self.adjust.picture = picture;
                if config != self.config {
                    self.update_config(config);
                }
            }
            AdjustCommand::Sound(sound) => {
                self.retry_refused();
                self.adjust.sound = sound;
            }
            AdjustCommand::SubtitleStyle(style) => {
                self.retry_refused();
                self.adjust.style = style;
            }
            AdjustCommand::SubtitlePlacement(placement) => {
                self.retry_refused();
                self.adjust.placement = placement;
            }
            AdjustCommand::StepFrame { backward } => self.step_frame(backward),
            AdjustCommand::StepSubtitle { backward } => self.step_subtitle(backward),
            AdjustCommand::SetLoopStart(ms) => {
                if let Some(attempt) = self.attempt.as_mut() {
                    attempt.content.ab_loop.start_ms = Some(ms);
                }
            }
            AdjustCommand::SetLoopEnd(ms) => self.set_loop_end(ms),
            AdjustCommand::ClearLoop => self.clear_loop(),
        }
    }

    /// The shown picture settings, with the two the config owns.
    pub(super) fn picture_settings(&self) -> PictureSettings {
        PictureSettings {
            hdr_passthrough: self.config.enable_hdr_passthrough,
            hardware_decoding: self.config.hwdec != Some(HwDecodeMode::SoftwareOnly),
            ..self.adjust.picture.clone()
        }
    }

    /// Settings the player refused are sent again with the next change.
    fn retry_refused(&mut self) {
        if self.refused_options.remove("af") {
            self.adjust.stale = true;
        }
        let refused = &mut self.refused_options;
        self.adjust.sent.retain(|name, _| !refused.remove(*name));
    }

    fn set_loop_end(&mut self, ms: u64) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let old = attempt.content.ab_loop.end_ms.replace(ms);
        let start = attempt.content.ab_loop.start_ms;
        let passed = attempt.phase == Phase::Ended
            || (attempt.is_open() && attempt.position_ms().saturating_add(LOOP_MARGIN_MS) >= ms);
        if let Some(start) = start.filter(|_| passed) {
            self.sync_loop();
            if self.can_seek() || self.can_load_at() {
                self.seek(SeekTarget::Absolute(start), SeekMode::Exact);
            }
        } else if let Some(old) = old.filter(|old| start.is_some() && ms > *old) {
            self.release_loop_end(old);
        }
    }

    fn clear_loop(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let old = std::mem::take(&mut attempt.content.ab_loop);
        if let (Some(_), Some(end)) = (old.start_ms, old.end_ms) {
            self.release_loop_end(end);
        }
    }

    /// The loop no longer ends at `old_end`. When the player may have stopped
    /// reading there, a seek to where it is makes it read on. Further away it
    /// is left alone, so that a network stream does not stall for nothing.
    fn release_loop_end(&mut self, old_end: u64) {
        let speed = self.speed.want.max(1.0);
        let near = (LOOP_RELEASE_MS as f64 * speed) as u64;
        let Some(attempt) = self.attempt.as_ref() else {
            return;
        };
        let position = attempt.position_ms();
        let close = position.saturating_add(near) >= old_end
            && position <= old_end.saturating_add(LOOP_MARGIN_MS);
        if close && attempt.phase == Phase::Loaded && self.can_seek() {
            // The player has to lose the end point before it seeks.
            self.sync_loop();
            self.seek(SeekTarget::Absolute(position), SeekMode::Exact);
        }
    }

    fn step_frame(&mut self, backward: bool) {
        // Before leaving the end, so that nothing is saved on the way.
        self.pause();
        if self.leave_end_for_step(backward) {
            self.pause_player();
            let command = if backward {
                "frame-back-step"
            } else {
                "frame-step"
            };
            self.send_step(vec![command.into()]);
        }
    }

    fn step_subtitle(&mut self, backward: bool) {
        let shown = self
            .attempt
            .as_ref()
            .is_some_and(|a| selected_subtitle(&a.mirror.tracks).is_some());
        if shown && self.leave_end_for_step(backward) {
            let direction = if backward { "-1" } else { "1" };
            self.send_step(vec!["sub-seek".into(), direction.into()]);
        }
    }

    /// Whether there is somewhere to step to. Only backwards from the end.
    fn leave_end_for_step(&mut self, backward: bool) -> bool {
        let Some(attempt) = self.attempt.as_mut() else {
            return false;
        };
        if attempt.phase == Phase::Ended {
            if !backward {
                return false;
            }
            attempt.phase = Phase::Loaded;
            attempt.completed_saved = false;
            attempt.end_wait = None;
            self.leave_end();
        }
        true
    }

    /// Whether the query was sent before the last step, so that what it says
    /// about being at the end may no longer hold.
    pub(super) fn predates_step(&self, query: CommandId) -> bool {
        self.adjust.step.is_some_and(|step| query < step)
    }

    fn send_step(&mut self, args: Vec<String>) {
        // An end being confirmed is about where the player was.
        if let Some(job) = self.attempt.as_mut().and_then(|a| a.end_check.take()) {
            self.abandon_job(job);
        }
        self.adjust.step = Some(self.send(PlayerCommand::Run(args), Sent::Other));
        self.adjust.jump_check = Some(self.now + JUMP_CHECK_MS);
        self.force_position = true;
    }

    /// The player moved without a seek of ours: a step, a line, or the loop.
    /// Its position is asked for and saved, also while paused.
    pub(super) fn on_player_jump(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.phase == Phase::Loaded && attempt.seek.is_none() && attempt.end_check.is_none() {
            attempt.content.save_jump = true;
            self.query(QueryKind::Position);
        }
    }

    pub(super) fn save_after_jump(&mut self) {
        let due = self.attempt.as_mut().is_some_and(|attempt| {
            attempt.seek.is_none() && std::mem::take(&mut attempt.content.save_jump)
        });
        if due {
            self.force_position = true;
            self.save_progress(false);
        }
    }

    pub(super) fn next_adjust_check(&self) -> Option<u64> {
        if self.closing {
            return None;
        }
        let send = self.adjust.waiting.then_some(self.adjust.next_send);
        [send, self.adjust.jump_check].into_iter().flatten().min()
    }

    /// Sends what differs from what the player has.
    pub(super) fn sync_adjust(&mut self) {
        if self.closing {
            return;
        }
        if self.adjust.jump_check.is_some_and(|at| at <= self.now) {
            self.adjust.jump_check = None;
            self.on_player_jump();
        }
        self.sync_light_rendering();
        self.sync_loop();
        self.sync_read_ahead();
        self.sync_settings();
    }

    /// Writes [`LIGHT_RENDERING`] once for a load whose video is too large, as
    /// soon as its tracks are known. Written as file-local options, so the
    /// player takes them back when the file ends.
    fn sync_light_rendering(&mut self) {
        let platform = self.config.platform;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        // Before the full answer the tracks may be those of the load before.
        if attempt.light || attempt.phase != Phase::Loaded || !attempt.ready || attempt.unloaded {
            return;
        }
        let large = attempt.mirror.tracks.iter().any(|track| {
            track.track_type == TrackType::Video
                && track.is_selected
                && !track.is_album_art
                && track
                    .width
                    .zip(track.height)
                    .is_some_and(|(width, height)| {
                        needs_light_rendering(platform, width, height, track.fps)
                    })
        });
        if !large {
            return;
        }
        attempt.light = true;
        self.adjust.light_held = true;
        for (name, value) in LIGHT_RENDERING {
            self.set_property(&format!("file-local-options/{name}"), value.into());
        }
    }

    /// Whether a changed config value has to wait: when the file ends the
    /// player puts `hdr-compute-peak` back to what it was before the file,
    /// which would undo a write made now.
    pub(super) fn hold_for_light_rendering(&mut self, name: &str) -> bool {
        let held = name == "hdr-compute-peak" && self.adjust.light_held;
        self.adjust.peak_owed |= held;
        held
    }

    /// A file has loaded, so what the one before held has been put back.
    pub(super) fn release_light_rendering(&mut self) {
        self.adjust.light_held = false;
        if std::mem::take(&mut self.adjust.peak_owed) {
            if let Some(value) = self.config.to_mpv_options().remove("hdr-compute-peak") {
                self.set_property("hdr-compute-peak", value);
            }
        }
    }

    /// The player only knows the lines of an embedded subtitle that it has
    /// read, and reads a local file one second ahead. A step to the next line
    /// needs more.
    fn sync_read_ahead(&mut self) {
        let Some(tracks) = self.attempt.as_ref().map(|a| &a.mirror.tracks) else {
            return;
        };
        if tracks.is_empty() {
            return;
        }
        let shown = selected_subtitle(tracks);
        let embedded = tracks.iter().any(|track| {
            track.track_type == TrackType::Subtitle && Some(track.id) == shown && !track.is_external
        });
        if embedded != self.adjust.reading_ahead {
            self.adjust.reading_ahead = embedded;
            let seconds = if embedded {
                self.config.cache_secs.min(SUBTITLE_AHEAD_SECS)
            } else {
                1
            };
            self.set_property("demuxer-readahead-secs", seconds.to_string());
        }
    }

    fn sync_loop(&mut self) {
        let ab = self.attempt.as_ref().map(|a| a.content.ab_loop);
        // With only one end the player would loop to it from the end of file.
        let wanted = match ab.map(|ab| (ab.start_ms, ab.end_ms)) {
            Some((Some(start), Some(end))) => [seconds(start), seconds(end)],
            _ => ["no".into(), "no".into()],
        };
        for (index, (name, value)) in ["ab-loop-a", "ab-loop-b"]
            .into_iter()
            .zip(wanted)
            .enumerate()
        {
            if self.adjust.loop_sent[index] != value {
                self.adjust.loop_sent[index] = value.clone();
                self.set_property(name, value);
            }
        }
    }

    fn set_property(&mut self, name: &str, value: String) {
        let sent = Sent::Option(name.into());
        let name = name.into();
        self.send(PlayerCommand::SetOption { name, value }, sent);
    }

    /// Whether sound is coming out, so that rebuilding filters would be heard.
    fn audible(&self) -> bool {
        !self.paused.want
            && self
                .attempt
                .as_ref()
                .is_some_and(|a| a.phase == Phase::Loaded && !a.unloaded)
    }

    /// The subtitle track `selected` names among the player's.
    fn subtitle_track(&self, selected: fn(&[MediaTrack]) -> Option<i64>) -> Option<&MediaTrack> {
        let tracks = &self.attempt.as_ref()?.mirror.tracks;
        let id = selected(tracks)?;
        tracks
            .iter()
            .find(|track| track.track_type == TrackType::Subtitle && track.id == id)
    }

    /// The font of text subtitles, both of them, where the user chose none: it
    /// follows the language of the first.
    fn default_subtitle_font(&self) -> SubtitleFont {
        let track = self.subtitle_track(selected_subtitle);
        let language =
            track.and_then(|track| language_of(track.lang.as_deref(), track.title.as_deref()));
        subtitle_font(
            self.config.platform,
            &self.config.subtitle,
            language.as_deref(),
        )
    }

    /// The part of the picture to keep of the file in the player.
    fn crop_rect(&self) -> Option<CropRect> {
        let attempt = self.attempt.as_ref()?;
        let found = attempt
            .content
            .bars
            .filter(|_| self.adjust.picture.crop_bars)?;
        let mirror = &attempt.mirror;
        let params = &mirror.video_params;
        // Before the picture's size is known, what was remembered.
        if params.width > 0 && params.height > 0 {
            found
                .bars
                .crop(params.width, params.height, mirror.file_rotation)
        } else {
            found.rect
        }
    }

    /// What `video-crop` should be.
    fn video_crop(&self) -> String {
        self.crop_rect()
            .map(|rect| rect.to_string())
            .unwrap_or_default()
    }

    /// What text is multiplied by to make up for a picture cut shorter, `None`
    /// where nothing is cut.
    ///
    /// The player sizes text by the picture's height, so text would shrink
    /// beside the people in a picture cut shorter, also when it is moved below
    /// the picture. Filled text is sized by the window already.
    fn cut_text_factor(&self) -> Option<f64> {
        let adjust = &self.adjust;
        if adjust.picture.fit == VideoFit::Fill {
            return None;
        }
        let rect = self.crop_rect()?;
        let mirror = &self.attempt.as_ref()?.mirror;
        let params = &mirror.video_params;
        if params.width == 0 || params.height == 0 {
            return None;
        }
        let turn = mirror.file_rotation + i64::from(adjust.picture.rotation);
        Some(cut_factor(rect, params.width, params.height, turn))
    }

    /// A subtitle property multiplied for text `factor` larger than usual.
    fn text_scale(&self, font: &SubtitleFont, factor: f64) -> String {
        let adjust = &self.adjust;
        let percent =
            f64::from(adjust.style.size_percent) * f64::from(adjust.placement.scale_percent);
        format!(
            "{:.2}",
            percent / 10_000.0 * adjust.style.font_scale(font) * factor
        )
    }

    /// `secondary-sub-scale`, `None` without a second subtitle. Unless the
    /// user overrides styles, a second ASS or SSA one keeps its own, so it is
    /// sized like a styled first one: by neither the font's factor nor the cut.
    fn secondary_scale(&self, font: &SubtitleFont) -> Option<String> {
        let track = self.subtitle_track(selected_secondary_subtitle)?;
        Some(if is_graphic(track) {
            format!("{:.2}", f64::from(self.adjust.style.size_percent) / 100.0)
        } else if is_styled(track) && !self.config.subtitle.ass_override {
            let mut font = font.clone();
            font.scale = 1.0;
            self.text_scale(&font, 1.0)
        } else {
            self.text_scale(font, self.cut_text_factor().unwrap_or(1.0))
        })
    }

    /// A search for black bars found, or changed, its answer.
    pub(super) fn on_bars(&mut self, media: MediaId, report: BarsReport) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.content.media != Some(media) {
            return;
        }
        let mirror = &attempt.mirror;
        let params = &mirror.video_params;
        let found = FoundBars {
            bars: report.bars,
            rect: report
                .bars
                .crop(params.width, params.height, mirror.file_rotation),
        };
        attempt.content.bars = Some(found);
        attempt.content.bars_keep = report.keep;
        if report.keep {
            self.emit(Effect::Remember {
                media,
                write: TrackWrite::Bars(found),
            });
        }
    }

    /// Bars that came, or were kept, before the picture's size was known have
    /// no rectangle. Works it out, and keeps it again so that the next open
    /// cuts from the first frame.
    pub(super) fn complete_bars(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let Some(found) = content.bars.as_mut().filter(|found| found.rect.is_none()) else {
            return;
        };
        let params = &attempt.mirror.video_params;
        let rect = found
            .bars
            .crop(params.width, params.height, attempt.mirror.file_rotation);
        if rect.is_none() {
            return;
        }
        found.rect = rect;
        let found = *found;
        if let Some(media) = content.media.filter(|_| content.bars_keep) {
            self.emit(Effect::Remember {
                media,
                write: TrackWrite::Bars(found),
            });
        }
    }

    fn sync_settings(&mut self) {
        let shown = self.subtitle_track(selected_subtitle);
        let graphic = shown.is_some_and(is_graphic);
        // Styled subtitles name their own fonts and sizes.
        let styled = shown.is_some_and(is_styled);
        let unstyled_font = self.default_subtitle_font();
        let mut font = unstyled_font.clone();
        // The factor of a font they do not use must not change them.
        if styled && !self.config.subtitle.ass_override {
            font.scale = 1.0;
        }
        // The playback library lays styled subtitles out over the whole
        // picture when it is cut, overridden or not, and pictures keep their
        // size, so only other text is made up for.
        let cut_scale = self
            .cut_text_factor()
            .filter(|_| !graphic && !styled)
            .map(|factor| self.text_scale(&font, factor));
        let secondary = self.secondary_scale(&unstyled_font);
        let adjust = &self.adjust;
        let properties = placed_properties(
            &adjust.picture,
            &adjust.style,
            adjust.placement,
            &font,
            graphic,
        );
        let changed: Vec<_> = properties
            .into_iter()
            .map(|(name, value)| match &cut_scale {
                Some(scale) if name == "sub-scale" => (name, scale.clone()),
                _ => (name, value),
            })
            .chain(secondary.map(|scale| ("secondary-sub-scale", scale)))
            .chain([("video-crop", self.video_crop())])
            .filter(|(name, value)| adjust.sent.get(name) != Some(value))
            .collect();
        let audible = self.audible();
        let sound = adjust.stale
            || adjust.applied != adjust.sound
            || (!audible && adjust.written != adjust.applied);
        self.adjust.waiting = false;
        if changed.is_empty() && !sound {
            return;
        }
        if self.now < self.adjust.next_send {
            self.adjust.waiting = true;
            return;
        }
        self.adjust.next_send = self.now + ADJUST_INTERVAL_MS;
        for (name, value) in changed {
            self.adjust.sent.insert(name, value.clone());
            self.set_property(name, value);
        }
        if !sound {
            return;
        }
        let adjust = &self.adjust;
        if !audible || adjust.stale || adjust.applied.needs_new_chain(&adjust.sound) {
            return self.write_chain();
        }
        for command in adjust.applied.commands_to(&adjust.sound) {
            self.send(PlayerCommand::Run(command.args()), Sent::SoundCommand);
        }
        self.adjust.applied = self.adjust.sound.clone();
    }

    fn write_chain(&mut self) {
        self.adjust.written = self.adjust.sound.clone();
        self.adjust.applied = self.adjust.sound.clone();
        self.adjust.stale = false;
        let value = self.adjust.sound.filter_chain();
        self.set_property("af", value);
    }

    /// Writes what commands changed into the chain itself. For moments when the
    /// filters are rebuilt anyway.
    pub(super) fn bake_sound(&mut self) {
        if self.adjust.stale || self.adjust.written != self.adjust.applied {
            self.write_chain();
        }
    }

    pub(super) fn on_sound_command_failed(&mut self) {
        self.adjust.stale = true;
    }
}

/// How many times taller the whole picture stands on screen than the part kept,
/// for a picture turned `turn` degrees: on its side, the widths are what stand.
fn cut_factor(rect: CropRect, width: u32, height: u32, turn: i64) -> f64 {
    let (whole, kept) = if turn.rem_euclid(180) == 90 {
        (width, rect.width)
    } else {
        (height, rect.height)
    };
    f64::from(whole) / f64::from(kept.max(1))
}

/// Whether a subtitle track brings styles of its own.
fn is_styled(track: &MediaTrack) -> bool {
    matches!(track.codec.as_deref(), Some("ass" | "ssa"))
}

/// Whether a subtitle is made of pictures rather than text.
fn is_graphic(track: &MediaTrack) -> bool {
    matches!(
        track.codec.as_deref(),
        Some("hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub")
    )
}

#[cfg(test)]
mod cut_factor_tests {
    use super::{cut_factor, CropRect};

    #[test]
    fn the_side_that_stands_upright_decides() {
        let rect = |width, height| CropRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        assert_eq!(cut_factor(rect(1920, 804), 1920, 1080, 0), 1080.0 / 804.0);
        // Cut at the sides only, the picture stands as tall as before.
        assert_eq!(cut_factor(rect(1440, 1080), 1920, 1080, 180), 1.0);
        // Turned on its side, those sides are what shortens it.
        assert_eq!(
            cut_factor(rect(1440, 1080), 1920, 1080, 90),
            1920.0 / 1440.0
        );
        assert_eq!(cut_factor(rect(1920, 804), 1920, 1080, 270), 1.0);
        // The file's turn and the user's add up.
        assert_eq!(cut_factor(rect(1920, 804), 1920, 1080, 360), 1080.0 / 804.0);
    }
}

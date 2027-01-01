//! External subtitles: companions found next to the video, files added by the
//! user, and the choice that survives reloads.

use super::attempt::{Content, JobPurpose, JobRecord, Phase};
use super::player::Sent;
use super::subtitle_rules::{
    is_styled, nested_dirs, pair_path, pick_automatic, rank_remote, sort_key, stem, subtitle_dirs,
    Budget, Embedded, Facts, Fetch, RemoteCandidate,
};
use super::track_match::language_of;
use super::*;
use crate::subtitles::{
    infer_subtitle_metadata, CompanionEntry, SkipReason, SkippedCompanionSubtitle,
};
use velox_model::tracks::TrackSlot;
use velox_player::{PlaybackStatus, SubtitleRole, TrackType};

/// Buffered media required before subtitles may use the connection.
const BANDWIDTH_RESERVE_MS: u64 = 5_000;

/// Which subtitle should be showing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum Wish {
    /// Whatever the player picks.
    #[default]
    Auto,
    Off,
    Track(i64),
    File(FileId),
}

impl Wish {
    /// External files are selected when they are added, not by the load.
    pub fn for_load(&self) -> LoadTrack {
        match self {
            Self::Auto => LoadTrack::Auto,
            Self::Off | Self::File(_) => LoadTrack::Off,
            Self::Track(id) => LoadTrack::Id(*id),
        }
    }

    /// Track to select directly, if the wish names one.
    #[allow(clippy::option_option)]
    pub fn track(&self) -> Option<Option<i64>> {
        match self {
            Self::Off => Some(None),
            Self::Track(id) => Some(Some(*id)),
            Self::Auto | Self::File(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddState {
    Waiting,
    Sent(CommandId),
    Added,
}

/// A prepared subtitle of the current content.
#[derive(Debug)]
pub(super) struct Added {
    pub file: SubtitleFile,
    title: String,
    language: Option<String>,
    forced: bool,
    default: bool,
    same_name_without_language: bool,
    sort_name: String,
    companion: bool,
    /// Added or downloaded on request, not found by itself.
    by_user: bool,
    remote_path: Option<String>,
    /// Competes for automatic selection when it is added.
    auto: bool,
    state: AddState,
    request: Option<RequestId>,
}

impl Added {
    pub(super) fn title(&self) -> &str {
        &self.title
    }

    pub(super) fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    pub(super) fn forced(&self) -> bool {
        self.forced
    }

    pub(super) fn sort_name(&self) -> &str {
        &self.sort_name
    }

    fn companion(file: SubtitleFile, facts: Facts<'_>, title: &str, auto: bool) -> Self {
        Self {
            file,
            title: title.to_string(),
            language: facts.language.map(str::to_string),
            forced: facts.forced,
            default: facts.default,
            same_name_without_language: facts.same_name_without_language,
            sort_name: facts.sort_name.to_string(),
            companion: true,
            by_user: false,
            remote_path: None,
            auto,
            state: AddState::Waiting,
            request: None,
        }
    }

    fn facts(&self) -> Facts<'_> {
        Facts {
            language: self.language.as_deref(),
            same_name_without_language: self.same_name_without_language,
            forced: self.forced,
            default: self.default,
            styled: is_styled(&self.sort_name),
            sort_name: &self.sort_name,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Idle,
    Listing,
    Fetching,
    Done,
}

#[derive(Debug)]
enum Step {
    Scan,
    /// Folder and its depth: 0 next to the video, 1 subtitle folder, 2 inside it.
    List(String, u8),
    Fetch(Box<RemoteCandidate>, bool),
}

#[derive(Debug)]
enum UserWork {
    Add {
        name: Option<String>,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    },
    Companion(Box<RemoteCandidate>),
}

#[derive(Debug)]
struct UserJob {
    job: JobId,
    request: RequestId,
    work: UserWork,
    /// Number of the user's subtitle choice when this was asked for.
    choice: u64,
}

#[derive(Debug, Default)]
pub(super) struct Subtitles {
    pub files: Vec<Added>,
    pub skipped: Vec<SkippedCompanionSubtitle>,
    kind: Option<CompanionKind>,
    /// The user decided, so nothing is selected automatically any more.
    user_choice: bool,
    /// Counts what the user asked to see, so that late work cannot undo it.
    choice: u64,
    stage: Stage,
    step: Option<(JobId, Step)>,
    dirs: VecDeque<(String, u8)>,
    entries: Vec<CompanionEntry>,
    queue: VecDeque<RemoteCandidate>,
    budget: Budget,
    user_jobs: Vec<UserJob>,
    /// Downloads and listings that failed, to be tried again.
    failed: Vec<RemoteCandidate>,
    failed_lists: Vec<(String, u8)>,
    /// Folders were listed again, so the ranking holds what is already known.
    relisted: bool,
}

impl Subtitles {
    /// What was chosen is gone, so choosing by itself is fine again.
    pub fn allow_automatic(&mut self) {
        self.user_choice = false;
    }

    pub fn set_kind(&mut self, kind: CompanionKind) {
        self.kind = Some(kind);
    }

    /// Puts what failed back in line, once there is reason to expect better.
    pub fn retry_failed(&mut self) {
        if !self.failed_lists.is_empty() {
            self.dirs.extend(self.failed_lists.drain(..));
            self.stage = Stage::Listing;
            self.relisted = true;
        }
        for candidate in std::mem::take(&mut self.failed).into_iter().rev() {
            self.skipped.retain(|entry| entry.path != candidate.path);
            self.queue.push_front(candidate);
            if self.stage == Stage::Done {
                self.stage = Stage::Fetching;
            }
        }
    }

    fn file_by_path(&self, path: &str) -> Option<FileId> {
        self.files
            .iter()
            .find(|added| added.file.path == path)
            .map(|added| added.file.file)
    }
}

impl Content {
    fn candidate(&self, path: &str) -> Option<RemoteCandidate> {
        rank_remote(&self.filename, &self.subtitles.entries, &[], usize::MAX)
            .into_iter()
            .find(|candidate| candidate.path == path)
    }
}

impl<R: Clone> SessionCore<R> {
    /// Companion subtitles skipped by the automatic download limits.
    pub fn skipped_subtitles(&self) -> &[SkippedCompanionSubtitle] {
        match &self.attempt {
            Some(attempt) => &attempt.content.subtitles.skipped,
            None => &[],
        }
    }

    pub(super) fn start_local_scan(&mut self) {
        let Some(attempt) = &self.attempt else {
            return;
        };
        let subtitles = &attempt.content.subtitles;
        if subtitles.kind != Some(CompanionKind::Local) || subtitles.stage != Stage::Idle {
            return;
        }
        if let Some(media) = attempt.content.media {
            self.start_step(Step::Scan, Work::ScanLocalSubtitles { media }, Stage::Done);
        }
    }

    fn start_step(&mut self, step: Step, work: Work<R>, stage: Stage) {
        let job = self.start_job(JobPurpose::Subtitles, work);
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.content.subtitles.step = Some((job, step));
            attempt.content.subtitles.stage = stage;
        }
    }

    /// Adds waiting files and starts the next listing or download.
    pub(super) fn pump_subtitles(&mut self) {
        match &self.attempt {
            Some(attempt) if attempt.ready && attempt.is_open() && !attempt.unloaded => {}
            _ => return,
        }
        self.add_waiting_audio();
        self.add_waiting();
        let preferences = self.subtitle_preferences(true);
        let Some(attempt) = self.attempt.as_ref() else {
            return;
        };
        let subtitles = &attempt.content.subtitles;
        let remote = subtitles.kind == Some(CompanionKind::Remote);
        if !remote || subtitles.step.is_some() || subtitles.stage == Stage::Done {
            return;
        }
        let Some(media) = attempt.content.media else {
            return;
        };
        if subtitles.stage == Stage::Idle {
            let dir = String::new();
            let step = Step::List(dir.clone(), 0);
            let work = Work::ListCompanions { media, dir };
            return self.start_step(step, work, Stage::Listing);
        }
        if !self.has_bandwidth() {
            return;
        }
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let subtitles = &mut content.subtitles;
        if let Some((dir, depth)) = subtitles.dirs.pop_front() {
            let step = Step::List(dir.clone(), depth);
            let work = Work::ListCompanions { media, dir };
            return self.start_step(step, work, Stage::Listing);
        }
        if subtitles.stage == Stage::Listing {
            subtitles.stage = Stage::Fetching;
            let mut ranked = rank_remote(
                &content.filename,
                &subtitles.entries,
                &preferences,
                self.options.companion_limit,
            );
            content
                .memory
                .put_remembered_tag_first(&content.filename, &mut ranked);
            subtitles.queue = ranked.into();
            if subtitles.relisted {
                let (files, skipped) = (&subtitles.files, &subtitles.skipped);
                subtitles.queue.retain(|candidate| {
                    let path = Some(&candidate.path);
                    !files.iter().any(|added| added.remote_path.as_ref() == path)
                        && !skipped.iter().any(|entry| entry.path == candidate.path)
                });
            }
        }
        while let Some(candidate) = subtitles.queue.pop_front() {
            let have = subtitles
                .files
                .iter()
                .any(|added| added.remote_path.as_ref() == Some(&candidate.path));
            match subtitles.budget.decide(&candidate, have) {
                Fetch::AlreadyHave => subtitles.budget.count_cached(&candidate),
                Fetch::Skip(reason) => subtitles.skipped.push(candidate.skipped(reason)),
                Fetch::Download { auto, byte_cap } => {
                    let work = download(media, &candidate, &subtitles.entries, byte_cap);
                    let step = Step::Fetch(Box::new(candidate), auto);
                    return self.start_step(step, work, Stage::Fetching);
                }
            }
        }
        subtitles.stage = Stage::Done;
    }

    /// Stops a download that is under way while playback needs the connection.
    pub(super) fn pace_subtitles(&mut self) {
        let held = self.attempt.is_some() && !self.has_bandwidth();
        if held != self.subtitles_held {
            self.subtitles_held = held;
            self.emit(Effect::HoldSubtitles(held));
        }
    }

    /// Playback has enough buffered that a subtitle download cannot hurt it.
    fn has_bandwidth(&self) -> bool {
        let Some(attempt) = &self.attempt else {
            return false;
        };
        // Just after a seek the player is filling its buffer from scratch.
        if attempt.seek.as_ref().is_some_and(|seek| !seek.initial) {
            return false;
        }
        match (self.status(), attempt.mirror.buffered_ms) {
            (PlaybackStatus::Buffering | PlaybackStatus::Loading, _) => false,
            (PlaybackStatus::Playing, Some(buffered)) => {
                buffered.saturating_sub(attempt.position_ms()) >= BANDWIDTH_RESERVE_MS
                    || attempt
                        .mirror
                        .duration_ms
                        .is_some_and(|duration| buffered + 500 >= duration)
            }
            _ => true,
        }
    }

    fn add_waiting(&mut self) {
        let waiting = |added: &Added| added.state == AddState::Waiting;
        if !self
            .attempt
            .as_ref()
            .is_some_and(|a| a.content.subtitles.files.iter().any(waiting))
        {
            return;
        }
        // A remembered choice goes before the usual automatic selection.
        self.apply_memory();
        let preferences = self.subtitle_preferences(false);
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let files = &mut content.subtitles.files;
        if content.subtitle == Wish::Auto && !content.subtitles.user_choice {
            let embedded = attempt.mirror.tracks.iter().find(|track| {
                track.track_type == TrackType::Subtitle
                    && track.is_selected
                    && !track.is_external
                    && track.subtitle_role != Some(SubtitleRole::Secondary)
            });
            // The title can say which script a plain Chinese tag means.
            let language = embedded
                .and_then(|track| language_of(track.lang.as_deref(), track.title.as_deref()));
            let candidates = files.iter().enumerate();
            let best = pick_automatic(
                candidates
                    .filter(|(_, added)| added.auto && waiting(added))
                    .map(|(index, added)| (index, added.facts())),
                embedded.map(|track| Embedded {
                    language: language.as_deref(),
                    styled: track.codec.as_deref().is_some_and(is_styled),
                }),
                &preferences,
            );
            if let Some(index) = best {
                content.subtitle = Wish::File(files[index].file.file);
            }
        }
        let wish = content.subtitle.clone();
        let mut commands = Vec::new();
        for added in files.iter_mut().filter(|added| waiting(added)) {
            added.auto = false;
            let command = PlayerCommand::AddSubtitle {
                path: added.file.path.clone(),
                title: added.title.clone(),
                lang: added.language.clone().unwrap_or_default(),
                select: wish == Wish::File(added.file.file),
            };
            commands.push((added.companion, added.file.file, command));
        }
        commands.sort_by_key(|(companion, ..)| *companion);
        for (_, file, command) in commands {
            let id = self.send(command, Sent::Subtitle(file));
            let files = self
                .attempt
                .iter_mut()
                .flat_map(|attempt| attempt.content.subtitles.files.iter_mut());
            for added in files.filter(|added| added.file.file == file) {
                added.state = AddState::Sent(id);
            }
        }
    }

    pub(super) fn on_subtitle_added(&mut self, id: CommandId, file: FileId, error: Option<String>) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let files = &mut content.subtitles.files;
        let Some(index) = files
            .iter()
            .position(|added| added.state == AddState::Sent(id))
        else {
            return;
        };
        files[index].state = AddState::Added;
        let request = files[index].request.take();
        let result = match error {
            None => Ok(()),
            Some(message) => {
                files.remove(index);
                for wish in [&mut content.subtitle, &mut content.secondary] {
                    if *wish == Wish::File(file) {
                        *wish = Wish::Auto;
                    }
                }
                self.release(Resource::Subtitle(file));
                Err(RequestError::Player(message))
            }
        };
        if let Some(request) = request {
            self.reply(request, result);
        }
    }

    /// A reload loses external tracks, so all files are added again.
    pub(super) fn requeue_subtitles(&mut self, content: &mut Content) {
        for added in &mut content.subtitles.files {
            added.state = AddState::Waiting;
            if let Some(request) = added.request.take() {
                self.reply(request, Ok(()));
            }
        }
        content.subtitles.retry_failed();
    }

    /// The media is going away but its choices stay: stops all subtitle work and
    /// remembers what to start again.
    pub(super) fn suspend_subtitles(&mut self, content: &mut Content) {
        let subtitles = &mut content.subtitles;
        if let Some((job, step)) = subtitles.step.take() {
            match step {
                Step::Scan => subtitles.stage = Stage::Idle,
                Step::List(dir, depth) => subtitles.failed_lists.push((dir, depth)),
                Step::Fetch(candidate, _) => subtitles.failed.push(*candidate),
            }
            self.abandon_job(job);
        }
        for user in std::mem::take(&mut content.subtitles.user_jobs) {
            self.abandon_job(user.job);
            self.reply(user.request, Err(RequestError::Cancelled));
        }
        self.requeue_subtitles(content);
    }

    /// The media turned out to be another file: subtitles found for the old one
    /// are let go and looked for again. What the user added stays.
    pub(super) fn drop_found_subtitles(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let subtitles = &mut content.subtitles;
        let step = subtitles.step.take();
        let gone: Vec<FileId> = subtitles
            .files
            .extract_if(.., |added| !added.by_user)
            .map(|added| added.file.file)
            .collect();
        for wish in [&mut content.subtitle, &mut content.secondary] {
            if gone.iter().any(|file| *wish == Wish::File(*file)) {
                *wish = Wish::Auto;
                subtitles.user_choice = false;
            }
        }
        *subtitles = Subtitles {
            files: std::mem::take(&mut subtitles.files),
            user_jobs: std::mem::take(&mut subtitles.user_jobs),
            kind: subtitles.kind,
            user_choice: subtitles.user_choice,
            choice: subtitles.choice,
            ..Subtitles::default()
        };
        if let Some((job, _)) = step {
            self.abandon_job(job);
        }
        for file in gone {
            self.release(Resource::Subtitle(file));
        }
        self.start_local_scan();
    }

    pub(super) fn cancel_subtitles(&mut self, content: &mut Content) {
        if let Some((job, _)) = content.subtitles.step.take() {
            self.abandon_job(job);
        }
        for user in std::mem::take(&mut content.subtitles.user_jobs) {
            self.abandon_job(user.job);
            self.reply(user.request, Err(RequestError::Cancelled));
        }
        for added in &mut content.subtitles.files {
            if let Some(request) = added.request.take() {
                self.reply(request, Err(RequestError::Cancelled));
            }
        }
    }

    pub(super) fn on_subtitle_job(&mut self, job: JobId, record: JobRecord, result: JobResult) {
        let Some(attempt) = self.attempt.as_mut() else {
            return self.release_result(record, result);
        };
        let subtitles = &mut attempt.content.subtitles;
        if let Some((_, step)) = subtitles.step.take_if(|(waiting, _)| *waiting == job) {
            return self.on_step_done(step, record, result);
        }
        let user = subtitles.user_jobs.iter().position(|user| user.job == job);
        match user {
            Some(index) => {
                let user = subtitles.user_jobs.remove(index);
                self.on_user_subtitle(user, result);
            }
            None => self.release_result(record, result),
        }
    }

    fn on_step_done(&mut self, step: Step, record: JobRecord, result: JobResult) {
        let preferences = self.subtitle_preferences(true);
        let Some(attempt) = self.attempt.as_mut() else {
            return self.release_result(record, result);
        };
        let content = &mut attempt.content;
        let subtitles = &mut content.subtitles;
        match (step, result) {
            (Step::Scan, JobResult::Scanned(found)) => {
                let video = stem(&content.filename).to_lowercase();
                let mut added: Vec<Added> = found
                    .into_iter()
                    .map(|found| {
                        let sort_name = found.name.to_lowercase();
                        let language = found.tags.language.as_deref();
                        let facts = Facts {
                            language,
                            same_name_without_language: language.is_none()
                                && stem(&sort_name) == video,
                            forced: found.tags.forced,
                            default: found.tags.default,
                            styled: is_styled(&sort_name),
                            sort_name: &sort_name,
                        };
                        Added::companion(found.file, facts, &found.tags.description, true)
                    })
                    .collect();
                added.sort_by_cached_key(|added| {
                    (
                        sort_key(added.facts(), &preferences),
                        added.file.path.clone(),
                    )
                });
                let extra = added.split_off(added.len().min(self.options.companion_limit));
                subtitles.files.extend(added);
                for added in extra {
                    self.release(Resource::Subtitle(added.file.file));
                }
            }
            (Step::List(_, depth), JobResult::Listed(entries)) => {
                let dirs = match depth {
                    0 => subtitle_dirs(&entries),
                    1 => nested_dirs(&entries, &content.filename),
                    _ => Vec::new(),
                };
                subtitles
                    .dirs
                    .extend(dirs.into_iter().map(|dir| (dir, depth + 1)));
                subtitles.entries.extend(entries);
            }
            (Step::Fetch(candidate, auto), JobResult::Subtitle(file)) => {
                subtitles.budget.downloaded(&candidate, auto, file.bytes);
                let title = &candidate.tags.description;
                let mut added = Added::companion(file, candidate.facts(), title, auto);
                added.remote_path = Some(candidate.path.clone());
                subtitles.files.push(added);
            }
            (Step::Fetch(candidate, _), JobResult::Failed(_)) => {
                if Budget::offer_after_failure(&candidate) {
                    subtitles
                        .skipped
                        .push(candidate.skipped(SkipReason::Failed));
                }
                subtitles.failed.push(*candidate);
            }
            (Step::List(dir, depth), JobResult::Failed(_)) => {
                subtitles.failed_lists.push((dir, depth));
            }
            (_, result) => self.release_result(record, result),
        }
    }

    fn on_user_subtitle(&mut self, user: UserJob, result: JobResult) {
        let file = match result {
            JobResult::Subtitle(file) => file,
            JobResult::Failed(error) => {
                return self.reply(user.request, Err(RequestError::Failed(error)));
            }
            _ => return self.reply(user.request, Err(RequestError::Cancelled)),
        };
        let Some(attempt) = self.attempt.as_mut() else {
            return self.release(Resource::Subtitle(file.file));
        };
        let answer_now = !attempt.ready || !attempt.is_open() || attempt.unloaded;
        let content = &mut attempt.content;
        let id = file.file;
        let (mut added, select) = match user.work {
            UserWork::Companion(candidate) => {
                let subtitles = &mut content.subtitles;
                subtitles
                    .skipped
                    .retain(|entry| entry.path != candidate.path);
                subtitles
                    .failed
                    .retain(|other| other.path != candidate.path);
                let title = &candidate.tags.description;
                let mut added = Added::companion(file, candidate.facts(), title, false);
                added.remote_path = Some(candidate.path.clone());
                (added, true)
            }
            UserWork::Add {
                name,
                title,
                lang,
                select,
            } => {
                let given = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
                let (found_lang, found_title) = name
                    .as_deref()
                    .map(infer_subtitle_metadata)
                    .unwrap_or_default();
                let language = given(lang).or(found_lang);
                let facts = Facts {
                    language: language.as_deref(),
                    same_name_without_language: false,
                    forced: false,
                    default: false,
                    styled: false,
                    sort_name: "",
                };
                let title = given(title).unwrap_or(found_title);
                let mut added = Added::companion(file, facts, &title, false);
                added.companion = false;
                (added, select)
            }
        };
        added.by_user = true;
        added.request = (!answer_now).then_some(user.request);
        content.subtitles.files.push(added);
        // Turning subtitles off or asking for another one since then wins.
        if select && user.choice == content.subtitles.choice {
            content.subtitle = Wish::File(id);
            content.subtitles.user_choice = true;
            content.memory.settle(TrackSlot::Subtitle);
        }
        if answer_now {
            self.reply(user.request, Ok(()));
        }
    }

    pub(super) fn add_user_subtitle(
        &mut self,
        request: RequestId,
        source: SubtitleSourceId,
        name: Option<String>,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    ) {
        let work = UserWork::Add {
            name,
            title,
            lang,
            select,
        };
        self.start_user_job(request, work, Work::PrepareSubtitle { source });
    }

    pub(super) fn can_download_companion(&self, path: &str) -> bool {
        self.attempt
            .as_ref()
            .is_some_and(|attempt| attempt.is_open() && attempt.content.candidate(path).is_some())
    }

    pub(super) fn download_companion(&mut self, request: RequestId, path: &str) {
        let Some(attempt) = &self.attempt else {
            return;
        };
        // Already here: asking for it only selects it.
        if let Some(file) = attempt
            .content
            .subtitles
            .files
            .iter()
            .find(|added| added.remote_path.as_deref() == Some(path))
        {
            let (file, shown) = (file.file.file, file.file.path.clone());
            self.select_file(file, &shown);
            return self.reply(request, Ok(()));
        }
        // One at a time: the last one asked for is the one wanted.
        self.cancel_companion_jobs(None);
        let Some(attempt) = &self.attempt else {
            return;
        };
        let content = &attempt.content;
        if let (Some(media), Some(candidate)) = (content.media, content.candidate(path)) {
            let limit = Some(candidate.size_limit());
            let work = download(media, &candidate, &content.subtitles.entries, limit);
            self.start_user_job(request, UserWork::Companion(Box::new(candidate)), work);
        }
    }

    fn select_file(&mut self, file: FileId, shown: &str) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let track = attempt
            .mirror
            .tracks
            .iter()
            .filter(|track| track.track_type == TrackType::Subtitle)
            .find(|track| track.external_filename.as_deref() == Some(shown))
            .map(|track| track.id);
        match track {
            Some(id) => self.select_subtitle(Some(id), SubtitleRole::Primary),
            None => {
                let content = &mut attempt.content;
                content.subtitle = Wish::File(file);
                content.subtitles.user_choice = true;
                content.memory.settle(TrackSlot::Subtitle);
                content.subtitles.choice += 1;
            }
        }
    }

    pub(super) fn cancel_companion_download(&mut self, path: &str) {
        self.cancel_companion_jobs(Some(path));
    }

    /// Stops the downloads the user asked for, or only the one of `path`.
    fn cancel_companion_jobs(&mut self, path: Option<&str>) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let jobs = &mut attempt.content.subtitles.user_jobs;
        let stopped: Vec<UserJob> = jobs
            .extract_if(.., |user| match &user.work {
                UserWork::Companion(candidate) => path.is_none_or(|path| candidate.path == path),
                UserWork::Add { .. } => false,
            })
            .collect();
        for user in stopped {
            self.abandon_job(user.job);
            self.reply(user.request, Err(RequestError::Cancelled));
        }
    }

    /// The companion subtitles not downloaded, and whether one is on its way.
    pub fn subtitle_offers(&self) -> Vec<(SkippedCompanionSubtitle, bool)> {
        let Some(attempt) = &self.attempt else {
            return Vec::new();
        };
        let subtitles = &attempt.content.subtitles;
        let downloading = |path: &str| {
            subtitles.user_jobs.iter().any(|user| {
                matches!(&user.work, UserWork::Companion(candidate) if candidate.path == path)
            })
        };
        let offers = subtitles.skipped.iter();
        offers
            .map(|offer| (offer.clone(), downloading(&offer.path)))
            .collect()
    }

    /// The media the offers belong to.
    pub fn offer_media(&self) -> Option<MediaId> {
        self.attempt.as_ref()?.content.media
    }

    fn start_user_job(&mut self, request: RequestId, user: UserWork, work: Work<R>) {
        let job = self.start_job(JobPurpose::Subtitles, work);
        if let Some(attempt) = self.attempt.as_mut() {
            let subtitles = &mut attempt.content.subtitles;
            let selects = match &user {
                UserWork::Add { select, .. } => *select,
                UserWork::Companion(_) => true,
            };
            subtitles.choice += u64::from(selects);
            let choice = subtitles.choice;
            subtitles.user_jobs.push(UserJob {
                job,
                request,
                work: user,
                choice,
            });
        }
    }

    pub(super) fn select_subtitle(&mut self, id: Option<i64>, role: SubtitleRole) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        let wish = match id {
            None => Wish::Off,
            Some(id) => attempt
                .mirror
                .tracks
                .iter()
                .find(|track| track.track_type == TrackType::Subtitle && track.id == id)
                .and_then(|track| track.external_filename.as_deref())
                .and_then(|path| content.subtitles.file_by_path(path))
                .map_or(Wish::Track(id), Wish::File),
        };
        content.subtitles.user_choice = true;
        content.memory.settle(match role {
            SubtitleRole::Primary => TrackSlot::Subtitle,
            SubtitleRole::Secondary => TrackSlot::SecondarySubtitle,
        });
        let previous = match role {
            SubtitleRole::Primary => {
                content.subtitles.choice += 1;
                std::mem::replace(&mut content.subtitle, wish)
            }
            SubtitleRole::Secondary => {
                attempt.secondary_sent = id;
                std::mem::replace(&mut content.secondary, wish)
            }
        };
        if !attempt.is_open() {
            return;
        }
        attempt.mirror.select_subtitle(id, role);
        self.dirty = true;
        let command = match role {
            SubtitleRole::Primary => PlayerCommand::SetSubtitle(id),
            SubtitleRole::Secondary => PlayerCommand::SetSecondarySubtitle(id),
        };
        self.send(command, Sent::SubtitleTrack(role, previous));
    }

    /// An external secondary subtitle has no track number until it is added.
    pub(super) fn sync_secondary_subtitle(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let Wish::File(file) = attempt.content.secondary else {
            return;
        };
        let files = &attempt.content.subtitles.files;
        let Some(added) = files.iter().find(|added| added.file.file == file) else {
            return;
        };
        let path = Some(added.file.path.as_str());
        let tracks = attempt.mirror.tracks.iter();
        let found = tracks
            .filter(|track| track.track_type == TrackType::Subtitle)
            .find(|track| track.external_filename.as_deref() == path)
            .map(|track| track.id);
        if attempt.phase == Phase::Loaded && found.is_some() && found != attempt.secondary_sent {
            attempt.secondary_sent = found;
            let command = PlayerCommand::SetSecondarySubtitle(found);
            let sent = Sent::SubtitleTrack(SubtitleRole::Secondary, Wish::Off);
            self.send(command, sent);
        }
    }
}

fn download<R>(
    media: MediaId,
    candidate: &RemoteCandidate,
    entries: &[CompanionEntry],
    byte_cap: Option<u64>,
) -> Work<R> {
    let is_index = super::subtitle_rules::is_index(&candidate.path);
    Work::DownloadCompanion {
        media,
        path: candidate.path.clone(),
        pair: is_index
            .then(|| pair_path(entries, &candidate.path))
            .flatten(),
        byte_cap,
    }
}

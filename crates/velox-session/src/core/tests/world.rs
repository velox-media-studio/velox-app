//! Everything around the core, faked: sources, the proxy, workers, the store,
//! and a ledger of who owns what. Each [`Op`] is one thing that may happen
//! next; any order is allowed that real threads could produce.

use super::super::*;
use super::oracle::Oracle;
use super::player::FakePlayer;
use super::sources::*;
use crate::progress::ProgressSample;
use crate::subtitles::{CompanionEntry, SubtitleTagInfo};
use velox_model::tracks::TrackChoices;
use velox_player::{ConnectionLostKind, EndFileReason, OpenErrorCategory, OpenErrorInfo};

pub type Check = Result<(), String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    Live,
    Released,
}

#[derive(Debug, Clone, Copy)]
pub enum Op {
    User(u32),
    /// Run the next player command.
    Run(u32),
    /// Its result reaches the core.
    Reply,
    /// The event thread picks up a signal, with the value of this moment.
    Pick(u32),
    /// The picked signal reaches the core.
    Deliver,
    /// The player's loop turns, some time later.
    Turn(u32),
    Job(u32),
    Saved(u32),
    Wait(u32),
    Trouble(u32),
    Recover(u32),
    Health,
    PlayerCloses(u32),
    Rebind,
    /// Everything outstanding finishes, without time passing.
    Drain,
}

impl Op {
    pub fn random(rng: &mut Rng) -> Self {
        let value = rng.next() as u32;
        match rng.below(1000) {
            0..=99 => Self::User(value),
            100..=249 => Self::Run(value),
            250..=389 => Self::Reply,
            390..=509 => Self::Pick(value),
            510..=649 => Self::Deliver,
            650..=799 => Self::Turn(value),
            800..=894 => Self::Job(value),
            895..=924 => Self::Saved(value),
            925..=944 => Self::Wait(value),
            945..=952 => Self::Trouble(value),
            953..=962 => Self::Recover(value),
            963..=974 => Self::Health,
            975..=977 => Self::PlayerCloses(value),
            978..=980 => Self::Rebind,
            _ => Self::Drain,
        }
    }

    pub fn simpler(self) -> Option<Self> {
        match self {
            Self::Turn(value) if value > 0 => Some(Self::Turn(0)),
            Self::Run(value) if value != 1 => Some(Self::Run(1)),
            Self::Job(value) if value != 0 => Some(Self::Job(0)),
            Self::Pick(value) if value > 0 => Some(Self::Pick(0)),
            _ => None,
        }
    }
}

pub struct World {
    pub core: SessionCore<u32>,
    pub now: u64,
    /// Without faults nothing may ever fail.
    pub faults: bool,
    pub player: FakePlayer,
    pub queue: VecDeque<(CommandId, PlayerCommand)>,
    pub reply: Option<(CommandId, PlayerCommand, Result<PlayerReply, String>)>,
    pub wire: VecDeque<PlayerSignal>,
    pub jobs: Vec<(JobId, Work<u32>, bool)>,
    pub saves: VecDeque<(u64, ProgressSample)>,
    pub store: BTreeMap<u64, ProgressSample>,
    pub sources: Sources,
    pub health: VecDeque<(RegistrationId, Health)>,
    pub timer: Option<u64>,
    pub ledger: BTreeMap<Resource, Life>,
    pub requests: BTreeMap<RequestId, Option<Result<(), RequestError>>>,
    pub(super) medias: BTreeMap<MediaId, u32>,
    /// The choices of the one scope every item here belongs to.
    pub choices: TrackChoices,
    /// Audio and subtitle delay kept per source, as per file.
    pub delays: BTreeMap<u32, (i64, i64)>,
    pub writes: Vec<TrackWrite>,
    pub oracle: Oracle,
    pub log: Vec<String>,
    pub verbose: bool,
    ids: u64,
}

impl World {
    pub fn new(seed: u64, faults: bool) -> Self {
        let options = CoreOptions {
            shuffle_seed: seed,
            ..CoreOptions::default()
        };
        Self {
            // The same on every host: on Apple platforms the subtitle size
            // follows the language of the track.
            core: SessionCore::new(
                PlayerConfig::for_platform(velox_player::PlayerPlatform::Linux),
                options,
            ),
            now: 1_000,
            faults,
            player: FakePlayer::new(),
            queue: VecDeque::new(),
            reply: None,
            wire: VecDeque::new(),
            jobs: Vec::new(),
            saves: VecDeque::new(),
            store: BTreeMap::new(),
            sources: Sources::default(),
            health: VecDeque::new(),
            timer: None,
            ledger: BTreeMap::new(),
            requests: BTreeMap::new(),
            medias: BTreeMap::new(),
            choices: TrackChoices::default(),
            delays: BTreeMap::new(),
            writes: Vec::new(),
            oracle: Oracle::default(),
            log: Vec::new(),
            verbose: false,
            ids: 0,
        }
    }

    pub fn id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    fn own(&mut self, resource: Resource) {
        self.ledger.insert(resource, Life::Live);
    }

    fn must_live(&self, resource: Resource, user: &str) -> Check {
        match self.ledger.get(&resource) {
            Some(Life::Live) => Ok(()),
            life => Err(format!("{user} uses {resource:?}, which is {life:?}")),
        }
    }

    pub fn note(&mut self, line: impl FnOnce() -> String) {
        if self.verbose {
            let line = line();
            self.log.push(line);
        }
    }

    pub fn step(&mut self, op: Op) -> Check {
        self.note(|| format!("{op:?}"));
        match op {
            Op::User(value) => self.user(value)?,
            Op::Run(value) => self.run_player(self.faults && value.is_multiple_of(16))?,
            Op::Reply => self.deliver_reply()?,
            Op::Pick(value) => {
                let signal = self.player.take_signal(value as usize);
                self.wire.extend(signal);
            }
            Op::Deliver => {
                if let Some(signal) = self.wire.pop_front() {
                    self.feed(Input::Player(signal))?;
                }
            }
            Op::Turn(value) => {
                let elapsed = [0, 100, 1_000, 5_000][value as usize % 4];
                self.turn(elapsed)?;
            }
            Op::Job(value) => self.finish_job(value)?,
            Op::Saved(value) => self.finish_save(!self.faults || !value.is_multiple_of(8))?,
            Op::Wait(value) => {
                self.now += [50, 1_000, 20_000, 61_000][value as usize % 4];
                self.fire_timer()?;
            }
            Op::Trouble(value) if self.faults => self.trouble(value),
            Op::Recover(value) if self.faults => self.recover(value),
            Op::PlayerCloses(value) if self.faults => {
                let (reason, code) = match value % 3 {
                    0 => (EndFileReason::Error, -13),
                    1 if self.plays_proxied() => (EndFileReason::Eof, 0),
                    _ => (EndFileReason::Quit, 0),
                };
                self.player.end_file(reason, code);
            }
            Op::Rebind if self.faults => {
                self.sources.generation += 1;
                self.feed(Input::ProxyRebound)?;
            }
            Op::Trouble(_) | Op::Recover(_) | Op::PlayerCloses(_) | Op::Rebind => {}
            Op::Health => {
                if let Some((registration, health)) = self.health.pop_front() {
                    self.feed(Input::SourceHealth {
                        registration,
                        health,
                    })?;
                }
            }
            Op::Drain => self.drain()?,
        }
        self.after_step()
    }

    fn turn(&mut self, elapsed: u64) -> Check {
        self.now += elapsed;
        self.player.turn(elapsed, &self.sources);
        self.fire_timer()
    }

    pub fn fire_timer(&mut self) -> Check {
        match self.timer {
            Some(at) if at <= self.now => self.feed(Input::Timer),
            _ => Ok(()),
        }
    }

    fn run_player(&mut self, fail: bool) -> Check {
        if self.reply.is_some() {
            return Ok(());
        }
        let Some((id, command)) = self.queue.pop_front() else {
            return Ok(());
        };
        let result = self.player.run(&command, fail);
        self.note(|| format!("    player ran {command:?}: {result:?}"));
        self.reply = Some((id, command, result));
        Ok(())
    }

    fn deliver_reply(&mut self) -> Check {
        let Some((id, command, result)) = self.reply.take() else {
            return Ok(());
        };
        let failed = result.is_err();
        self.feed(Input::PlayerReply { id, result })?;
        if failed {
            self.oracle.after_refusal(&command, &self.core.state());
        }
        Ok(())
    }

    /// Finishes everything that can finish without time passing.
    pub fn drain(&mut self) -> Check {
        for _ in 0..2_000 {
            if self.reply.is_some() {
                self.deliver_reply()?;
            } else if let Some(signal) = self.wire.pop_front() {
                self.feed(Input::Player(signal))?;
            } else if let Some(signal) = self.player.take_signal(0) {
                self.wire.push_back(signal);
            } else if !self.queue.is_empty() {
                self.run_player(false)?;
            } else if self.player.is_busy() {
                self.turn(0)?;
            } else if !self.jobs.is_empty() {
                self.finish_job(1 << 8)?;
            } else if let Some((registration, health)) = self.health.pop_front() {
                self.feed(Input::SourceHealth {
                    registration,
                    health,
                })?;
            } else if self.timer.is_some_and(|at| at <= self.now) {
                self.feed(Input::Timer)?;
            } else {
                return self.check_settled();
            }
            self.after_step()?;
        }
        Err("the session never comes to rest".into())
    }

    pub fn is_idle(&self) -> bool {
        self.reply.is_none()
            && self.wire.is_empty()
            && !self.player.has_signals()
            && self.queue.is_empty()
            && !self.player.is_busy()
            && self.jobs.is_empty()
            && self.health.is_empty()
            && self.timer.is_none_or(|at| at > self.now)
    }

    /// Closes the session and lets everything finish.
    pub fn close(&mut self) -> Check {
        let last = self.reached_position();
        self.command(Command::Close)?;
        for _ in 0..200 {
            self.drain()?;
            if self.saves.is_empty() {
                break;
            }
            self.finish_save(true)?;
        }
        if let Some((file, position)) = last {
            let stored = self.store.get(&file).map(|sample| sample.position_ms);
            if stored != Some(position) {
                return Err(format!("{position} of file {file} was lost: {stored:?}"));
            }
        }
        self.check_closed()
    }

    fn plays_proxied(&self) -> bool {
        let file = self.player.file.as_ref();
        file.is_some_and(|file| self.sources.registration(&file.params.url).is_some())
    }

    /// What has to be in the store once the session closed now.
    fn reached_position(&self) -> Option<(u64, u64)> {
        let attempt = self.core.attempt.as_ref()?;
        let playing = attempt.phase == super::super::attempt::Phase::Loaded;
        (playing && attempt.position_known && attempt.seek.is_none())
            .then_some((attempt.origin.file_id?, self.core.state().position_ms))
    }

    fn trouble(&mut self, value: u32) {
        let Some(file) = &self.player.file else {
            return;
        };
        let Some(id) = self.sources.registration(&file.params.url) else {
            return;
        };
        let at = file.position + u64::from(value >> 8) % 8_000;
        if let Some(registration) = self.sources.registrations.get_mut(&id) {
            registration.trouble = Some(match value % 2 {
                0 => Trouble::Stall(at),
                _ => Trouble::Cut(at),
            });
            registration.health = Health::Reconnecting { attempts: 1 };
            self.health.push_back((id, registration.health.clone()));
        }
    }

    fn recover(&mut self, value: u32) {
        let sick = self.sources.registrations.iter_mut();
        let sick: Vec<_> = sick.filter(|(_, r)| r.trouble.is_some()).collect();
        let count = sick.len().max(1);
        let Some((id, registration)) = sick.into_iter().nth(value as usize % count) else {
            return;
        };
        registration.health = match (value >> 8) % 6 {
            0 => failed(ConnectionLostKind::SourceChanged),
            1 => failed(ConnectionLostKind::Unauthorized),
            _ => Health::Healthy,
        };
        if registration.health == Health::Healthy {
            registration.trouble = None;
        }
        self.health.push_back((*id, registration.health.clone()));
    }

    fn finish_save(&mut self, ok: bool) -> Check {
        let Some((seq, sample)) = self.saves.pop_front() else {
            return Ok(());
        };
        let file_id = sample.file_id;
        if ok {
            self.store.insert(file_id, sample);
        }
        self.feed(Input::ProgressSaved { file_id, seq, ok })
    }

    fn finish_job(&mut self, value: u32) -> Check {
        if self.jobs.is_empty() {
            return Ok(());
        }
        let (job, work, cancelled) = self.jobs.remove(value as usize % self.jobs.len());
        let luck = value >> 8;
        // A cancelled job may still have finished in time.
        let result = if cancelled && luck.is_multiple_of(2) {
            JobResult::Cancelled
        } else {
            self.job_result(work, luck)?
        };
        self.note(|| format!("    {job:?} -> {result:?}"));
        if result == (JobResult::Probed { rebound: true }) {
            self.sources.generation += 1;
        }
        self.feed(Input::JobDone { job, result })
    }

    fn job_result(&mut self, work: Work<u32>, luck: u32) -> Result<JobResult, String> {
        let unlucky = self.faults && luck.is_multiple_of(12);
        let error = || {
            JobResult::Failed(OpenErrorInfo {
                category: OpenErrorCategory::Unreachable,
                message: "unreachable".into(),
            })
        };
        Ok(match work {
            Work::Resolve { source, .. } if unlucky || source == UNRESOLVABLE => error(),
            Work::Resolve { source, .. } => {
                let media = MediaId(self.id());
                self.own(Resource::Media(media));
                self.medias.insert(media, source);
                JobResult::Resolved(Resolved {
                    file_id: None,
                    media,
                    filename: "Example.mkv".into(),
                    companions: match source {
                        0 => CompanionKind::Local,
                        1 | 2 => CompanionKind::Remote,
                        _ => CompanionKind::None,
                    },
                })
            }
            Work::Prepare { .. } if unlucky => error(),
            Work::Prepare {
                media,
                registration,
                resume,
            } => {
                let source = self.medias[&media];
                let (mut descriptor, mut proxied) = (None, None);
                let route = match facts(source).1 {
                    Kind::Direct => Route::Direct,
                    Kind::Descriptor => {
                        let id = DescriptorId(self.id());
                        self.own(Resource::Descriptor(id));
                        descriptor = Some(id);
                        Route::Descriptor(id)
                    }
                    Kind::Proxy => {
                        let id = registration.unwrap_or(RegistrationId(self.id()));
                        if registration.is_none() {
                            self.own(Resource::Registration(id));
                            let fresh = Registration {
                                health: Health::Healthy,
                                trouble: None,
                            };
                            self.sources.registrations.insert(id, fresh);
                        }
                        proxied = Some(id);
                        Route::Proxy(id)
                    }
                };
                let url = format!("test://{source}/{}", self.id());
                self.sources.addresses.insert(
                    url.clone(),
                    Address {
                        source,
                        registration: proxied,
                        descriptor,
                        generation: self.sources.generation,
                    },
                );
                let saved = resume.and_then(|file| self.store.get(&file));
                JobResult::Prepared(Prepared {
                    url,
                    route,
                    bars: None,
                    recalled: {
                        let (audio_delay_ms, subtitle_delay_ms) =
                            self.delays.get(&source).copied().unwrap_or_default();
                        Some(Box::new(Recalled {
                            choices: self.choices.clone(),
                            audio_delay_ms,
                            subtitle_delay_ms,
                        }))
                    },
                    resume: saved
                        .filter(|sample| !sample.completed)
                        .map(|sample| (sample.position_ms, sample.duration_ms)),
                })
            }
            Work::MeasureFile { .. } => JobResult::Measured(None),
            Work::CheckEnd { registration } => {
                let healthy = self
                    .sources
                    .registrations
                    .get(&registration)
                    .is_some_and(|r| r.health == Health::Healthy);
                let delivered_to_end = self.player.file.as_ref().is_some_and(|file| {
                    file.delivered
                        && self.sources.registration(&file.params.url) == Some(registration)
                });
                JobResult::End(EndEvidence {
                    healthy,
                    delivered_to_end,
                })
            }
            Work::ProbeProxy { .. } => JobResult::Probed {
                rebound: self.faults && luck.is_multiple_of(4),
            },
            Work::ScanLocalSubtitles { .. } => {
                let names = ["Example.en.srt", "Example.srt"];
                let found = names.map(|name| ScannedSubtitle {
                    file: self.subtitle(name),
                    name: name.into(),
                    tags: SubtitleTagInfo {
                        language: name.contains(".en.").then(|| "en".into()),
                        forced: false,
                        default: false,
                        description: String::new(),
                    },
                });
                JobResult::Scanned(found.into())
            }
            Work::ListCompanions { dir, .. } => {
                if unlucky {
                    return Ok(error());
                }
                JobResult::Listed(match dir.as_str() {
                    "" => vec![
                        entry("Example.mkv", Some(1_000_000)),
                        entry("Example.en.srt", Some(2_000)),
                        entry("Example.ja.sup", Some(200 * 1024 * 1024)),
                        CompanionEntry {
                            path: "Subs".into(),
                            is_dir: true,
                            size: None,
                        },
                    ],
                    "Subs" => vec![
                        entry("Subs/Example.zh.idx", Some(4_000)),
                        entry("Subs/Example.zh.sub", Some(900_000)),
                    ],
                    _ => Vec::new(),
                })
            }
            Work::DownloadCompanion { path, .. } => {
                if unlucky {
                    error()
                } else {
                    JobResult::Subtitle(self.subtitle(&path))
                }
            }
            Work::PrepareSubtitle { .. } if unlucky => error(),
            Work::PrepareSubtitle { .. } => JobResult::Subtitle(self.subtitle("user.srt")),
        })
    }

    fn subtitle(&mut self, name: &str) -> SubtitleFile {
        let file = FileId(self.id());
        self.own(Resource::Subtitle(file));
        SubtitleFile {
            file,
            path: format!("/cache/{}/{name}", file.0),
            bytes: 2_000,
        }
    }

    /// Gives the core one input, carries out its effects, and checks them.
    pub fn feed(&mut self, input: Input<u32>) -> Check {
        self.note(|| {
            let mut line = format!("  <- {input:?}");
            if let Some((end, _)) = line.char_indices().nth(300) {
                line.truncate(end);
            }
            line
        });
        let before = self.core.state();
        let effects = self.core.handle(self.now, input.clone());
        self.carry_out(effects)?;
        self.check_transition(&before, &input)
    }

    /// Runs a user command the way the shell does.
    pub fn command(&mut self, command: Command<u32>) -> Check {
        self.note(|| format!("  <- {command:?}"));
        let before = self.core.state();
        self.oracle.attempt_before = self.core.attempt.as_ref().map(|attempt| attempt.id);
        match self.core.command(self.now, command.clone()) {
            Err(error) => {
                self.note(|| format!("    refused: {error}"));
                if self.core.state() != before {
                    return Err("a refused command changed the state".into());
                }
                if let Command::AddSubtitle { request, .. }
                | Command::DownloadCompanion { request, .. }
                | Command::Flush(request) = command
                {
                    self.requests.remove(&request);
                }
                Ok(())
            }
            Ok(effects) => {
                self.oracle.accepted(&command, &before, self.now);
                self.carry_out(effects)?;
                self.check_command(&command, &before)?;
                self.check_transition(&before, &Input::Command(command))
            }
        }
    }

    fn carry_out(&mut self, effects: Vec<Effect<u32>>) -> Check {
        for effect in effects {
            self.note(|| match &effect {
                Effect::Publish(state) => format!(
                    "  -> Publish {:?} paused={} title={:?} queue={:?}",
                    state.status,
                    state.paused,
                    state.title,
                    state
                        .queue
                        .as_ref()
                        .map(|q| (&q.current_key, q.has_next, q.finished)),
                ),
                effect => format!("  -> {effect:?}"),
            });
            if self.oracle.closed {
                return Err(format!("{effect:?} after the session closed"));
            }
            match effect {
                Effect::HoldSubtitles(_) => {}
                Effect::Remember { media, write } => {
                    self.must_live(Resource::Media(media), "remember")?;
                    let source = self.medias[&media];
                    match write.clone() {
                        TrackWrite::Choice(slot, choice) => self.choices.set(slot, choice),
                        TrackWrite::Forget => self.choices = TrackChoices::default(),
                        TrackWrite::AudioDelay(ms) => self.delays.entry(source).or_default().0 = ms,
                        TrackWrite::SubtitleDelay(ms) => {
                            self.delays.entry(source).or_default().1 = ms
                        }
                        TrackWrite::Bars(_) => {}
                    }
                    self.writes.push(write);
                }
                Effect::Player { id, command } => {
                    self.check_player_command(&command)?;
                    self.oracle.sending(&command);
                    self.queue.push_back((id, command));
                }
                Effect::Start { job, work } => {
                    self.check_work(&work)?;
                    self.jobs.push((job, work, false));
                }
                Effect::Cancel(job) => match self.jobs.iter_mut().find(|(id, ..)| *id == job) {
                    Some(entry) => entry.2 = true,
                    None => return Err(format!("{job:?} is not running")),
                },
                Effect::Save { seq, sample } => {
                    self.check_save(&sample)?;
                    self.saves.push_back((seq, sample));
                }
                Effect::SetTimer(at) => self.timer = at,
                Effect::Publish(state) => self.oracle.published = *state,
                Effect::PublishPosition { position_ms, .. } => {
                    self.oracle.published_position = position_ms;
                }
                Effect::Release(resource) => {
                    self.must_live(resource, "release")?;
                    self.check_unused(resource)?;
                    self.ledger.insert(resource, Life::Released);
                }
                Effect::RetrySource(id) => {
                    self.must_live(Resource::Registration(id), "retry")?;
                    if let Some(registration) = self.sources.registrations.get_mut(&id) {
                        registration.trouble = None;
                        registration.health = Health::Healthy;
                        self.health.push_back((id, Health::Healthy));
                    }
                }
                Effect::Discard(_) => {}
                Effect::Reply { request, result } => match self.requests.get_mut(&request) {
                    Some(answer @ None) => *answer = Some(result),
                    other => return Err(format!("{request:?} answered again: {other:?}")),
                },
                Effect::Closed => self.oracle.closed = true,
            }
        }
        Ok(())
    }

    /// A job takes hold of what it needs when it starts. Later releases do not
    /// disturb it.
    fn check_work(&self, work: &Work<u32>) -> Check {
        match work {
            Work::Prepare { media, .. }
            | Work::ScanLocalSubtitles { media }
            | Work::ListCompanions { media, .. }
            | Work::DownloadCompanion { media, .. } => {
                self.must_live(Resource::Media(*media), "a job")?;
            }
            _ => {}
        }
        match work {
            Work::Prepare {
                registration: Some(id),
                ..
            }
            | Work::CheckEnd { registration: id } => {
                self.must_live(Resource::Registration(*id), "a job")
            }
            _ => Ok(()),
        }
    }
}

pub fn failed(category: ConnectionLostKind) -> Health {
    Health::Failed {
        category,
        message: "connection lost".into(),
    }
}

/// The title equals the key, so what plays can be compared with the queue.
pub fn item(key: &str, source: u32) -> CoreItem<u32> {
    CoreItem {
        key: key.into(),
        title: key.into(),
        file_id: facts(source).0.file_id,
        plays_on_its_own: crate::PlaysOnItsOwn::Always,
        source,
    }
}

fn entry(path: &str, size: Option<u64>) -> CompanionEntry {
    CompanionEntry {
        path: path.into(),
        is_dir: false,
        size,
    }
}

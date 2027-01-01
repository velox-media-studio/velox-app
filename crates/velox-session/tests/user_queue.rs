//! "What plays next": a model of the rules in the design document, compared with
//! `SessionCore` over random histories. The player and the world are faked.
//!
//! `VELOX_QUEUE_RUNS` sets the number of histories, `VELOX_QUEUE_SEED` the
//! first seed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use velox_player::{AfterPlayback, PlaybackStatus, PlayerConfig, PlayerEvent, QueueMode};
use velox_session::core::{
    Command, CompanionKind, CoreItem, CoreOptions, Effect, Input, JobId, JobResult, MediaId,
    PlayerCommand, PlayerReply, PlayerSignal, Prepared, Prop, Resolved, Resource, Route,
    SessionCore, Work,
};
use velox_session::{QueueStart, StartAt};

const DURATION: u64 = 100_000;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[derive(Default)]
struct World {
    now: u64,
    timer: Option<u64>,
    /// Player work, strictly in order: a command to answer or a signal.
    player: VecDeque<Player>,
    /// Background work, finishing in any order.
    jobs: Vec<(JobId, Work<u32>)>,
    saves: VecDeque<(u64, u64)>,
    /// Items the player was told to load since the last look.
    loads: Vec<u32>,
    seeks_to_start: usize,
    entry: i64,
    position: u64,
    eof: bool,
    next_media: u64,
    media: BTreeMap<MediaId, u32>,
}

enum Player {
    Command(velox_session::core::CommandId, PlayerCommand),
    Signal(PlayerSignal),
}

struct Run {
    core: SessionCore<u32>,
    world: World,
    log: Vec<String>,
}

impl Run {
    fn apply(&mut self, effects: Vec<Effect<u32>>) {
        for effect in effects {
            match effect {
                Effect::Player { id, command } => {
                    self.world.player.push_back(Player::Command(id, command))
                }
                Effect::Start { job, work } => self.world.jobs.push((job, work)),
                Effect::Save { seq, sample } => self.world.saves.push_back((sample.file_id, seq)),
                Effect::SetTimer(at) => self.world.timer = at,
                Effect::Release(Resource::Media(id)) => {
                    assert!(
                        self.world.media.remove(&id).is_some(),
                        "media {id:?} released twice\n{}",
                        self.log.join("\n")
                    );
                }
                _ => {}
            }
        }
    }

    fn input(&mut self, input: Input<u32>) {
        let effects = self.core.handle(self.world.now, input);
        self.apply(effects);
    }

    fn command(&mut self, command: Command<u32>) -> bool {
        match self.core.command(self.world.now, command) {
            Ok(effects) => {
                self.apply(effects);
                true
            }
            Err(_) => false,
        }
    }

    /// One piece of outside work. False when nothing is waiting.
    fn step(&mut self, rng: &mut Rng) -> bool {
        let w = &mut self.world;
        let mut ready = Vec::new();
        if !w.player.is_empty() {
            ready.push(0);
        }
        if !w.jobs.is_empty() {
            ready.push(1);
        }
        if !w.saves.is_empty() {
            ready.push(2);
        }
        if ready.is_empty() {
            return false;
        }
        match ready[rng.below(ready.len())] {
            0 => match w.player.pop_front().unwrap() {
                Player::Signal(signal) => self.input(Input::Player(signal)),
                Player::Command(id, command) => {
                    let reply = self.player(command);
                    self.input(Input::PlayerReply {
                        id,
                        result: Ok(reply),
                    });
                }
            },
            1 => {
                let at = rng.below(w.jobs.len());
                let (job, work) = w.jobs.remove(at);
                let result = self.job(work);
                self.input(Input::JobDone { job, result });
            }
            _ => {
                let (file_id, seq) = w.saves.pop_front().unwrap();
                self.input(Input::ProgressSaved {
                    file_id,
                    seq,
                    ok: true,
                });
            }
        }
        true
    }

    fn player(&mut self, command: PlayerCommand) -> PlayerReply {
        let w = &mut self.world;
        // Answered before anything that was queued after this command.
        let mut signals = Vec::new();
        let reply = match command {
            PlayerCommand::Load(load) => {
                let item = load.url.rsplit('/').next().unwrap().parse().unwrap();
                w.loads.push(item);
                w.entry += 1;
                w.position = load.start_ms.unwrap_or(0);
                w.eof = false;
                signals.push(PlayerSignal::Event(PlayerEvent::StartFile {
                    entry_id: w.entry,
                }));
                signals.push(PlayerSignal::Event(PlayerEvent::FileLoaded));
                signals.push(PlayerSignal::Event(PlayerEvent::PlaybackRestart));
                PlayerReply::Entry(w.entry)
            }
            PlayerCommand::Seek { target, .. } => {
                use velox_session::core::SeekTarget;
                if let SeekTarget::Absolute(ms) = target {
                    w.position = ms;
                    w.eof = false;
                    if ms == 0 {
                        w.seeks_to_start += 1;
                    }
                }
                signals.push(PlayerSignal::Event(PlayerEvent::Seek));
                signals.push(PlayerSignal::Event(PlayerEvent::PlaybackRestart));
                PlayerReply::Done
            }
            PlayerCommand::Query(_) => PlayerReply::Props(vec![
                Prop::EofReached(w.eof),
                Prop::Seeking(false),
                Prop::Duration(Some(DURATION)),
                Prop::Position(Some(w.position)),
            ]),
            PlayerCommand::Fence(number) => {
                signals.push(PlayerSignal::Fence(number));
                PlayerReply::Done
            }
            _ => PlayerReply::Done,
        };
        for signal in signals.into_iter().rev() {
            w.player.push_front(Player::Signal(signal));
        }
        reply
    }

    fn job(&mut self, work: Work<u32>) -> JobResult {
        let w = &mut self.world;
        match work {
            Work::Resolve { source, .. } => {
                w.next_media += 1;
                let media = MediaId(w.next_media);
                w.media.insert(media, source);
                JobResult::Resolved(Resolved {
                    file_id: None,
                    media,
                    filename: format!("{source}.mkv"),
                    companions: CompanionKind::None,
                })
            }
            // Media may be released while a cancelled job still runs.
            Work::Prepare { media, .. } => match w.media.get(&media) {
                Some(item) => JobResult::Prepared(Prepared {
                    bars: None,
                    recalled: None,
                    url: format!("/m/{item}"),
                    route: Route::Direct,
                    resume: None,
                }),
                None => JobResult::Cancelled,
            },
            Work::ScanLocalSubtitles { .. } => JobResult::Scanned(Vec::new()),
            Work::MeasureFile { .. } => JobResult::Measured(None),
            _ => JobResult::Cancelled,
        }
    }

    fn drain(&mut self, rng: &mut Rng) {
        for _ in 0..10_000 {
            if !self.step(rng) {
                return;
            }
        }
        panic!("never settled\n{}", self.log.join("\n"));
    }

    /// Lets time pass for delayed automatic starts.
    fn wait(&mut self, rng: &mut Rng) {
        for _ in 0..8 {
            self.drain(rng);
            if !self.world.loads.is_empty() {
                return;
            }
            let Some(at) = self.world.timer.take() else {
                return;
            };
            self.world.now = self.world.now.max(at);
            self.input(Input::Timer);
        }
    }
}

/// The document's rules.
#[derive(Default)]
struct Model {
    queue: Vec<u32>,
    current: Option<u32>,
    /// What followed the current item when it was taken out of the queue.
    after_removed: Vec<u32>,
    /// The document does not say who follows; only consistency is checked.
    unsure: bool,
    mode: QueueMode,
    after: AfterPlayback,
    history: Vec<u32>,
    played: BTreeSet<u32>,
    /// The whole queue was replaced: the first new item follows.
    replaced: bool,
    /// Sitting on the last frame.
    ended: bool,
}

enum Follower {
    Item(u32),
    None,
    /// Shuffle: any of these.
    Any(Vec<u32>),
}

impl Model {
    fn listed(&self) -> bool {
        self.current.is_some_and(|c| self.queue.contains(&c))
    }

    fn follower(&self) -> Follower {
        let Some(current) = self.current else {
            return Follower::None;
        };
        if self.mode == QueueMode::Shuffle {
            let left: Vec<u32> = self
                .queue
                .iter()
                .copied()
                .filter(|k| !self.played.contains(k) && *k != current)
                .collect();
            return if left.is_empty() {
                Follower::None
            } else {
                Follower::Any(left)
            };
        }
        let wrap = || match (self.mode, self.queue.first()) {
            (QueueMode::RepeatAll, Some(first)) => Follower::Item(*first),
            _ => Follower::None,
        };
        if self.replaced {
            return self
                .queue
                .first()
                .map_or(Follower::None, |k| Follower::Item(*k));
        }
        match self.queue.iter().position(|k| *k == current) {
            Some(at) => self
                .queue
                .get(at + 1)
                .map_or_else(wrap, |k| Follower::Item(*k)),
            None => self
                .after_removed
                .iter()
                .find(|k| self.queue.contains(k))
                .map_or_else(wrap, |k| Follower::Item(*k)),
        }
    }

    fn start(&mut self, item: u32) {
        self.current = Some(item);
        self.after_removed.clear();
        self.unsure = false;
        self.played.insert(item);
        self.ended = false;
        self.replaced = false;
        self.new_cycle();
    }

    /// Once everything in a shuffled queue was heard, a new cycle begins with
    /// only the current item counted as heard.
    fn new_cycle(&mut self) {
        let all_heard = self.queue.iter().all(|k| self.played.contains(k));
        if self.mode == QueueMode::Shuffle && all_heard {
            self.played.clear();
            self.played.extend(self.current);
        }
    }

    fn edit(&mut self, queue: Vec<u32>) {
        let before = std::mem::replace(&mut self.queue, queue);
        self.new_cycle();
        let Some(current) = self.current else { return };
        if self.queue.contains(&current) {
            self.after_removed.clear();
            self.replaced = false;
            self.unsure = false;
            return;
        }
        // A second change after the removal: the document does not say how
        // items added since then count.
        if !before.contains(&current) && self.queue.iter().any(|k| !before.contains(k)) {
            self.unsure = true;
        }
        if !before.is_empty() && !before.iter().any(|k| self.queue.contains(k)) {
            self.replaced = true;
        } else if let Some(at) = before.iter().position(|k| *k == current) {
            self.after_removed = before[at + 1..].to_vec();
        }
    }
}

fn items(keys: &[u32]) -> Vec<CoreItem<u32>> {
    keys.iter()
        .map(|k| CoreItem {
            key: k.to_string(),
            title: format!("t{k}"),
            file_id: Some(*k as u64 + 1),
            plays_on_its_own: velox_session::PlaysOnItsOwn::Always,
            source: *k,
        })
        .collect()
}

fn check(run: &Run, model: &Model) {
    let state = run.core.state();
    let fail = |what: String| -> ! {
        panic!(
            "{what}\nqueue={:?} current={:?} mode={:?} after={:?} ended={}\nstate={:?} {:?}\n{}",
            model.queue,
            model.current,
            model.mode,
            model.after,
            model.ended,
            state.status,
            state.queue,
            run.log.join("\n")
        )
    };
    if model.current.is_none() {
        return;
    }
    let Some(queue) = &state.queue else {
        if model.queue.is_empty() {
            return;
        }
        fail("no queue in the state".into())
    };
    let key = model
        .current
        .filter(|_| model.listed())
        .map(|k| k.to_string());
    if queue.current_key != key {
        fail(format!("current key should be {key:?}"));
    }
    if queue.total != model.queue.len() {
        fail("wrong total".into());
    }
    if model.unsure || model.mode == QueueMode::Shuffle {
        return;
    }
    // What the app offers as "next".
    let follower = model.follower();
    // A button for "next" that only replays may be shown or not.
    if matches!(follower, Follower::Item(k) if Some(k) == model.current) {
        return;
    }
    let title = match follower {
        Follower::Item(k) => Some(format!("t{k}")),
        _ => None,
    };
    if model.mode != QueueMode::RepeatOne && queue.next_title != title {
        fail(format!("next title should be {title:?}"));
    }
    if model.mode != QueueMode::RepeatOne && queue.has_next != title.is_some() {
        fail(format!("has_next should be {}", title.is_some()));
    }
}

fn history(seed: u64, steps: usize) -> usize {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let options = CoreOptions {
        shuffle_seed: seed,
        ..CoreOptions::default()
    };
    let mut run = Run {
        core: SessionCore::new(PlayerConfig::default(), options),
        world: World::default(),
        log: vec![format!("seed {seed}")],
    };
    let mut model = Model::default();
    let mut next_key = 0u32;
    let mut fresh = |n: usize| -> Vec<u32> {
        (0..n)
            .map(|_| {
                next_key += 1;
                next_key
            })
            .collect()
    };
    let mut done = 0;

    for _ in 0..steps {
        done += 1;
        let choice = if model.current.is_none() {
            0
        } else {
            rng.below(14)
        };
        run.world.loads.clear();
        run.world.seeks_to_start = 0;
        match choice {
            0 => {
                let keys = fresh(1 + rng.below(5));
                let at = rng.below(keys.len());
                run.log.push(format!("open {keys:?} at {at}"));
                assert!(run.command(Command::OpenQueue {
                    items: items(&keys),
                    start: QueueStart::Index(at),
                    start_at: StartAt::Beginning,
                    paused: false,
                }));
                model.queue = keys.clone();
                model.history.clear();
                model.played.clear();
                model.start(keys[at]);
                run.drain(&mut rng);
                expect_load(&run, keys[at]);
            }
            1 => {
                run.log.push("next".into());
                let follower = model.follower();
                let ok = run.command(Command::Next);
                run.drain(&mut rng);
                match follower {
                    // Only a replay could follow: refusing is as good.
                    Follower::Item(k) if Some(k) == model.current => {}
                    _ if model.unsure => {}
                    Follower::Item(k) if !model.unsure => {
                        assert!(ok, "next refused\n{}", run.log.join("\n"));
                        expect_load(&run, k);
                    }
                    Follower::Any(left) if ok => {
                        let got = *run.world.loads.last().expect("a load");
                        assert!(
                            left.contains(&got),
                            "shuffle repeated {got}\n{}",
                            run.log.join("\n")
                        );
                    }
                    Follower::Any(_) => panic!("shuffle next refused\n{}", run.log.join("\n")),
                    _ => {}
                }
                if let (true, Some(&got)) = (ok, run.world.loads.last()) {
                    model.history.extend(model.current);
                    model.start(got);
                }
            }
            2 => {
                run.log.push("previous".into());
                while model
                    .history
                    .last()
                    .is_some_and(|k| !model.queue.contains(k) || Some(*k) == model.current)
                {
                    model.history.pop();
                }
                let want = if model.mode == QueueMode::Shuffle {
                    model.history.pop()
                } else {
                    model.history.pop();
                    model
                        .current
                        .and_then(|c| model.queue.iter().position(|k| *k == c))
                        .and_then(|at| at.checked_sub(1))
                        .map(|at| model.queue[at])
                };
                let ok = run.command(Command::Previous);
                run.drain(&mut rng);
                if let Some(k) = want {
                    assert!(ok, "previous refused\n{}", run.log.join("\n"));
                    expect_load(&run, k);
                }
                if let (true, Some(&got)) = (ok, run.world.loads.last()) {
                    assert!(
                        Some(got) != model.current || model.mode != QueueMode::Shuffle,
                        "previous stayed on {got}\n{}",
                        run.log.join("\n")
                    );
                    model.start(got);
                }
            }
            3 if !model.queue.is_empty() => {
                let k = model.queue[rng.below(model.queue.len())];
                run.log.push(format!("jump {k}"));
                assert!(run.command(Command::Jump(k.to_string())));
                run.drain(&mut rng);
                if model.current != Some(k) {
                    expect_load(&run, k);
                    model.history.extend(model.current);
                }
                model.start(k);
            }
            4 => {
                let mode = [
                    QueueMode::Sequential,
                    QueueMode::RepeatOne,
                    QueueMode::RepeatAll,
                    QueueMode::Shuffle,
                ][rng.below(4)];
                run.log.push(format!("mode {mode:?}"));
                assert!(run.command(Command::SetQueueMode(mode)));
                let changed = model.mode != mode;
                model.mode = mode;
                if changed {
                    // Turning shuffle on starts a cycle with what is playing.
                    model.history.clear();
                    model.played.clear();
                    model.played.extend(model.current);
                    model.new_cycle();
                }
                run.drain(&mut rng);
                expect_no_load(&run);
            }
            5 => {
                let after = [
                    AfterPlayback::Next,
                    AfterPlayback::Next,
                    AfterPlayback::Pause,
                    AfterPlayback::Close,
                ][rng.below(4)];
                run.log.push(format!("after {after:?}"));
                assert!(run.command(Command::SetAfterPlayback(after)));
                model.after = after;
                run.drain(&mut rng);
                expect_no_load(&run);
            }
            6..=8 if !model.queue.is_empty() || choice == 7 => {
                let mut queue = model.queue.clone();
                match choice {
                    6 => {
                        // Remove one, the current one often.
                        let at = model
                            .current
                            .filter(|_| rng.below(2) == 0)
                            .and_then(|c| queue.iter().position(|k| *k == c))
                            .unwrap_or_else(|| rng.below(queue.len()));
                        queue.remove(at);
                        run.log.push(format!("remove -> {queue:?}"));
                    }
                    7 => {
                        if rng.below(4) == 0 {
                            queue = fresh(1 + rng.below(4));
                            run.log.push(format!("replace all -> {queue:?}"));
                        } else {
                            let at = rng.below(queue.len() + 1);
                            queue.insert(at, fresh(1)[0]);
                            run.log.push(format!("insert -> {queue:?}"));
                        }
                    }
                    _ => {
                        let from = rng.below(queue.len());
                        let to = rng.below(queue.len());
                        let k = queue.remove(from);
                        queue.insert(to, k);
                        run.log.push(format!("move {k} to {to} -> {queue:?}"));
                        assert!(run.command(Command::MoveItem {
                            key: k.to_string(),
                            to,
                        }));
                    }
                }
                if queue.is_empty() {
                    // An empty replacement may be refused; then nothing changes.
                    if !run.command(Command::ReplaceQueue(Vec::new())) {
                        continue;
                    }
                } else if choice != 8 {
                    assert!(run.command(Command::ReplaceQueue(items(&queue))));
                }
                model.edit(queue);
                run.drain(&mut rng);
                expect_no_load(&run);
            }
            9 => {
                // Near the end, so the next item is looked at early.
                run.log.push("near the end".into());
                if !model.ended {
                    run.world.position = DURATION - 20_000;
                    run.input(Input::Player(PlayerSignal::Prop(Prop::Position(Some(
                        DURATION - 20_000,
                    )))));
                }
                run.drain(&mut rng);
                expect_no_load(&run);
            }
            10..=12 if !model.ended => {
                run.log.push("finish".into());
                run.world.position = DURATION;
                run.world.eof = true;
                run.input(Input::Player(PlayerSignal::Prop(Prop::EofReached(true))));
                run.wait(&mut rng);
                finished(&mut run, &mut model);
            }
            13 => {
                // Several jumps before anything answers: the last one wins.
                if model.queue.is_empty() {
                    continue;
                }
                let mut last = model.current;
                for _ in 0..2 + rng.below(6) {
                    let k = model.queue[rng.below(model.queue.len())];
                    run.log.push(format!("quick jump {k}"));
                    assert!(run.command(Command::Jump(k.to_string())));
                    for _ in 0..rng.below(4) {
                        run.step(&mut rng);
                    }
                    if last != Some(k) {
                        model.history.extend(last);
                        model.played.insert(k);
                    }
                    model.start(k);
                    last = Some(k);
                }
                run.drain(&mut rng);
                let want = model.current.unwrap();
                if let Some(&got) = run.world.loads.last() {
                    assert_eq!(got, want, "wrong item plays\n{}", run.log.join("\n"));
                }
                // Intermediate items may or may not have become "previous".
                model.history.clear();
                run.command(Command::Stop);
                run.drain(&mut rng);
                model.current = None;
            }
            _ => continue,
        }
        run.log.push(format!(
            "    loads {:?} {:?} seeks={} {:?}",
            run.world.loads,
            run.core.state().status,
            run.world.seeks_to_start,
            run.core
                .state()
                .queue
                .map(|q| (q.current_key, q.has_previous, q.has_next, q.finished))
        ));
        check(&run, &model);
    }

    run.command(Command::Close);
    run.drain(&mut rng);
    assert!(
        run.world.media.is_empty(),
        "media never released: {:?}\n{}",
        run.world.media,
        run.log.join("\n")
    );
    done
}

fn expect_load(run: &Run, item: u32) {
    assert_eq!(
        run.world.loads.last(),
        Some(&item),
        "should load {item}\n{}",
        run.log.join("\n")
    );
}

fn expect_no_load(run: &Run) {
    assert!(
        run.world.loads.is_empty(),
        "an edit loaded {:?}\n{}",
        run.world.loads,
        run.log.join("\n")
    );
}

fn finished(run: &mut Run, model: &mut Model) {
    let state = run.core.state();
    let current = model.current.unwrap();
    let loaded = run.world.loads.last().copied();
    let replayed = loaded == Some(current) || (loaded.is_none() && run.world.seeks_to_start > 0);
    let log = || run.log.join("\n");
    if model.after != AfterPlayback::Next {
        assert_eq!(loaded, None, "advanced although told not to\n{}", log());
        let closing = state.queue.as_ref().is_some_and(|q| q.close_requested);
        if model.mode != QueueMode::RepeatOne && state.queue.is_some() {
            assert_eq!(closing, model.after == AfterPlayback::Close, "{}", log());
        }
        model.ended = !replayed;
        return;
    }
    if model.mode == QueueMode::RepeatOne {
        if model.listed() {
            assert!(replayed, "repeat one did not replay\n{}", log());
        } else if let Some(got) = loaded {
            model.history.extend(model.current);
            model.start(got);
        } else {
            model.ended = !replayed;
        }
        return;
    }
    let follower = model.follower();
    match (follower, loaded) {
        _ if model.unsure => {}
        (Follower::Item(k), got) => {
            let same = k == current && replayed;
            assert!(
                same || got == Some(k),
                "{k} should follow {current}\n{}",
                log()
            );
        }
        (Follower::Any(left), Some(got)) => {
            assert!(left.contains(&got), "shuffle repeated {got}\n{}", log())
        }
        (Follower::Any(left), None) => panic!("shuffle stopped with {left:?} left\n{}", log()),
        (Follower::None, got) => {
            assert_eq!(got, None, "nothing should follow {current}\n{}", log());
            assert_eq!(state.status, PlaybackStatus::Ended, "{}", log());
            // An emptied queue has no state to say it in.
            assert!(state.queue.is_none_or(|q| q.finished), "{}", log());
        }
    }
    match loaded {
        Some(got) if got != current => {
            model.history.extend(model.current);
            model.start(got);
        }
        Some(_) => model.ended = false,
        None => model.ended = !replayed,
    }
}

fn run_histories(count: u64) {
    let first = std::env::var("VELOX_QUEUE_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let count = std::env::var("VELOX_QUEUE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(count);
    let mut steps = 0;
    let mut failures = 0;
    // Failures grouped by their first line, with the shortest log of each.
    let mut kinds: BTreeMap<String, (u64, String)> = BTreeMap::new();
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    for seed in first..first + count {
        match std::panic::catch_unwind(|| history(seed, 40)) {
            Ok(done) => steps += done,
            Err(payload) => {
                failures += 1;
                let text = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .unwrap_or_else(|| "panic".into());
                let kind: String = text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_ascii_digit())
                    .collect();
                let entry = kinds.entry(kind).or_insert((0, text.clone()));
                entry.0 += 1;
                if text.len() < entry.1.len() {
                    entry.1 = text;
                }
            }
        }
    }
    std::panic::set_hook(quiet);
    for (kind, (count, log)) in &kinds {
        eprintln!("=== {count} x {kind}\n{log}\n");
    }
    eprintln!("{count} histories, {steps} steps without a failure, {failures} failed");
    assert_eq!(failures, 0, "see the logs above");
}

#[test]
fn random_queue_histories() {
    run_histories(2_000);
}

#[test]
#[ignore = "long: about four million steps, run with --release"]
fn random_queue_histories_long() {
    run_histories(100_000);
}

/// A run over chosen items, to ask one question at a time.
fn queue(keys: &[u32], at: usize) -> (Run, Rng) {
    let mut run = Run {
        core: SessionCore::new(PlayerConfig::default(), CoreOptions::default()),
        world: World::default(),
        log: Vec::new(),
    };
    let mut rng = Rng(1);
    assert!(run.command(Command::OpenQueue {
        items: items(keys),
        start: QueueStart::Index(at),
        start_at: StartAt::Beginning,
        paused: false,
    }));
    run.drain(&mut rng);
    run.world.loads.clear();
    (run, rng)
}

fn next_title(run: &Run) -> Option<String> {
    run.core.state().queue.and_then(|q| q.next_title)
}

#[test]
fn previous_without_shuffle_goes_to_the_item_listed_before() {
    let (mut run, mut rng) = queue(&[1, 2, 3], 0);
    run.command(Command::Jump("3".into()));
    run.drain(&mut rng);
    run.world.loads.clear();
    run.command(Command::Previous);
    run.drain(&mut rng);
    assert_eq!(run.world.loads, [2]);
}

#[test]
fn previous_in_shuffle_leaves_the_current_item() {
    let (mut run, mut rng) = queue(&[1, 2, 3], 1);
    run.command(Command::SetQueueMode(QueueMode::Shuffle));
    run.drain(&mut rng);
    let mut heard = vec![2];
    for _ in 0..2 {
        run.command(Command::Next);
        run.drain(&mut rng);
        heard.append(&mut run.world.loads);
    }
    let (first, second, third) = (heard[0], heard[1], heard[2]);
    run.command(Command::ReplaceQueue(items(&[first, second])));
    run.command(Command::Jump(second.to_string()));
    run.drain(&mut rng);
    run.world.loads.clear();
    run.command(Command::Previous);
    run.drain(&mut rng);
    assert_eq!(run.world.loads, [first], "was on {second}, removed {third}");
}

/// Plays one cycle and returns what was heard, starting with `first`.
fn one_cycle(run: &mut Run, rng: &mut Rng, first: u32) -> Vec<u32> {
    let mut heard = vec![first];
    for _ in 0..2 {
        assert!(run.command(Command::Next));
        run.drain(rng);
        heard.append(&mut run.world.loads);
    }
    heard.sort_unstable();
    heard
}

#[test]
fn shuffle_plays_every_item_of_a_new_queue_once() {
    for seed in 0..50 {
        let (mut run, mut rng) = queue(&[9], 0);
        run.command(Command::SetShuffleSeed(seed));
        run.command(Command::SetQueueMode(QueueMode::Shuffle));
        assert!(run.command(Command::OpenQueue {
            items: items(&[1, 2, 3]),
            start: QueueStart::Index(1),
            start_at: StartAt::Beginning,
            paused: false,
        }));
        run.drain(&mut rng);
        run.world.loads.clear();
        assert_eq!(one_cycle(&mut run, &mut rng, 2), [1, 2, 3], "seed {seed}");
    }
}

#[test]
fn shuffle_does_not_return_to_the_item_playing_when_it_was_turned_on() {
    for seed in 0..50 {
        let (mut run, mut rng) = queue(&[1, 2, 3], 1);
        run.command(Command::SetShuffleSeed(seed));
        run.command(Command::SetQueueMode(QueueMode::Shuffle));
        run.drain(&mut rng);
        assert_eq!(one_cycle(&mut run, &mut rng, 2), [1, 2, 3], "seed {seed}");
    }
}

#[test]
fn next_leaves_a_removed_item_under_repeat_one() {
    let (mut run, mut rng) = queue(&[1, 2, 3], 1);
    run.command(Command::ReplaceQueue(items(&[1, 3])));
    run.command(Command::SetQueueMode(QueueMode::RepeatOne));
    run.drain(&mut rng);
    run.command(Command::Next);
    run.drain(&mut rng);
    assert_eq!(run.world.loads, [3]);
}

/// The document: after the current item is removed, the nearest later
/// surviving item follows. Changing the mode must not forget that.
#[test]
fn a_removed_current_item_keeps_its_successor_across_a_mode_change() {
    let (mut run, mut rng) = queue(&[1, 2, 3], 1);
    run.command(Command::ReplaceQueue(items(&[1, 3])));
    run.drain(&mut rng);
    assert_eq!(next_title(&run).as_deref(), Some("t3"), "after removal");
    run.command(Command::SetQueueMode(QueueMode::RepeatAll));
    run.drain(&mut rng);
    assert_eq!(next_title(&run).as_deref(), Some("t3"), "after RepeatAll");
}

//! The rules of what is fetched and shown.

use velox_preview::{GrabRequest, Job, JobKind, Outcome, Planner, PlannerConfig, Playback, Show};

const HOUR: u64 = 3_600_000;

fn planner(local: bool, fetch_ahead: bool) -> Planner {
    Planner::new(PlannerConfig {
        duration_ms: HOUR,
        local,
        // One megabyte a second.
        content_bytes: 3_600 * 1_000_000,
        fetch_ahead,
    })
}

/// A planner for a file with a keyframe every `every` milliseconds.
fn indexed(local: bool, fetch_ahead: bool, every: u64) -> Planner {
    let mut planner = planner(local, fetch_ahead);
    planner.set_keyframes((0..HOUR / every).map(|i| i * every).collect());
    planner
}

fn got(time_ms: u64) -> Outcome {
    Outcome::Got {
        time_ms,
        bytes: 300_000,
        line_speed: Some(30_000_000),
    }
}

fn keyframe(job: Option<Job>) -> u64 {
    match job {
        Some(Job {
            request: GrabRequest::Keyframe { ms },
            ..
        }) => ms,
        other => panic!("expected a keyframe job, got {other:?}"),
    }
}

fn show(for_ms: u64, time_ms: u64) -> Option<Show> {
    Some(Show { for_ms, time_ms })
}

fn buffered(ahead_ms: u64) -> Playback {
    Playback {
        position_ms: 0,
        buffered_ahead_ms: Some(ahead_ms),
        buffered_to_end: false,
    }
}

/// Answers every job with the request's own time until there is none.
fn drain(planner: &mut Planner, mut now: u64) -> Vec<Job> {
    let mut jobs = Vec::new();
    while jobs.len() < 2_000 {
        match planner.next_job(now) {
            Some(job) => {
                planner.finished(now, got(job.request.ms()));
                jobs.push(job);
            }
            None => match planner.wake_at(now) {
                Some(at) => now = at,
                None => break,
            },
        }
    }
    jobs
}

#[test]
fn a_new_target_fetches_its_keyframe() {
    let mut p = indexed(false, false, 10_000);
    assert_eq!(p.drag(0, 41_000), None);
    assert_eq!(keyframe(p.next_job(0)), 40_000);
    assert_eq!(p.finished(5, got(40_000)), show(41_000, 40_000));
}

#[test]
fn the_nearest_keyframe_is_on_either_side() {
    for (target, expected) in [(34_000, 30_000), (36_000, 40_000), (35_000, 30_000)] {
        let mut p = indexed(false, false, 10_000);
        p.drag(0, target);
        assert_eq!(keyframe(p.next_job(0)), expected, "target {target}");
    }
}

#[test]
fn a_kept_picture_is_shown_at_once_and_no_keyframe_is_fetched() {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(40_000, 40_000);
    assert_eq!(p.drag(0, 38_000), show(38_000, 40_000));
    // Only the exact frame is left to get.
    assert_eq!(p.next_job(1_000).map(|job| job.kind), Some(JobKind::Exact));
}

#[test]
fn the_closest_kept_picture_is_shown_while_the_right_one_is_fetched() {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(10_000, 10_000);
    p.add_picture(90_000, 90_000);
    assert_eq!(p.drag(0, 62_000), show(62_000, 90_000));
    assert_eq!(keyframe(p.next_job(0)), 60_000);
    assert_eq!(p.finished(5, got(60_000)), show(62_000, 60_000));
}

#[test]
fn the_picture_only_changes_for_a_closer_one() {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(0, 0);
    p.add_picture(100_000, 100_000);
    assert_eq!(p.drag(0, 10_000), show(10_000, 0));
    // Still nearer the start: stays.
    assert_eq!(p.drag(1, 40_000), None);
    assert_eq!(p.drag(2, 60_000), show(60_000, 100_000));
}

#[test]
fn only_one_frame_is_fetched_at_a_time_and_old_targets_are_dropped() {
    let mut p = indexed(false, false, 10_000);
    p.drag(0, 100_000);
    assert_eq!(keyframe(p.next_job(0)), 100_000);
    for i in 0..30u64 {
        p.drag(i, 200_000 + i * 10_000);
        assert_eq!(p.next_job(i), None);
    }
    p.finished(40, got(100_000));
    assert_eq!(keyframe(p.next_job(40)), 490_000);
}

#[test]
fn a_late_frame_is_shown_when_closer_and_only_kept_when_not() {
    let mut p = indexed(false, false, 10_000);
    p.drag(0, 100_000);
    p.next_job(0);
    // Nothing is shown yet, so the old target's frame is better than nothing.
    p.drag(1, 500_000);
    assert_eq!(p.finished(2, got(100_000)), show(500_000, 100_000));

    p.next_job(2);
    p.drag(3, 100_000);
    assert_eq!(p.finished(4, got(500_000)), None);
    assert_eq!(p.answers_until(500_000), Some(500_000));
    assert_eq!(p.drag(5, 500_000), show(500_000, 500_000));
}

#[test]
fn without_an_index_a_picture_within_a_second_counts() {
    let mut p = planner(false, false);
    p.add_picture(50_000, 50_000);
    p.drag(0, 50_900);
    assert_eq!(p.next_job(0), None);
    p.drag(1, 51_100);
    assert_eq!(keyframe(p.next_job(1)), 51_100);
}

#[test]
fn without_an_index_a_long_keyframe_gap_is_not_asked_for_twice() {
    let mut p = planner(false, false);
    p.drag(0, 25_000);
    p.next_job(0);
    p.finished(1, got(5_000));
    for target in [24_000, 6_000, 12_000, 25_000] {
        p.drag(2, target);
        assert_eq!(p.next_job(2), None, "target {target}");
    }
    p.drag(3, 26_500);
    assert_eq!(keyframe(p.next_job(3)), 26_500);
}

#[test]
fn a_resting_finger_on_a_local_file_gets_the_exact_frame() {
    let mut p = indexed(true, false, 10_000);
    p.drag(1_000, 44_000);
    p.next_job(1_000);
    p.finished(1_010, got(40_000));
    assert_eq!(p.next_job(1_100), None);
    assert_eq!(p.wake_at(1_100), Some(1_130));
    // Staying put does not restart the wait.
    p.drag(1_120, 44_000);
    let job = p.next_job(1_130).expect("exact job");
    assert_eq!(job.kind, JobKind::Exact);
    assert_eq!(job.request, GrabRequest::Exact { ms: 44_000 });
    assert_eq!(p.finished(1_300, got(44_000)), show(44_000, 44_000));
    assert_eq!(p.next_job(5_000), None);
}

#[test]
fn moving_on_restarts_the_wait_for_the_exact_frame() {
    let mut p = indexed(true, false, 10_000);
    p.add_picture(40_000, 40_000);
    p.drag(0, 44_000);
    p.drag(100, 43_000);
    assert_eq!(p.next_job(140), None);
    assert!(p.next_job(230).is_some());
}

#[test]
fn a_network_file_gets_the_exact_frame_too() {
    let mut p = indexed(false, false, 10_000);
    p.drag(0, 44_000);
    p.next_job(0);
    p.finished(1, got(40_000));
    assert_eq!(p.next_job(100), None);
    assert_eq!(p.wake_at(100), Some(130));
    let job = p.next_job(130).expect("exact job");
    assert_eq!(job.request, GrabRequest::Exact { ms: 44_000 });
    // One try for one place, whatever came of it.
    p.finished(200, Outcome::Failed);
    assert_eq!(p.next_job(10_000), None);
    assert_eq!(p.wake_at(10_000), None);
}

#[test]
fn a_picture_within_50_ms_needs_no_exact_frame() {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(40_000, 40_000);
    p.drag(0, 40_050);
    assert_eq!(p.next_job(1_000), None);
    p.drag(1_000, 40_051);
    assert!(p.next_job(1_200).is_some());
}

#[test]
fn a_slowly_moving_finger_gets_exact_frames_without_resting() {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(40_000, 40_000);
    // Not yet down long enough to tell how fast it is.
    for step in 0..3 {
        p.drag(step * 50, 41_000 + step * 100);
        assert_eq!(p.next_job(step * 50), None);
    }
    p.drag(150, 41_300);
    let job = p.next_job(150).expect("exact job");
    assert_eq!(job.request, GrabRequest::Exact { ms: 41_300 });
}

#[test]
fn a_quickly_moving_finger_gets_keyframes_only() {
    let mut p = indexed(false, false, 10_000);
    for step in 0..40 {
        let now = step * 50;
        p.drag(now, 5_000 + step * 3_000);
        if let Some(job) = p.next_job(now) {
            assert_eq!(job.kind, JobKind::Drag);
            p.finished(now, got(job.request.ms()));
        }
    }
}

/// A finger resting at 44 s, its exact frame on the way.
fn waiting_for_exact() -> Planner {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(40_000, 40_000);
    p.add_picture(50_000, 50_000);
    p.drag(0, 44_000);
    assert_eq!(p.next_job(200).expect("exact job").kind, JobKind::Exact);
    assert!(!p.abandons());
    p
}

#[test]
fn an_exact_frame_still_closer_than_the_shown_one_is_finished() {
    let mut p = waiting_for_exact();
    p.drag(210, 43_000);
    assert!(!p.abandons());
    assert_eq!(p.finished(300, got(44_000)), show(43_000, 44_000));
}

#[test]
fn an_exact_frame_no_closer_than_the_shown_one_is_given_up() {
    let mut p = waiting_for_exact();
    p.drag(210, 41_000);
    assert!(p.abandons());
    p.finished(220, Outcome::Cancelled);
    assert!(!p.abandons());
    assert_eq!(
        p.next_job(400).map(|job| job.request),
        Some(GrabRequest::Exact { ms: 41_000 })
    );
}

#[test]
fn needing_another_keyframe_or_lifting_gives_the_exact_frame_up() {
    let mut p = waiting_for_exact();
    p.drag(210, 90_000);
    assert!(p.abandons());
    let mut p = waiting_for_exact();
    p.end_drag();
    assert!(p.abandons());
}

#[test]
fn a_slow_exact_frame_teaches_the_planner_to_stop_asking() {
    let mut p = waiting_for_exact();
    // Four seconds of film, not done after two.
    p.finished(2_200, Outcome::TimedOut);
    assert!(p.exact_affordable(42_000));
    assert!(!p.exact_affordable(44_000));
    p.drag(3_000, 44_500);
    assert_eq!(p.next_job(5_000), None);
    assert_eq!(p.wake_at(5_000), None);
    // A shorter walk is still tried, and a quick one restores the trust.
    p.drag(6_000, 42_000);
    assert!(p.next_job(6_200).is_some());
    p.finished(6_400, got(42_000));
    assert!(p.exact_affordable(49_000));
}

#[test]
fn a_network_file_fetches_ahead_from_20_seconds_down_to_15() {
    let mut p = indexed(false, true, 1_000);
    let mut now = 0;
    for (ahead, expected) in [
        (5_000, false),
        (19_999, false),
        (20_000, true),
        (15_000, true),
        (14_999, false),
        (19_999, false),
    ] {
        p.set_playback(buffered(ahead));
        now += 10_000;
        let job = p.next_job(now);
        assert_eq!(job.is_some(), expected, "buffered {ahead}");
        if job.is_some() {
            p.finished(now, got(job.map_or(0, |job| job.request.ms())));
        }
    }
    p.set_playback(Playback {
        position_ms: 0,
        buffered_ahead_ms: Some(1_000),
        buffered_to_end: true,
    });
    assert!(p.next_job(2_000_000).is_some());
}

#[test]
fn a_local_file_fetches_ahead_whatever_is_buffered() {
    let mut p = indexed(true, true, 1_000);
    assert!(p.next_job(0).is_some());
}

#[test]
fn fetching_ahead_starts_around_the_position_then_halves_the_film() {
    let mut p = indexed(true, true, 1_000);
    p.set_playback(Playback {
        position_ms: 1_000_000,
        ..Playback::default()
    });
    let order: Vec<u64> = drain(&mut p, 0).iter().map(|j| j.request.ms()).collect();
    assert_eq!(
        order[..5],
        [1_000_000, 1_010_000, 990_000, 1_020_000, 980_000]
    );
    // Two minutes each way: 25 pictures, then the start, the middle and so on;
    // the first quarter, 900 s, is already among them.
    assert_eq!(order[24], 880_000);
    assert_eq!(order[25..29], [0, 1_800_000, 2_700_000, 450_000]);
}

#[test]
fn a_long_film_stops_at_200_pictures() {
    let mut p = indexed(true, true, 1_000);
    let jobs = drain(&mut p, 0);
    // 30 seconds apart in an hour is 128 points of the halving order.
    assert!(jobs.len() > 128 && jobs.len() <= 200, "{}", jobs.len());
    let mut p = Planner::new(PlannerConfig {
        duration_ms: 4 * HOUR,
        local: true,
        content_bytes: 1,
        fetch_ahead: true,
    });
    assert_eq!(drain(&mut p, 0).len(), 200);
    assert_eq!(p.picture_count(), 200);
}

#[test]
fn pictures_fetched_ahead_end_up_30_seconds_apart() {
    let mut p = indexed(true, true, 1_000);
    let mut times: Vec<u64> = drain(&mut p, 0).iter().map(|j| j.request.ms()).collect();
    times.sort_unstable();
    let widest = times.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
    assert!(widest <= 30_000, "{widest}");
}

#[test]
fn fetching_ahead_lands_on_keyframes_and_skips_what_is_kept() {
    let mut p = indexed(true, true, 45_000);
    p.add_picture(0, 0);
    let jobs = drain(&mut p, 0);
    assert!(jobs.iter().all(|j| j.request.ms() % 45_000 == 0));
    assert_eq!(jobs.len(), 79);
    assert!(jobs.iter().all(|j| j.request.ms() != 0));
}

#[test]
fn a_network_fetch_takes_half_of_what_the_film_leaves() {
    let mut p = indexed(false, true, 1_000);
    p.set_playback(buffered(30_000));
    let job = p.next_job(1_000).expect("job");
    // 3 MB/s line, 1 MB/s film: 1 MB/s for this, so 500 kB takes 500 ms.
    p.finished(
        1_100,
        Outcome::Got {
            time_ms: job.request.ms(),
            bytes: 500_000,
            line_speed: Some(3_000_000),
        },
    );
    assert_eq!(p.next_job(1_499), None);
    assert_eq!(p.wake_at(1_499), Some(1_500));
    assert!(p.next_job(1_500).is_some());
}

#[test]
fn a_line_with_little_to_spare_gets_32_pictures_two_seconds_apart() {
    let mut p = indexed(false, true, 1_000);
    p.set_playback(buffered(30_000));
    let slow = |time_ms| Outcome::Got {
        time_ms,
        bytes: 100_000,
        // 20% over the film's own rate.
        line_speed: Some(1_200_000),
    };
    let mut now = 0;
    let mut started = Vec::new();
    // The first fetch happens before the line has been measured.
    loop {
        match p.next_job(now) {
            Some(job) => {
                started.push(now);
                p.finished(now, slow(job.request.ms()));
            }
            None => match p.wake_at(now) {
                Some(at) => now = at,
                None => break,
            },
        }
    }
    assert_eq!(started.len(), 32);
    assert!(started.windows(2).all(|w| w[1] - w[0] >= 2_000));
}

#[test]
fn switching_fetch_ahead_off_leaves_the_finger_alone() {
    let mut p = indexed(true, true, 10_000);
    p.set_fetch_ahead(false);
    assert_eq!(p.next_job(0), None);
    p.drag(0, 100_000);
    assert_eq!(keyframe(p.next_job(0)), 100_000);
}

#[test]
fn nothing_is_fetched_ahead_while_the_finger_waits() {
    let mut p = indexed(true, true, 10_000);
    p.drag(0, 100_000);
    assert_eq!(p.next_job(0).map(|j| j.kind), Some(JobKind::Drag));
    p.finished(1, Outcome::Failed);
    assert_eq!(p.next_job(2), None);
    p.drag(3, 200_000);
    p.next_job(3);
    p.finished(4, got(200_000));
    assert_eq!(p.next_job(4).map(|j| j.kind), Some(JobKind::Ahead));
}

#[test]
fn a_failed_frame_is_tried_three_times() {
    let mut p = indexed(false, false, 10_000);
    p.drag(0, 100_000);
    let mut now = 0;
    for _ in 0..3 {
        assert_eq!(keyframe(p.next_job(now)), 100_000);
        p.finished(now, Outcome::Failed);
        assert_eq!(p.next_job(now + 999), None);
        now += 1_000;
    }
    assert_eq!(p.next_job(now), None);
    assert_eq!(p.wake_at(now), None);
    // Coming back to it later tries again.
    p.drag(now, 200_000);
    p.drag(now, 100_000);
    assert_eq!(keyframe(p.next_job(now)), 100_000);
}

#[test]
fn fetching_ahead_rests_after_failures() {
    let mut p = indexed(true, true, 1_000);
    for _ in 0..3 {
        p.next_job(0).expect("job");
        p.finished(0, Outcome::Failed);
    }
    assert_eq!(p.next_job(29_999), None);
    assert_eq!(p.wake_at(29_999), Some(30_000));
    assert!(p.next_job(30_000).is_some());
}

#[test]
fn a_cancelled_frame_is_asked_for_again() {
    let mut p = indexed(false, false, 10_000);
    p.drag(0, 100_000);
    p.next_job(0);
    p.finished(1, Outcome::Cancelled);
    assert_eq!(keyframe(p.next_job(1)), 100_000);
}

#[test]
fn a_frame_from_after_its_request_is_not_asked_for_again() {
    let mut p = planner(false, false);
    p.drag(0, 100_000);
    p.next_job(0);
    p.finished(1, got(130_000));
    assert_eq!(p.next_job(10_000), None);
    assert_eq!(p.wake_at(10_000), None);
}

#[test]
fn the_decoder_waits_for_10_seconds_of_buffer_unless_dragged() {
    let mut p = planner(false, true);
    assert!(!p.may_open());
    p.set_playback(buffered(9_999));
    assert!(!p.may_open());
    p.drag(0, 1);
    assert!(p.may_open());
    p.end_drag();
    p.set_playback(buffered(10_000));
    assert!(p.may_open());
    assert!(planner(true, true).may_open());
}

#[test]
fn a_new_drag_starts_from_nothing_shown() {
    let mut p = indexed(false, false, 10_000);
    p.add_picture(0, 0);
    p.add_picture(100_000, 100_000);
    assert_eq!(p.drag(0, 1_000), show(1_000, 0));
    p.end_drag();
    assert_eq!(p.drag(1, 99_000), show(99_000, 100_000));
}

/// xorshift64*: enough to mix up the order of events.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % limit
    }
}

/// A file and the planner looking at it.
struct World {
    planner: Planner,
    duration: u64,
    /// The keyframes the file really has.
    keyframes: Vec<u64>,
    local: bool,
    finger: Option<u64>,
    shown: Option<u64>,
    busy: Option<Job>,
    /// Every picture that has been obtained.
    pictures: Vec<u64>,
    ahead: u64,
    deep: bool,
    now: u64,
}

impl World {
    fn new(random: &mut Random) -> Self {
        let duration = 60_000 + random.below(2 * HOUR);
        let local = random.below(2) == 0;
        let mut keyframes = vec![0];
        let gap = 500 + random.below(20_000);
        while keyframes[keyframes.len() - 1] + gap < duration {
            keyframes.push(keyframes[keyframes.len() - 1] + 1 + random.below(2 * gap));
        }
        keyframes.retain(|&at| at <= duration);
        let mut planner = Planner::new(PlannerConfig {
            duration_ms: duration,
            local,
            content_bytes: duration * 500,
            fetch_ahead: random.below(4) != 0,
        });
        if random.below(2) == 0 {
            planner.set_keyframes(keyframes.clone());
        }
        Self {
            planner,
            duration,
            keyframes,
            local,
            finger: None,
            shown: None,
            busy: None,
            pictures: Vec::new(),
            ahead: 0,
            deep: false,
            now: 0,
        }
    }

    fn saw(&mut self, show: Option<Show>) {
        let Some(show) = show else { return };
        let target = self.finger.expect("shown without a finger");
        assert_eq!(show.for_ms, target);
        assert!(self.pictures.contains(&show.time_ms), "unknown picture");
        if let Some(before) = self.shown {
            assert!(
                show.time_ms.abs_diff(target) < before.abs_diff(target),
                "moved away: {before} to {} for {target}",
                show.time_ms
            );
        }
        self.shown = Some(show.time_ms);
    }

    fn drag(&mut self, ms: u64) {
        if self.finger.is_none() {
            self.shown = None;
        }
        self.finger = Some(ms);
        let show = self.planner.drag(self.now, ms);
        self.saw(show);
    }

    fn start(&mut self) {
        let job = self.planner.next_job(self.now);
        if let Some(job) = job {
            assert_eq!(self.busy, None, "two frames at once");
            if job.kind == JobKind::Ahead && !self.local {
                assert!(self.deep, "fetched ahead with {} ms buffered", self.ahead);
            }
            self.busy = Some(job);
        }
    }

    fn finish(&mut self, success: u64) {
        let Some(job) = self.busy.take() else { return };
        let outcome = match success {
            0 => Outcome::Failed,
            1 if job.kind == JobKind::Exact => Outcome::TimedOut,
            1 => Outcome::Cancelled,
            _ => {
                let time = match job.request {
                    GrabRequest::Exact { ms } => ms,
                    GrabRequest::Keyframe { ms } => self.keyframe_before(ms),
                };
                self.pictures.push(time);
                got(time)
            }
        };
        let show = self.planner.finished(self.now, outcome);
        self.saw(show);
    }

    fn keyframe_before(&self, ms: u64) -> u64 {
        self.keyframes[self.keyframes.partition_point(|&at| at <= ms) - 1]
    }

    fn step(&mut self, random: &mut Random) {
        if self.planner.abandons() && random.below(2) == 0 {
            self.busy = None;
            let show = self.planner.finished(self.now, Outcome::Cancelled);
            self.saw(show);
        }
        match random.below(10) {
            0..=2 => {
                let ms = match self.finger {
                    Some(at) if random.below(2) == 0 => {
                        (at + random.below(4_000)).saturating_sub(2_000)
                    }
                    _ => random.below(self.duration),
                };
                self.drag(ms.min(self.duration));
            }
            3 => {
                self.finger = None;
                self.shown = None;
                self.planner.end_drag();
            }
            4 | 5 => self.now += random.below(3_000),
            6 => {
                self.ahead = random.below(40_000);
                self.deep = self.ahead >= 20_000 || (self.deep && self.ahead >= 15_000);
                self.planner.set_playback(Playback {
                    position_ms: random.below(self.duration),
                    buffered_ahead_ms: Some(self.ahead),
                    buffered_to_end: false,
                });
            }
            7 | 8 => self.start(),
            _ => self.finish(random.below(5)),
        }
    }

    /// The finger rests at `target`, and everything asked for arrives.
    fn rest(&mut self, target: u64) {
        self.finish(2);
        self.drag(target);
        for _ in 0..3_000 {
            self.start();
            if self.busy.is_some() {
                self.finish(2);
            } else if let Some(at) = self.planner.wake_at(self.now) {
                assert!(at > self.now, "woken for nothing");
                self.now = at;
            } else {
                return;
            }
        }
        panic!("never came to rest");
    }
}

#[test]
fn any_order_of_events_keeps_the_rules() {
    for seed in 1..=600u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut world = World::new(&mut random);
        for _ in 0..300 {
            if random.below(200) == 0 {
                world = World::new(&mut random);
            }
            world.step(&mut random);
        }
        // A target the finger has not been resting on, so no tries are spent.
        world.finger = None;
        world.shown = None;
        world.planner.end_drag();
        let target = random.below(world.duration);
        world.rest(target);
        let shown = world.shown.expect("nothing shown at rest");
        let best = world
            .pictures
            .iter()
            .map(|at| at.abs_diff(target))
            .min()
            .unwrap_or(0);
        // Pictures kept by the planner: the last one stored per time.
        assert_eq!(shown.abs_diff(target), best, "seed {seed}");
        // No farther than what a keyframe request for this spot would give.
        let obtainable = world.keyframe_before(target).abs_diff(target);
        assert!(
            shown.abs_diff(target) <= obtainable.max(1_000),
            "seed {seed}: {shown} for {target}"
        );
        assert!(
            shown.abs_diff(target) <= 50 || !world.planner.exact_affordable(target),
            "seed {seed}: not exact, {shown} for {target}"
        );
    }
}

//! Random user commands.

use super::super::*;
use super::sources::{facts, Rng, ALL_SOURCES, WORKING_SOURCES};
use super::world::{item, Check, World};
use crate::session::StartAt;
use velox_player::{QueueMode, SeekMode, SleepTimer};

impl World {
    fn items(&mut self, rng: &mut Rng, count: u64) -> Vec<CoreItem<u32>> {
        let sources = if self.faults {
            ALL_SOURCES
        } else {
            WORKING_SOURCES
        };
        (0..count)
            .map(|_| {
                let key = format!("k{}", self.id());
                let mut item = item(&key, rng.below(sources) as u32);
                item.plays_on_its_own = match rng.below(5) {
                    0 => crate::PlaysOnItsOwn::WhenRepeatingOrShuffling,
                    1 => crate::PlaysOnItsOwn::Never,
                    _ => crate::PlaysOnItsOwn::Always,
                };
                item
            })
            .collect()
    }

    fn request(&mut self) -> RequestId {
        let request = RequestId(self.id());
        self.requests.insert(request, None);
        request
    }

    pub fn user(&mut self, value: u32) -> Check {
        let mut rng = Rng::new(u64::from(value));
        let start_at = match rng.below(4) {
            0 => StartAt::Position(rng.below(100_000)),
            1 => StartAt::Resume,
            _ => StartAt::Beginning,
        };
        let paused = rng.below(4) == 0;
        let keys = self.oracle.queue.clone();
        let some_key = |rng: &mut Rng| match keys.len() {
            0 => "missing".to_string(),
            len => keys[rng.below(len as u64) as usize].0.clone(),
        };
        let command = match rng.below(54) {
            0 => {
                let source = self.items(&mut rng, 1).remove(0).source;
                Command::Open(OpenSpec {
                    source,
                    target: match rng.below(6) {
                        0 => OpenTarget::Url("not an address".into()),
                        1 => OpenTarget::Descriptor {
                            regular_file: false,
                        },
                        2 => OpenTarget::LocalPath("relative.mkv".into()),
                        _ => OpenTarget::Resolver,
                    },
                    title: None,
                    file_id: facts(source).0.file_id,
                    start_at,
                    paused,
                })
            }
            1..=4 => {
                let count = 1 + rng.below(4);
                let items = self.items(&mut rng, count);
                Command::OpenQueue {
                    start: crate::queue::QueueStart::Index(rng.below(count) as usize),
                    items,
                    start_at,
                    paused,
                }
            }
            5..=7 => {
                let mut items: Vec<_> = keys.iter().map(|(k, s)| item(k, *s)).collect();
                items.retain(|_| rng.below(3) != 0);
                let added = rng.below(3);
                items.extend(self.items(&mut rng, added));
                let count = items.len().max(1) as u64;
                items.rotate_left(rng.below(count) as usize % count as usize);
                Command::ReplaceQueue(items)
            }
            8 => Command::MoveItem {
                key: some_key(&mut rng),
                to: rng.below(5) as usize,
            },
            9 => Command::SetQueueMode(
                [
                    QueueMode::Sequential,
                    QueueMode::RepeatOne,
                    QueueMode::RepeatAll,
                    QueueMode::Shuffle,
                ][rng.below(4) as usize],
            ),
            10 => Command::SetAfterPlayback(
                [
                    AfterPlayback::Next,
                    AfterPlayback::Next,
                    AfterPlayback::Pause,
                    AfterPlayback::Close,
                ][rng.below(4) as usize],
            ),
            11 | 12 => Command::Next,
            13 => Command::Previous,
            14 => Command::Jump(some_key(&mut rng)),
            15..=17 => Command::Play,
            18 | 19 => Command::Pause,
            20 => Command::TogglePlayPause,
            21 => Command::Stop,
            22 => Command::Retry,
            23..=25 => Command::SeekTo {
                position_ms: rng.below(210_000),
                mode: SeekMode::Exact,
            },
            26 => Command::SeekBy {
                delta_ms: rng.below(60_000) as i64 - 30_000,
                mode: SeekMode::Fast,
            },
            27 => Command::SetSpeed(0.5 + rng.below(4) as f64 / 2.0),
            28 => Command::SetVolume(rng.below(131) as f64),
            29 => Command::SetMuted(rng.below(2) == 0),
            30 => Command::SetVideoEnabled(rng.below(2) == 0),
            31 => Command::SelectSubtitle((rng.below(3) > 0).then_some(1 + rng.below(3) as i64)),
            32 => Command::SelectAudio(1 + rng.below(2) as i64),
            33 => Command::AddSubtitle {
                request: self.request(),
                source: SubtitleSourceId(1),
                name: Some("Example.ja.srt".into()),
                title: None,
                lang: None,
                select: rng.below(2) == 0,
            },
            34 => {
                let skipped = self.core.skipped_subtitles().first();
                let path = skipped.map_or("none".into(), |skipped| skipped.path.clone());
                Command::DownloadCompanion {
                    request: self.request(),
                    path,
                }
            }
            35 | 36 => Command::SetSleepTimer(
                [
                    SleepTimer::Off,
                    SleepTimer::EndOfItem,
                    SleepTimer::Minutes(0),
                    SleepTimer::Minutes(1),
                ][rng.below(4) as usize],
            ),
            37 => Command::Foreground,
            38 => Command::Background,
            39 => Command::NetworkChanged,
            40 => Command::Flush(self.request()),
            41 => Command::SetAudioDelay(rng.below(5) as i64 * 100),
            42 => Command::ReloadAudioOutput,
            43 => {
                let skipped = self.core.skipped_subtitles().first();
                let path = skipped.map_or("none".into(), |skipped| skipped.path.clone());
                Command::CancelCompanionDownload { path }
            }
            44 => Command::Retry,
            45 => Command::SelectSecondarySubtitle(Some(1 + rng.below(3) as i64)),
            _ => Command::Adjust(random_adjust(&mut rng)),
        };
        self.command(command)
    }
}

fn random_adjust(rng: &mut Rng) -> AdjustCommand {
    let mut picture = velox_player::PictureSettings::default();
    let mut sound = velox_player::SoundSettings::default();
    let mut style = velox_player::SubtitleStyle::default();
    let backward = rng.below(2) == 0;
    match rng.below(8) {
        0 => {
            picture.brightness = rng.below(3) as i32 * 10;
            picture.hardware_decoding = rng.below(3) != 0;
            AdjustCommand::Picture(picture)
        }
        1 => {
            sound.boost_percent = 100 + rng.below(3) as u32 * 50;
            sound.night_mode = rng.below(4) == 0;
            AdjustCommand::Sound(sound)
        }
        2 => {
            style.size_percent = 100 + rng.below(3) as u32 * 20;
            AdjustCommand::SubtitleStyle(style)
        }
        3 => AdjustCommand::StepFrame { backward },
        4 => AdjustCommand::StepSubtitle { backward },
        5 => AdjustCommand::SetLoopStart(rng.below(8) * 5_000),
        6 => AdjustCommand::SetLoopEnd(rng.below(9) * 5_000),
        _ => AdjustCommand::ClearLoop,
    }
}

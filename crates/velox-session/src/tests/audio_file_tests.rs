//! Audio files added beside the video.

use super::support::*;
use super::*;

fn open(env: &TestEnv, name: &str) -> i64 {
    let video = env.dir.path().join(name);
    fs::write(&video, b"v").unwrap();
    open_local_path_ready(env, &video, open_request_id(90))
}

fn audio_file(env: &TestEnv, name: &str) -> PathBuf {
    let path = env.dir.path().join(name);
    fs::write(&path, b"a").unwrap();
    path
}

fn audio_adds(env: &TestEnv) -> Vec<Vec<String>> {
    env.bridge
        .commands()
        .into_iter()
        .filter(|args| args.first().is_some_and(|a| a == "audio-add"))
        .collect()
}

fn add(env: &TestEnv, path: &Path) -> Result<(), SessionError> {
    env.session
        .add_audio(SubtitleLocation::LocalPath(path.to_path_buf()), None, None)
}

fn fail_and_retry(env: &TestEnv, entry: i64) {
    let loads = env.bridge.load_count();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session.test_settle();
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(3), || env
        .bridge
        .load_count()
        > loads));
    env.session.test_wait_player_quiet();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
}

#[test]
fn an_added_file_is_selected_and_comes_back_after_a_retry() {
    let env = test_env();
    let entry = open(&env, "a.mkv");
    let dub = audio_file(&env, "commentary.m4a");
    add(&env, &dub).unwrap();
    let command = vec![
        "audio-add".to_string(),
        dub.to_string_lossy().into_owned(),
        "select".into(),
        "commentary".into(),
        String::new(),
    ];
    assert_eq!(audio_adds(&env), vec![command.clone()]);

    fail_and_retry(&env, entry);
    assert!(wait_until(Duration::from_secs(3), || audio_adds(&env)
        .len()
        == 2));
    assert_eq!(audio_adds(&env)[1], command);
}

#[test]
fn a_file_the_player_refuses_is_reported_and_forgotten() {
    let env = test_env();
    let entry = open(&env, "a.mkv");
    let dub = audio_file(&env, "silent.m4a");
    *env.bridge.fail_next_command.lock().unwrap() = Some("audio-add".into());
    let error = add(&env, &dub).unwrap_err().to_string();
    assert!(error.contains("could not add the audio file"), "{error}");

    fail_and_retry(&env, entry);
    assert!(audio_adds(&env).len() <= 1, "{:?}", audio_adds(&env));
}

#[test]
fn an_unreadable_path_is_refused_without_reaching_the_player() {
    let env = test_env();
    open(&env, "a.mkv");
    let missing = env.dir.path().join("missing.m4a");
    assert!(add(&env, &missing).is_err());
    assert!(add(&env, env.dir.path()).is_err());
    assert!(audio_adds(&env).is_empty());
}

#[test]
fn an_added_file_stays_with_its_item() {
    let env = test_env();
    open(&env, "a.mkv");
    add(&env, &audio_file(&env, "one.m4a")).unwrap();
    let next = open(&env, "b.mkv");
    fail_and_retry(&env, next);
    assert_eq!(audio_adds(&env).len(), 1);
}

#[cfg(unix)]
#[test]
fn a_descriptor_is_held_while_its_item_lasts() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let entry = open(&env, "a.mkv");
    let fd = File::open(audio_file(&env, "d.m4a")).unwrap().into_raw_fd();
    env.session
        .add_audio(
            SubtitleLocation::Fd {
                fd,
                filename: Some("d.m4a".into()),
            },
            None,
            Some("en".into()),
        )
        .unwrap();
    let first = audio_adds(&env).pop().unwrap();
    assert!(first[1].starts_with("fd://"), "{first:?}");
    assert_eq!(first[3], "d");
    fail_and_retry(&env, entry);
    assert!(wait_until(Duration::from_secs(3), || audio_adds(&env)
        .len()
        == 2));
    assert_eq!(audio_adds(&env)[1], first);
}

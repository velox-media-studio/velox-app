#[test]
fn a_new_file_takes_the_least_busy_playback_connection() {
    use super::least_busy;
    // In turn while all are equally busy.
    assert_eq!([0, 1, 2].map(|turn| least_busy(&[0, 0], turn)), [0, 1, 0]);
    // Never the one the player reads from, whosever turn it is.
    assert_eq!([0, 1].map(|turn| least_busy(&[1, 0], turn)), [1, 1]);
    assert_eq!([0, 1].map(|turn| least_busy(&[0, 2], turn)), [0, 0]);
}

use super::*;
use std::sync::atomic::AtomicUsize;

#[tokio::test]
async fn verified_reconnects_run_in_parallel_across_slots() {
    let gate = SmbAuthGate::new();
    gate.record_success().await;
    let slot_a = Arc::new(ConnectSlot::<u32>::with_shared(gate.clone()));
    let slot_b = Arc::new(ConnectSlot::<u32>::with_shared(gate));
    let attempts = Arc::new(AtomicUsize::new(0));
    // Each dial waits for the other one, so they only finish if they overlap.
    let both = Arc::new(tokio::sync::Barrier::new(2));
    let mut tasks = Vec::new();
    for slot in [slot_a, slot_b] {
        let attempts = Arc::clone(&attempts);
        let both = Arc::clone(&both);
        tasks.push(tokio::spawn(async move {
            let result = slot
                .connect_or_get(None, false, || async move {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    both.wait().await;
                    Err::<u32, ProtocolError>(ProtocolError::Unreachable("down".into()))
                })
                .await;
            assert!(matches!(result, Err(ProtocolError::Unreachable(_))));
        }));
    }
    tokio::time::timeout(Duration::from_secs(20), async {
        for task in tasks {
            task.await.unwrap();
        }
    })
    .await
    .expect("verified reconnects serialized");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn concurrent_reconnect_dials_only_once() {
    let slot = Arc::new(ConnectSlot::<u32>::new());
    {
        let mut state = slot.state.lock().await;
        state.generation = 1;
        state.live = Some(10);
    }
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let slot = Arc::clone(&slot);
        let attempts = Arc::clone(&attempts);
        tasks.push(tokio::spawn(async move {
            let (generation, live) = slot
                .connect_or_get(Some(1), false, || async move {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Ok::<u32, ProtocolError>(42)
                })
                .await
                .unwrap();
            (generation, live)
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap(), (2, 42));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stale_generation_returns_existing_connection() {
    let slot = ConnectSlot::<u32>::new();
    {
        let mut state = slot.state.lock().await;
        state.generation = 3;
        state.live = Some(7);
    }
    let attempts = AtomicUsize::new(0);
    let (generation, live) = slot
        .connect_or_get(Some(1), false, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok::<u32, ProtocolError>(99)
        })
        .await
        .unwrap();
    assert_eq!((generation, live), (3, 7));
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn initial_concurrent_connect_dials_only_once() {
    let slot = Arc::new(ConnectSlot::<u32>::new());
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let slot = Arc::clone(&slot);
        let attempts = Arc::clone(&attempts);
        tasks.push(tokio::spawn(async move {
            slot.connect_or_get(None, false, || async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(10)).await;
                Ok::<u32, ProtocolError>(5)
            })
            .await
            .unwrap()
        }));
    }
    for task in tasks {
        assert_eq!(task.await.unwrap(), (1, 5));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn shared_auth_gate_serializes_slots_and_dials_once() {
    let gate = SmbAuthGate::new();
    let slot_a = Arc::new(ConnectSlot::<u32>::with_shared(gate.clone()));
    let slot_b = Arc::new(ConnectSlot::<u32>::with_shared(gate));
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for slot in [Arc::clone(&slot_a), Arc::clone(&slot_b)] {
        for _ in 0..4 {
            let slot = Arc::clone(&slot);
            let attempts = Arc::clone(&attempts);
            tasks.push(tokio::spawn(async move {
                slot.connect_or_get(None, false, || async move {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Err::<u32, ProtocolError>(ProtocolError::Unauthorized)
                })
                .await
            }));
        }
    }
    for task in tasks {
        let result = task.await.unwrap();
        assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    // A later caller on the other slot is still blocked by the shared gate.
    let result = slot_b
        .connect_or_get(None, false, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok::<u32, ProtocolError>(1)
        })
        .await;
    assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_auth_failure_only_dials_once() {
    let slot = Arc::new(ConnectSlot::<u32>::new());
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let slot = Arc::clone(&slot);
        let attempts = Arc::clone(&attempts);
        tasks.push(tokio::spawn(async move {
            slot.connect_or_get(None, false, || async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(10)).await;
                Err::<u32, ProtocolError>(ProtocolError::Unauthorized)
            })
            .await
        }));
    }
    for task in tasks {
        let result = task.await.unwrap();
        assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_unreachable_failure_only_dials_once() {
    let slot = Arc::new(ConnectSlot::<u32>::new());
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let slot = Arc::clone(&slot);
        let attempts = Arc::clone(&attempts);
        tasks.push(tokio::spawn(async move {
            slot.connect_or_get(None, false, || async move {
                attempts.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(10)).await;
                Err::<u32, ProtocolError>(ProtocolError::Unreachable("down".into()))
            })
            .await
        }));
    }
    for task in tasks {
        let result = task.await.unwrap();
        assert!(matches!(result, Err(ProtocolError::Unreachable(_))));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn auth_failure_is_remembered_but_force_retry_dials_again() {
    let slot = ConnectSlot::<u32>::new();
    let attempts = AtomicUsize::new(0);
    for _ in 0..2 {
        let result = slot
            .connect_or_get(None, false, || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err::<u32, ProtocolError>(ProtocolError::Unauthorized)
            })
            .await;
        assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    let result = slot
        .connect_or_get(None, true, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Err::<u32, ProtocolError>(ProtocolError::Unauthorized)
        })
        .await;
    assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn rejected_credentials_stay_blocked_for_normal_reconnect_and_clear_on_check() {
    let gate = SmbAuthGate::new();
    let slot = Arc::new(ConnectSlot::<u32>::with_shared(gate.clone()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let first = slot
        .connect_or_get(None, false, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Err::<u32, ProtocolError>(ProtocolError::Unauthorized)
        })
        .await;
    assert!(matches!(first, Err(ProtocolError::Unauthorized)));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    // Normal reconnects (including a new slot sharing the gate) never dial.
    let other = Arc::new(ConnectSlot::<u32>::with_shared(gate.clone()));
    for _ in 0..5 {
        let result = other
            .connect_or_get(None, false, || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Ok::<u32, ProtocolError>(99)
            })
            .await;
        assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    // A forced check dials, and only its success clears the memory.
    let checked = slot
        .connect_or_get(None, true, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Err::<u32, ProtocolError>(ProtocolError::Unauthorized)
        })
        .await;
    assert!(matches!(checked, Err(ProtocolError::Unauthorized)));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    let checked = slot
        .connect_or_get(None, true, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok::<u32, ProtocolError>(7)
        })
        .await
        .unwrap();
    assert_eq!(checked.1, 7);
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    let after = other
        .connect_or_get(None, false, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok::<u32, ProtocolError>(8)
        })
        .await
        .unwrap();
    assert_eq!(after.1, 8);
    assert_eq!(attempts.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn reconnect_after_disconnect_while_rejected_returns_unauthorized_without_dialing() {
    let gate = SmbAuthGate::new();
    gate.record_failure(&ProtocolError::Unauthorized).await;
    let slot = Arc::new(ConnectSlot::<u32>::with_shared(gate));
    {
        let mut state = slot.state.lock().await;
        state.generation = 1;
        state.live = Some(10);
    }
    let attempts = Arc::new(AtomicUsize::new(0));
    let result = slot
        .connect_or_get(Some(1), false, || async {
            attempts.fetch_add(1, Ordering::SeqCst);
            Ok::<u32, ProtocolError>(5)
        })
        .await;
    assert!(matches!(result, Err(ProtocolError::Unauthorized)));
    assert_eq!(attempts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unverified_gate_serializes_connect_attempts() {
    let gate = SmbAuthGate::new();
    let first = gate
        .serialization_guard()
        .await
        .expect("unverified gate must serialize");
    let second_gate = gate.clone();
    let second = tokio::spawn(async move { second_gate.serialization_guard().await.is_some() });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        !second.is_finished(),
        "second connect did not wait for lock"
    );
    drop(first);
    assert!(second.await.unwrap());
}

#[tokio::test]
async fn unreachable_failure_is_not_cached_for_new_callers() {
    let slot = ConnectSlot::<u32>::new();
    let attempts = AtomicUsize::new(0);
    for _ in 0..2 {
        let result = slot
            .connect_or_get(None, false, || async {
                attempts.fetch_add(1, Ordering::SeqCst);
                Err::<u32, ProtocolError>(ProtocolError::Unreachable("down".into()))
            })
            .await;
        assert!(matches!(result, Err(ProtocolError::Unreachable(_))));
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

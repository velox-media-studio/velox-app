//! The thread that writes track choices and delays, in the order they were
//! made, so that no player thread waits for the store.

use crate::core::types::TrackWrite;
use crate::session::TrackMemory;
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

enum Message {
    Write(Arc<dyn TrackMemory>, TrackWrite),
    Reached(SyncSender<()>),
}

pub(crate) struct TrackWriter {
    tx: Mutex<Option<Sender<Message>>>,
}

fn run(rx: Receiver<Message>) {
    for message in rx {
        match message {
            Message::Write(memory, write) => {
                if let Err(error) = memory.write(write) {
                    tracing::warn!(%error, "track choice was not saved");
                }
            }
            Message::Reached(reached) => {
                let _ = reached.send(());
            }
        }
    }
}

impl TrackWriter {
    pub(crate) fn spawn() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = thread::Builder::new()
            .name("velox-tracks".into())
            .spawn(move || run(rx));
        Self {
            tx: Mutex::new(spawned.is_ok().then_some(tx)),
        }
    }

    fn send(&self, message: Message) {
        let tx = self
            .tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(tx) = tx.as_ref() {
            let _ = tx.send(message);
        }
    }

    pub(crate) fn submit(&self, memory: Arc<dyn TrackMemory>, write: TrackWrite) {
        self.send(Message::Write(memory, write));
    }

    /// Waits, at most `timeout`, until what was submitted so far is written.
    pub(crate) fn flush(&self, timeout: Duration) {
        let (reached, wait) = std::sync::mpsc::sync_channel(1);
        self.send(Message::Reached(reached));
        let _ = wait.recv_timeout(timeout);
    }

    /// Gives what is left a moment, then takes no more.
    pub(crate) fn shutdown(&self, timeout: Duration) {
        self.flush(timeout);
        let mut tx = self
            .tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tx.take();
    }
}

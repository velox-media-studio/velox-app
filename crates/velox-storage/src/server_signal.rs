//! Tells the progress sync that a server file's playback state changed here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Connection;

use crate::{StorageError, VeloxDatabase};

type Hook = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub(crate) struct ServerSignal {
    marked: Arc<AtomicBool>,
    hook: Mutex<Option<Hook>>,
}

impl ServerSignal {
    /// Only the triggers and the server's own writes touch the table, and the
    /// latter clear the mark again.
    pub(crate) fn watch(&self, conn: &mut Connection) -> Result<(), StorageError> {
        let marked = Arc::clone(&self.marked);
        conn.update_hook(Some(move |_, _: &str, table: &str, _| {
            if table == "server_play_states" {
                marked.store(true, Ordering::Relaxed);
            }
        }))?;
        Ok(())
    }

    /// Forgets the writes made so far: they came from the server.
    pub(crate) fn clear(&self) {
        self.marked.store(false, Ordering::Relaxed);
    }

    pub(crate) fn after_write(&self) -> Option<Hook> {
        if !self.marked.swap(false, Ordering::Relaxed) {
            return None;
        }
        self.hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl VeloxDatabase {
    /// `hook` runs after a write that may have changed what has to be sent to a
    /// media server, on the writing thread and without the connection. It must
    /// not block.
    pub fn set_server_progress_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self
            .server_signal
            .hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hook;
    }
}

//! Explicit cancellation and lazy streaming cursors on the core runtime.

use std::future::Future;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_protocol::source::BoxFuture;
use velox_sources::{FolderCursor, FolderSnapshot, FolderSummarizer, FolderSummary, SourceError};

use crate::error::CoreSourceError;
use crate::VeloxCore;

/// Runs `work` on the core runtime, returning `Cancelled` as soon as `cancel`
/// fires. The work itself is dropped then.
pub async fn cancellable<T: Send + 'static>(
    core: &VeloxCore,
    cancel: Option<CancellationToken>,
    work: impl Future<Output = Result<T, CoreSourceError>> + Send + 'static,
) -> Result<T, CoreSourceError> {
    let token = cancel.unwrap_or_default();
    core.run(async move {
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(CoreSourceError::Cancelled),
            result = work => result,
        }
    })
    .await
}

trait Stream: Send + 'static {
    type Item: Send + 'static;
    fn next_item(&mut self) -> BoxFuture<'_, Option<Result<Self::Item, SourceError>>>;
}

impl Stream for FolderCursor {
    type Item = FolderSnapshot;
    fn next_item(&mut self) -> BoxFuture<'_, Option<Result<Self::Item, SourceError>>> {
        Box::pin(self.next())
    }
}

impl Stream for FolderSummarizer {
    type Item = FolderSummary;
    fn next_item(&mut self) -> BoxFuture<'_, Option<Result<Self::Item, SourceError>>> {
        Box::pin(self.next())
    }
}

enum State<S> {
    Pending(BoxFuture<'static, Result<S, SourceError>>),
    Open(S),
    Done,
}

struct Lazy<S> {
    core: Arc<VeloxCore>,
    state: Arc<tokio::sync::Mutex<State<S>>>,
    cancel: CancellationToken,
}

impl<S: Stream> Lazy<S> {
    fn new(
        core: Arc<VeloxCore>,
        open: impl Future<Output = Result<S, SourceError>> + Send + 'static,
    ) -> Self {
        Self {
            core,
            state: Arc::new(tokio::sync::Mutex::new(State::Pending(Box::pin(open)))),
            cancel: CancellationToken::new(),
        }
    }

    async fn next(&self) -> Result<Option<S::Item>, CoreSourceError> {
        let state = Arc::clone(&self.state);
        let cancel = self.cancel.clone();
        self.core
            .run(async move {
                let mut state = state.lock().await;
                let item = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => None,
                    item = advance(&mut state) => item,
                };
                if cancel.is_cancelled() {
                    *state = State::Done;
                    return Ok(None);
                }
                item.transpose().map_err(CoreSourceError::from)
            })
            .await
    }

    fn cancel(&self) {
        self.cancel.cancel();
        // With no `next` in flight, drop the listing now.
        if let Ok(mut state) = self.state.try_lock() {
            *state = State::Done;
        }
    }
}

impl<S> Drop for Lazy<S> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Leaves `Done` behind while running, so an interrupted or failed step ends
/// the stream.
async fn advance<S: Stream>(state: &mut State<S>) -> Option<Result<S::Item, SourceError>> {
    let mut stream = match std::mem::replace(state, State::Done) {
        State::Pending(open) => match open.await {
            Ok(stream) => stream,
            Err(error) => return Some(Err(error)),
        },
        State::Open(stream) => stream,
        State::Done => return None,
    };
    let item = stream.next_item().await;
    if matches!(item, Some(Ok(_))) {
        *state = State::Open(stream);
    }
    item
}

/// A folder listing that arrives in steps.
pub struct CoreFolderCursor {
    inner: Lazy<FolderCursor>,
}

impl CoreFolderCursor {
    pub(crate) fn new(
        core: Arc<VeloxCore>,
        open: impl Future<Output = Result<FolderCursor, SourceError>> + Send + 'static,
    ) -> Self {
        Self {
            inner: Lazy::new(core, open),
        }
    }

    /// The next snapshot, or `None` when done or cancelled.
    pub async fn next(&self) -> Result<Option<FolderSnapshot>, CoreSourceError> {
        self.inner.next().await
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

/// Folder captions, one per requested path, in order.
pub struct CoreSummaryCursor {
    inner: Lazy<FolderSummarizer>,
}

impl CoreSummaryCursor {
    pub(crate) fn new(
        core: Arc<VeloxCore>,
        open: impl Future<Output = Result<FolderSummarizer, SourceError>> + Send + 'static,
    ) -> Self {
        Self {
            inner: Lazy::new(core, open),
        }
    }

    /// The next folder's counts, or `None` when done or cancelled.
    pub async fn next(&self) -> Result<Option<FolderSummary>, CoreSourceError> {
        self.inner.next().await
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

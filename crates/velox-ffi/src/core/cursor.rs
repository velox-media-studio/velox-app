//! Explicit cancellation and the streaming cursors.
//!
//! Cancelling a Swift `Task` does not stop Rust work, so everything that can
//! take long has its own `cancel`.

use std::future::Future;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_protocol::source::BoxFuture;
use velox_sources::{FolderCursor, FolderSummarizer, SourceError};

use super::errors::FfiSourceError;
use super::types::{FfiFolderSnapshot, FfiFolderSummary};
use super::CoreShared;

/// Cancels one operation. Create it, pass it in, and call `cancel` from any
/// thread.
#[derive(Default, uniffi::Object)]
pub struct FfiCancel {
    pub(crate) token: CancellationToken,
}

#[uniffi::export]
impl FfiCancel {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}

/// Runs `work` on the core runtime, returning `Cancelled` as soon as `cancel`
/// fires. The work itself is dropped then.
pub(crate) async fn cancellable<T: Send + 'static>(
    core: &CoreShared,
    cancel: Option<Arc<FfiCancel>>,
    work: impl Future<Output = Result<T, FfiSourceError>> + Send + 'static,
) -> Result<T, FfiSourceError> {
    let token = cancel
        .map(|cancel| cancel.token.clone())
        .unwrap_or_default();
    core.run(async move {
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(FfiSourceError::Cancelled),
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
    type Item = velox_sources::FolderSnapshot;
    fn next_item(&mut self) -> BoxFuture<'_, Option<Result<Self::Item, SourceError>>> {
        Box::pin(self.next())
    }
}

impl Stream for FolderSummarizer {
    type Item = velox_sources::FolderSummary;
    fn next_item(&mut self) -> BoxFuture<'_, Option<Result<Self::Item, SourceError>>> {
        Box::pin(self.next())
    }
}

enum State<S> {
    /// Not opened yet: opening contacts the source, so it happens on the first
    /// `next`, where it can be cancelled.
    Pending(BoxFuture<'static, Result<S, SourceError>>),
    Open(S),
    Done,
}

struct Lazy<S> {
    core: Arc<CoreShared>,
    state: Arc<tokio::sync::Mutex<State<S>>>,
    cancel: CancellationToken,
}

impl<S: Stream> Lazy<S> {
    fn new(
        core: Arc<CoreShared>,
        open: impl Future<Output = Result<S, SourceError>> + Send + 'static,
    ) -> Self {
        Self {
            core,
            state: Arc::new(tokio::sync::Mutex::new(State::Pending(Box::pin(open)))),
            cancel: CancellationToken::new(),
        }
    }

    async fn next(&self) -> Result<Option<S::Item>, FfiSourceError> {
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
                item.transpose().map_err(FfiSourceError::from)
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
#[derive(uniffi::Object)]
pub struct FfiFolderCursor {
    inner: Lazy<FolderCursor>,
}

impl FfiFolderCursor {
    pub(crate) fn new(
        core: Arc<CoreShared>,
        open: impl Future<Output = Result<FolderCursor, SourceError>> + Send + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Lazy::new(core, open),
        })
    }
}

#[uniffi::export]
impl FfiFolderCursor {
    /// The next complete snapshot, or `None` when there are no more or after
    /// `cancel`. An error ends the listing.
    pub async fn next(&self) -> Result<Option<FfiFolderSnapshot>, FfiSourceError> {
        Ok(self.inner.next().await?.map(Into::into))
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

/// Folder captions, one per requested path, in order.
#[derive(uniffi::Object)]
pub struct FfiSummaryCursor {
    inner: Lazy<FolderSummarizer>,
}

impl FfiSummaryCursor {
    pub(crate) fn new(
        core: Arc<CoreShared>,
        open: impl Future<Output = Result<FolderSummarizer, SourceError>> + Send + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Lazy::new(core, open),
        })
    }
}

#[uniffi::export]
impl FfiSummaryCursor {
    /// The next folder's counts, or `None` when done or cancelled.
    pub async fn next(&self) -> Result<Option<FfiFolderSummary>, FfiSourceError> {
        Ok(self.inner.next().await?.map(Into::into))
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use smb2::client::connection::Connection;
use smb2::{SmbClient, Tree};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use velox_protocol::ProtocolError;

use crate::config::SmbConfig;
use crate::error::{duplicate_protocol_error, map_smb_error, ErrorPhase};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PoolKind {
    Metadata,
    Playback,
}

#[derive(Clone)]
pub(crate) struct LiveHandle {
    pub conn: Connection,
    pub tree: Tree,
    pub max_read: u32,
    pub generation: u64,
}

pub(crate) struct Live {
    pub conn: Connection,
    pub tree: Tree,
    pub max_read: u32,
}

impl Live {
    fn handle(&self, generation: u64) -> LiveHandle {
        LiveHandle {
            conn: self.conn.clone(),
            tree: self.tree.clone(),
            max_read: self.max_read,
            generation,
        }
    }
}

pub(crate) struct CachedFailure {
    epoch: u64,
    error: ProtocolError,
}

pub(crate) struct SlotState<T> {
    pub generation: u64,
    pub live: Option<T>,
    last_failure: Option<CachedFailure>,
}

type AuthFailure = Option<ProtocolError>;

/// Credential rejection state shared by all connection slots and shares of one
/// SMB server/session.
#[derive(Clone)]
pub struct SmbAuthGate {
    inner: Arc<AuthShared>,
}

struct AuthShared {
    failure: Mutex<AuthFailure>,
    verified: AtomicBool,
    connect_lock: Arc<Mutex<()>>,
}

impl SmbAuthGate {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(AuthShared {
                failure: Mutex::new(None),
                verified: AtomicBool::new(false),
                connect_lock: Arc::new(Mutex::new(())),
            }),
        }
    }

    fn shared(&self) -> Arc<AuthShared> {
        Arc::clone(&self.inner)
    }

    pub(crate) async fn blocked(&self) -> Option<ProtocolError> {
        self.inner.blocked_error().await
    }

    pub(crate) async fn record_success(&self) {
        self.inner.record_success().await;
    }

    pub(crate) async fn record_failure(&self, error: &ProtocolError) {
        self.inner.record_failure(error).await;
    }

    pub(crate) async fn serialization_guard(&self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        if self.inner.needs_serialization().await {
            Some(Arc::clone(&self.inner.connect_lock).lock_owned().await)
        } else {
            None
        }
    }
}

impl Default for SmbAuthGate {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthShared {
    async fn blocked_error(&self) -> Option<ProtocolError> {
        self.failure
            .lock()
            .await
            .as_ref()
            .map(duplicate_protocol_error)
    }

    async fn record_success(&self) {
        *self.failure.lock().await = None;
        self.verified.store(true, Ordering::SeqCst);
    }

    async fn record_failure(&self, error: &ProtocolError) {
        if matches!(error, ProtocolError::Unauthorized) {
            *self.failure.lock().await = Some(duplicate_protocol_error(error));
            self.verified.store(false, Ordering::SeqCst);
        }
    }

    async fn needs_serialization(&self) -> bool {
        !self.verified.load(Ordering::SeqCst) || self.failure.lock().await.is_some()
    }
}

/// One connection slot with shared failure results for queued callers and a
/// filesystem/server-wide cooldown for rejected credentials.
pub(crate) struct ConnectSlot<T> {
    epoch: AtomicU64,
    state: Mutex<SlotState<T>>,
    auth: Arc<AuthShared>,
}

impl<T> ConnectSlot<T> {
    #[allow(dead_code)]
    pub(crate) fn new() -> Self {
        Self::with_shared(SmbAuthGate::new())
    }

    fn with_shared(gate: SmbAuthGate) -> Self {
        Self {
            epoch: AtomicU64::new(0),
            state: Mutex::new(SlotState {
                generation: 0,
                live: None,
                last_failure: None,
            }),
            auth: gate.shared(),
        }
    }
}

impl<T: Clone> ConnectSlot<T> {
    /// Returns the live handle, connecting through `connect` when needed.
    ///
    /// Waiters queued behind the same failed attempt get the same error
    /// without dialing again. Unauthorized failures are remembered until a
    /// forced check succeeds (`force_retry` is only used by `check()`).
    pub(crate) async fn connect_or_get<F, Fut>(
        &self,
        failed_generation: Option<u64>,
        force_retry: bool,
        connect: F,
    ) -> Result<(u64, T), ProtocolError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<T, ProtocolError>>,
    {
        let observed_epoch = self.epoch.load(Ordering::SeqCst);
        let mut slot = self.state.lock().await;
        let stale = failed_generation.is_some_and(|generation| generation == slot.generation);
        if !stale {
            if let Some(live) = slot.live.as_ref() {
                return Ok((slot.generation, live.clone()));
            }
        }
        if !force_retry {
            if let Some(failure) = &slot.last_failure {
                if failure.epoch == observed_epoch {
                    return Err(duplicate_protocol_error(&failure.error));
                }
            }
            if let Some(error) = self.auth.blocked_error().await {
                return Err(error);
            }
        }
        if stale {
            slot.live = None;
        }
        let serialize = self.auth.needs_serialization().await;
        let _connect_guard = if serialize {
            Some(Arc::clone(&self.auth.connect_lock).lock_owned().await)
        } else {
            None
        };
        if _connect_guard.is_some() && !force_retry {
            if let Some(error) = self.auth.blocked_error().await {
                return Err(error);
            }
        }
        match connect().await {
            Ok(live) => {
                slot.live = Some(live.clone());
                slot.generation = slot.generation.wrapping_add(1).max(1);
                slot.last_failure = None;
                self.auth.record_success().await;
                self.epoch.fetch_add(1, Ordering::SeqCst);
                Ok((slot.generation, live))
            }
            Err(error) => {
                slot.live = None;
                slot.last_failure = Some(CachedFailure {
                    epoch: observed_epoch,
                    error: duplicate_protocol_error(&error),
                });
                self.auth.record_failure(&error).await;
                self.epoch.fetch_add(1, Ordering::SeqCst);
                Err(error)
            }
        }
    }
}

struct Slot {
    connect: ConnectSlot<Arc<Live>>,
    active: AtomicUsize,
    last_used: StdMutex<Instant>,
}

impl Slot {
    fn new(gate: SmbAuthGate) -> Self {
        Self {
            connect: ConnectSlot::with_shared(gate),
            active: AtomicUsize::new(0),
            last_used: StdMutex::new(Instant::now()),
        }
    }

    fn touch(&self) {
        *lock_std(&self.last_used) = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        lock_std(&self.last_used).elapsed()
    }
}

fn lock_std<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ConnectPurpose {
    Normal,
    Check,
}

pub(crate) struct Acquired {
    pub live: LiveHandle,
    pub lease: SlotLease,
}

pub(crate) struct SlotLease {
    slot: Arc<Slot>,
    config: Arc<SmbConfig>,
}

impl SlotLease {
    pub async fn reconnect(&self, failed_generation: u64) -> Result<LiveHandle, ProtocolError> {
        self.reconnect_with(failed_generation, false, ConnectPurpose::Normal)
            .await
    }

    pub async fn reconnect_check(
        &self,
        failed_generation: u64,
    ) -> Result<LiveHandle, ProtocolError> {
        self.reconnect_with(failed_generation, true, ConnectPurpose::Check)
            .await
    }

    async fn reconnect_with(
        &self,
        failed_generation: u64,
        force_retry: bool,
        purpose: ConnectPurpose,
    ) -> Result<LiveHandle, ProtocolError> {
        let config = Arc::clone(&self.config);
        let (generation, live) = self
            .slot
            .connect
            .connect_or_get(Some(failed_generation), force_retry, || async move {
                connect_live(&config, purpose).await
            })
            .await?;
        self.slot.touch();
        Ok(live.handle(generation))
    }

    /// A new connection beside the current one, which stays in place. The
    /// credentials are the ones the pool already uses, and a rejection closes
    /// the gate like any other.
    pub async fn dial(&self) -> Result<Arc<Live>, ProtocolError> {
        let auth = &self.slot.connect.auth;
        if let Some(error) = auth.blocked_error().await {
            return Err(error);
        }
        let dialed = connect_live(&self.config, ConnectPurpose::Normal).await;
        if let Err(error) = &dialed {
            auth.record_failure(error).await;
        }
        dialed
    }

    /// Makes a dialed connection the slot's one.
    pub async fn adopt(&self, live: &Arc<Live>) -> u64 {
        let mut state = self.slot.connect.state.lock().await;
        state.live = Some(Arc::clone(live));
        state.generation = state.generation.wrapping_add(1).max(1);
        state.last_failure = None;
        self.slot.connect.epoch.fetch_add(1, Ordering::SeqCst);
        self.slot.touch();
        state.generation
    }

    pub async fn invalidate(&self, failed_generation: u64) {
        let mut state = self.slot.connect.state.lock().await;
        if state.generation == failed_generation {
            state.live = None;
        }
    }
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.slot.active.fetch_sub(1, Ordering::SeqCst);
        self.slot.touch();
    }
}

pub(crate) struct Pool {
    inner: Arc<PoolInner>,
}

struct PoolInner {
    config: Arc<SmbConfig>,
    slots: Vec<Arc<Slot>>,
    next_playback: AtomicUsize,
    reaper_started: AtomicBool,
}

impl Pool {
    pub(crate) fn new(config: Arc<SmbConfig>, gate: SmbAuthGate) -> Self {
        let count = config.max_connections.max(1);
        let slots = (0..count)
            .map(|_| Arc::new(Slot::new(gate.clone())))
            .collect();
        Self {
            inner: Arc::new(PoolInner {
                config,
                slots,
                next_playback: AtomicUsize::new(0),
                reaper_started: AtomicBool::new(false),
            }),
        }
    }

    pub(crate) async fn acquire(&self, kind: PoolKind) -> Result<Acquired, ProtocolError> {
        self.acquire_with(kind, false, ConnectPurpose::Normal).await
    }

    pub(crate) async fn acquire_check(&self) -> Result<Acquired, ProtocolError> {
        self.acquire_with(PoolKind::Metadata, true, ConnectPurpose::Check)
            .await
    }

    async fn acquire_with(
        &self,
        kind: PoolKind,
        force_retry: bool,
        purpose: ConnectPurpose,
    ) -> Result<Acquired, ProtocolError> {
        self.ensure_reaper();
        let slot = match kind {
            PoolKind::Metadata => Arc::clone(&self.inner.slots[0]),
            PoolKind::Playback => {
                let len = self.inner.slots.len();
                if len <= 1 {
                    Arc::clone(&self.inner.slots[0])
                } else {
                    // The least busy one, so that a second file read beside
                    // the one playing gets a connection of its own; in turn
                    // among equals.
                    let turn = self.inner.next_playback.fetch_add(1, Ordering::Relaxed);
                    let busy: Vec<usize> = self.inner.slots[1..]
                        .iter()
                        .map(|slot| slot.active.load(Ordering::SeqCst))
                        .collect();
                    Arc::clone(&self.inner.slots[1 + least_busy(&busy, turn)])
                }
            }
        };
        let config = Arc::clone(&self.inner.config);
        let (generation, live) = slot
            .connect
            .connect_or_get(None, force_retry, || async move {
                connect_live(&config, purpose).await
            })
            .await?;
        self.ensure_reaper();
        slot.active.fetch_add(1, Ordering::SeqCst);
        slot.touch();
        let lease = SlotLease {
            slot,
            config: Arc::clone(&self.inner.config),
        };
        Ok(Acquired {
            live: live.handle(generation),
            lease,
        })
    }

    fn ensure_reaper(&self) {
        if self.inner.reaper_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(handle) = tokio::runtime::Handle::try_current().ok() else {
            self.inner.reaper_started.store(false, Ordering::SeqCst);
            return;
        };
        let weak: Weak<PoolInner> = Arc::downgrade(&self.inner);
        let idle_timeout = self.inner.config.idle_timeout;
        let interval = (idle_timeout / 4).clamp(Duration::from_millis(25), Duration::from_secs(5));
        handle.spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                inner.reap_idle(idle_timeout).await;
                if !inner.has_live().await {
                    inner.reaper_started.store(false, Ordering::SeqCst);
                    if !inner.has_live().await {
                        break;
                    }
                    if inner.reaper_started.swap(true, Ordering::SeqCst) {
                        break;
                    }
                }
            }
        });
    }
}

impl PoolInner {
    async fn has_live(&self) -> bool {
        for slot in &self.slots {
            if slot.connect.state.lock().await.live.is_some() {
                return true;
            }
        }
        false
    }

    async fn reap_idle(&self, idle_timeout: Duration) {
        for slot in &self.slots {
            if slot.active.load(Ordering::SeqCst) != 0 || slot.idle_for() < idle_timeout {
                continue;
            }
            let mut state = slot.connect.state.lock().await;
            if slot.active.load(Ordering::SeqCst) == 0 && slot.idle_for() >= idle_timeout {
                state.live = None;
            }
        }
    }
}

fn format_addr(host: &str, port: u16) -> String {
    if host.starts_with('[') {
        format!("{host}:{port}")
    } else if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn connect_live(
    config: &SmbConfig,
    purpose: ConnectPurpose,
) -> Result<Arc<Live>, ProtocolError> {
    let client_config = crate::config::build_client_config(
        format_addr(&config.host, config.port),
        &config.auth,
        config.timeout,
    );
    let connect = async {
        let mut client = SmbClient::connect(client_config).await?;
        let tree = client.connect_share(&config.share).await?;
        let max_read = client
            .params()
            .map(|params| params.max_read_size)
            .unwrap_or(65_536)
            .max(4096);
        let conn = client.connection().clone();
        drop(client);
        Ok::<Arc<Live>, smb2::Error>(Arc::new(Live {
            conn,
            tree,
            max_read,
        }))
    };
    match tokio::time::timeout(config.timeout, connect).await {
        Err(_) => Err(ProtocolError::Unreachable("connection timed out".into())),
        Ok(Ok(live)) => Ok(live),
        Ok(Err(err)) => {
            if should_probe_smb1(&err)
                && probe_smb1(&config.host, config.port, config.timeout).await
            {
                return Err(ProtocolError::NotSupportedServer(
                    "server only supports SMB1".into(),
                ));
            }
            let phase = match purpose {
                ConnectPurpose::Normal => ErrorPhase::Connect,
                ConnectPurpose::Check => ErrorPhase::Check,
            };
            Err(map_smb_error(err, phase, config.timeout))
        }
    }
}

pub(crate) fn should_probe_smb1(err: &smb2::Error) -> bool {
    matches!(
        err.kind(),
        smb2::ErrorKind::ConnectionLost | smb2::ErrorKind::InvalidData | smb2::ErrorKind::Io
    )
}

/// Checks whether the server answers an SMB1 NEGOTIATE. Only called after an
/// SMB2 connection failed during negotiation/login; the result is used to
/// report `NotSupportedServer` rather than falling back to SMB1.
pub(crate) async fn probe_smb1(host: &str, port: u16, timeout_duration: Duration) -> bool {
    let addr = format_addr(host, port);
    let probe = async {
        let mut stream = TcpStream::connect(&addr).await.ok()?;
        let mut pdu = Vec::with_capacity(64);
        pdu.extend_from_slice(b"\xffSMB");
        pdu.push(0x72);
        pdu.extend_from_slice(&[0, 0, 0, 0]);
        pdu.push(0x18);
        pdu.extend_from_slice(&[0x53, 0xc8]);
        pdu.extend_from_slice(&[0u8; 20]);
        let dialects = b"\x02NT LM 0.12\x00";
        pdu.push(0);
        pdu.extend_from_slice(&(dialects.len() as u16).to_le_bytes());
        pdu.extend_from_slice(dialects);
        let mut frame = Vec::with_capacity(pdu.len() + 4);
        frame.push(0);
        let len = pdu.len() as u32;
        frame.extend_from_slice(&len.to_be_bytes()[1..]);
        frame.extend_from_slice(&pdu);
        stream.write_all(&frame).await.ok()?;
        let mut buf = [0u8; 64];
        let mut filled = 0usize;
        while filled < 9 {
            let n = stream.read(&mut buf[filled..]).await.ok()?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        Some(filled >= 9 && &buf[4..8] == b"\xffSMB" && buf[8] == 0x72)
    };
    matches!(
        tokio::time::timeout(timeout_duration, probe).await,
        Ok(Some(true))
    )
}

/// The index with the fewest users, counting from `turn` among equals.
fn least_busy(busy: &[usize], turn: usize) -> usize {
    let len = busy.len().max(1);
    (0..len)
        .map(|i| (turn % len + i) % len)
        .min_by_key(|&i| busy.get(i))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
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
}

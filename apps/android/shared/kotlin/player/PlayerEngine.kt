package io.github.veloxmediastudio.velox.player

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.LocaleList
import android.os.PowerManager
import android.os.SystemClock
import android.view.Surface
import androidx.compose.runtime.Immutable
import io.github.veloxmediastudio.velox.BuildConfig
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.core.CoreHost
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.PlayTarget
import io.github.veloxmediastudio.velox.live.toModel
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.velox_ffi.FfiAudioOutputMode
import uniffi.velox_ffi.FfiChapter
import uniffi.velox_ffi.FfiConnectionState
import uniffi.velox_ffi.FfiHdrType
import uniffi.velox_ffi.FfiMediaTrack
import uniffi.velox_ffi.FfiPlayTarget
import uniffi.velox_ffi.FfiPlaybackStatus
import uniffi.velox_ffi.FfiPlayerListener
import uniffi.velox_ffi.FfiPlayerPlatform
import uniffi.velox_ffi.FfiPlayerSession
import uniffi.velox_ffi.FfiPlayerState
import uniffi.velox_ffi.FfiPreviewListener
import uniffi.velox_ffi.FfiPreviewPicture
import uniffi.velox_ffi.FfiPreviewPolicy
import uniffi.velox_ffi.FfiPreviewUnavailable
import uniffi.velox_ffi.FfiSeekMode
import uniffi.velox_ffi.FfiStartAt
import uniffi.velox_ffi.FfiSubtitlePlacement
import uniffi.velox_ffi.FfiTrackType
import uniffi.velox_ffi.defaultPlayerConfig
import java.io.File
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

@Immutable
data class PlayerPositionState(
    val positionMs: Long = 0L,
    val bufferedMs: Long? = null,
    val durationMs: Long = 0L,
)

@Immutable
data class PlayerTrackItem(
    val id: Long,
    val type: FfiTrackType,
    val title: String?,
    val lang: String?,
    val codec: String?,
    val profile: String?,
    val channels: Int?,
    val isDefault: Boolean,
    val isForced: Boolean,
    val isSelected: Boolean,
    val isExternal: Boolean,
    val externalFilename: String?,
    val hearingImpaired: Boolean,
)

@Immutable
data class PlayerChapterItem(
    val index: Int,
    val title: String,
    val startMs: Long,
)

@Immutable
data class PlayerUiState(
    val title: String = "",
    val status: FfiPlaybackStatus = FfiPlaybackStatus.IDLE,
    val paused: Boolean = false,
    val seeking: Boolean = false,
    val seekable: Boolean = true,
    val isNetworkSource: Boolean = false,
    val speed: Double = 1.0,
    val volume: Double = 100.0,
    val muted: Boolean = false,
    val videoWidth: Int = 0,
    val videoHeight: Int = 0,
    val videoDisplayWidth: Int = 0,
    val videoDisplayHeight: Int = 0,
    val videoRotation: Int = 0,
    val videoFps: Double? = null,
    val videoHdr: HdrFormat = HdrFormat.Sdr,
    val barsStatus: BlackBarsStatus = BlackBarsStatus.Unknown,
    val picture: PictureSettings = PictureSettings(),
    val sound: SoundChoice = SoundChoice(),
    val subtitleStyle: SubtitleChoice = SubtitleChoice(),
    val audioDelayMs: Long = 0L,
    val subtitleDelayMs: Long = 0L,
    val audioTracks: List<PlayerTrackItem> = emptyList(),
    val subtitleTracks: List<PlayerTrackItem> = emptyList(),
    val activeAudioTrackId: Long? = null,
    val activeSubtitleTrackId: Long? = null,
    val secondarySubtitleTrackId: Long? = null,
    val chapters: List<PlayerChapterItem> = emptyList(),
    val currentChapter: Int? = null,
    val hasPrevious: Boolean = false,
    val hasNext: Boolean = false,
    val connectionLostSec: Int? = null,
    val isReconnecting: Boolean = false,
    val errorMessage: String? = null,
    val nativeMissing: Boolean = false,
    val canRetry: Boolean = true,
) {
    val isPlaying: Boolean get() = status == FfiPlaybackStatus.PLAYING && !paused
    val isLoading: Boolean get() = status == FfiPlaybackStatus.LOADING || status == FfiPlaybackStatus.BUFFERING
    val isEnded: Boolean get() = status == FfiPlaybackStatus.ENDED
    val effectiveVideoWidth: Int get() = if (videoDisplayWidth > 0) videoDisplayWidth else videoWidth
    val effectiveVideoHeight: Int get() = if (videoDisplayHeight > 0) videoDisplayHeight else videoHeight
    val hasAtmos: Boolean
        get() = audioTracks.firstOrNull { it.id == activeAudioTrackId }
            ?.let { PlayerTrackFormatter.saysAtmos(it.profile, it.title) } == true
}

private const val SURFACE_RELEASE_TIMEOUT_MS = 1_000L
private const val DROP_LOG_INTERVAL_MS = 5_000L
private const val SOFTWARE_WATCH_INTERVAL_MS = 500L
/** A stop waits at most two seconds for the progress write. */
private const val CLOSE_LIMIT_MS = 5_000L

/**
 * Owns the single Android `FfiPlayerSession` (backed by Rust `MpvCBridge`), serial control executor,
 * split UI/position state flows, AudioManager audio focus, and noisy-audio receiver.
 */
class PlayerController(
    private val context: Context,
    private val coreHost: CoreHost?,
    private val onCloseRequested: () -> Unit,
    private val preferAudioPassthrough: Boolean = false,
) {
    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences("velox_prefs", Context.MODE_PRIVATE)
    private val pictureStore = PictureStore(prefs)
    private val soundStore = SoundStore(prefs)
    private val subtitleStore = SubtitleStore(prefs)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _uiState = MutableStateFlow(
        PlayerUiState(
            picture = PictureSettings(general = pictureStore.loadGeneral()),
            sound = soundStore.load(),
            subtitleStyle = subtitleStore.load(),
        ),
    )
    val uiState: StateFlow<PlayerUiState> = _uiState.asStateFlow()

    private val _position = MutableStateFlow(PlayerPositionState())
    val position: StateFlow<PlayerPositionState> = _position.asStateFlow()

    private val _previewFrame = MutableStateFlow<PreviewFrameState?>(null)
    val previewFrame: StateFlow<PreviewFrameState?> = _previewFrame.asStateFlow()

    private val _details = MutableStateFlow<PlayerDetailsSnapshot?>(null)
    val details: StateFlow<PlayerDetailsSnapshot?> = _details.asStateFlow()

    private val _bitrateHistory = MutableStateFlow<List<Long>>(emptyList())
    val bitrateHistory: StateFlow<List<Long>> = _bitrateHistory.asStateFlow()

    private val bitrateTracker = PlayerBitrateHistory()
    private val pendingPreviewMs = AtomicLong(-1L)
    private val soundGate = SendGate()
    private val subtitleGate = SendGate()
    @Volatile private var currentPlacement = FfiSubtitlePlacement(
        belowPicture = false,
        scalePercent = 100u,
        pictureOnTop = false,
        minLift = 0.0,
    )

    private val openGate = PlayerOpenGate()
    private val pauseRules = SystemPauseRules()

    @Volatile private var surfaceGlobalRef: Long = 0L
    @Volatile private var session: FfiPlayerSession? = null
    /** Counts the sessions given up, so that one of them is no longer listened to. */
    @Volatile private var sessionGeneration = 0
    @Volatile private var currentTarget: PlayTarget? = null
    private val surfaces = SurfaceLease<Surface>()
    private val dropLog = LogInterval(DROP_LOG_INTERVAL_MS)
    private var loggedDecoder: String? = null
    /** Set once playback was stopped here, so that what the session still sends is dropped. */
    @Volatile private var playbackEnded = false
    /** Size of the picture in the file, known from the tracks before a frame is decoded. */
    @Volatile private var videoSize: Pair<Int, Int>? = null
    private val softwareWatch = SoftwareDecodeWatch()
    @Volatile private var seekPicturesHeld = false
    @Volatile private var previewEnabled: Boolean = true
    @Volatile private var networkMetered: Boolean = false
    @Volatile private var sentPreviewPolicy: FfiPreviewPolicy? = null

    private val audioManager = appContext.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
    private val powerManager = appContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
    private var audioFocusRequest: AudioFocusRequest? = null
    private var noisyReceiverRegistered = false

    private val previewListener = object : FfiPreviewListener {
        override fun onPicture(picture: FfiPreviewPicture) {
            if (!openGate.accepts(picture.openId.toLong())) return
            scope.launch {
                val opts = BitmapFactory.Options().apply {
                    inPreferredConfig = Bitmap.Config.RGB_565
                }
                val bmp = BitmapFactory.decodeByteArray(picture.jpeg, 0, picture.jpeg.size, opts)
                if (bmp != null && openGate.accepts(picture.openId.toLong())) {
                    _previewFrame.value = PreviewFrameState(
                        bitmap = bmp,
                        forMs = picture.forMs.toLong(),
                        timeMs = picture.timeMs.toLong(),
                        width = picture.width.toInt(),
                        height = picture.height.toInt(),
                    )
                }
            }
        }

        override fun onUnavailable(openId: ULong, reason: FfiPreviewUnavailable) {
            if (!openGate.accepts(openId.toLong())) return
            _previewFrame.value = null
        }
    }

    private val audioFocusListener = AudioManager.OnAudioFocusChangeListener { change ->
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                if (pauseRules.onAudioFocusLost(transientLoss = false, currentlyPlaying = _uiState.value.isPlaying)) {
                    pauseInternal()
                }
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK,
            -> {
                if (pauseRules.onAudioFocusLost(transientLoss = true, currentlyPlaying = _uiState.value.isPlaying)) {
                    pauseInternal()
                }
            }
            AudioManager.AUDIOFOCUS_GAIN -> {
                if (pauseRules.onAudioFocusGained()) {
                    playInternal()
                }
            }
        }
    }

    private val noisyReceiver = object : BroadcastReceiver() {
        override fun onReceive(ctx: Context?, intent: Intent?) {
            if (intent?.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) {
                if (pauseRules.onAudioBecomingNoisy(_uiState.value.isPlaying)) {
                    pauseInternal()
                }
            }
        }
    }


    /** The same callbacks for one session only: one given up may still call. */
    private fun listenerFor(generation: Int) = object : FfiPlayerListener {
        override fun onStateChanged(state: FfiPlayerState) {
            if (generation == sessionGeneration) listener.onStateChanged(state)
        }

        override fun onPositionChanged(positionMs: ULong, bufferedMs: ULong?, openId: ULong) {
            if (generation == sessionGeneration) listener.onPositionChanged(positionMs, bufferedMs, openId)
        }
    }

    private val listener = object : FfiPlayerListener {
        override fun onStateChanged(state: FfiPlayerState) {
            val openId = state.openId.toLong()
            if (!openGate.accepts(openId)) return
            if (state.queue?.closeRequested == true) {
                onCloseRequested()
                return
            }
            val tracks = state.tracks.map { it.toItem() }
            videoSize = state.tracks
                .firstOrNull { it.trackType == FfiTrackType.VIDEO && it.isSelected && !it.isAlbumArt }
                ?.let { track -> track.width?.let { w -> track.height?.let { h -> w.toInt() to h.toInt() } } }
            val connLostSec = when (val c = state.connection) {
                is FfiConnectionState.Reconnecting -> c.bufferedLeftMs?.toLong()?.div(1000L)?.toInt()
                else -> null
            }
            val isReconnecting = state.connection is FfiConnectionState.Reconnecting
            val errMsg = state.error?.message ?: state.openError?.message
            val isNetwork = state.currentUrl?.startsWith("http") == true

            _uiState.update { prev ->
                // Looked at inside the update, which runs again if the state was written meanwhile.
                if (playbackEnded) prev else prev.copy(
                    title = state.title?.takeIf { it.isNotBlank() } ?: prev.title,
                    status = state.status,
                    paused = state.paused,
                    seeking = state.seeking,
                    seekable = state.seekable,
                    isNetworkSource = isNetwork,
                    speed = state.speed,
                    volume = state.volume,
                    muted = state.isMuted,
                    videoWidth = state.video.width.toInt(),
                    videoHeight = state.video.height.toInt(),
                    videoDisplayWidth = state.video.displayWidth.toInt(),
                    videoDisplayHeight = state.video.displayHeight.toInt(),
                    videoRotation = state.video.rotation,
                    videoFps = state.video.fps,
                    videoHdr = state.video.hdr.toModel(),
                    barsStatus = BlackBarsStatus.fromFfi(state.bars),
                    picture = PictureSettings.fromFfi(state.picture),
                    audioDelayMs = state.audioDelayMs,
                    subtitleDelayMs = state.subtitleDelayMs,
                    audioTracks = tracks.filter { it.type == FfiTrackType.AUDIO },
                    subtitleTracks = tracks.filter { it.type == FfiTrackType.SUBTITLE },
                    activeAudioTrackId = state.activeAudioTrackId,
                    activeSubtitleTrackId = state.activeSubtitleTrackId,
                    secondarySubtitleTrackId = state.secondarySubtitleTrackId,
                    chapters = state.chapters.mapIndexed { idx, ch ->
                        PlayerChapterItem(idx, ch.title?.takeIf { it.isNotBlank() } ?: "Chapter ${idx + 1}", ch.startMs.toLong())
                    },
                    currentChapter = state.currentChapter?.toInt(),
                    hasPrevious = state.queue?.hasPrevious == true,
                    hasNext = state.queue?.hasNext == true,
                    connectionLostSec = connLostSec,
                    isReconnecting = isReconnecting,
                    errorMessage = errMsg,
                    nativeMissing = false,
                )
            }
            _position.update {
                it.copy(
                    positionMs = state.positionMs.toLong(),
                    bufferedMs = state.bufferedMs?.toLong(),
                    durationMs = state.durationMs?.toLong() ?: it.durationMs,
                )
            }
            applyPreviewPolicyIfChanged()
        }

        override fun onPositionChanged(positionMs: ULong, bufferedMs: ULong?, openId: ULong) {
            if (!openGate.accepts(openId.toLong())) return
            _position.update {
                it.copy(
                    positionMs = positionMs.toLong(),
                    bufferedMs = bufferedMs?.toLong(),
                )
            }
        }
    }

    private val controlExecutor = PlayerLane(
        name = "velox-player-control",
        limitMs = CLOSE_LIMIT_MS,
        onAbandoned = ::forgetSession,
        onStarted = { thread ->
            thread.scheduleWithFixedDelay(
                { watchSoftwareDecoding() },
                SOFTWARE_WATCH_INTERVAL_MS,
                SOFTWARE_WATCH_INTERVAL_MS,
                TimeUnit.MILLISECONDS,
            )
            if (BuildConfig.DIAGNOSTICS) {
                thread.scheduleWithFixedDelay({ logPlayback() }, 1, 1, TimeUnit.SECONDS)
            }
        },
    )

    /**
     * A call into the session did not come back. Nothing more is asked of it and
     * its surface reference is left to it; the next open makes a new session.
     */
    private fun forgetSession() {
        VeloxLog.warn("playback did not close in time; a new session will be made")
        sessionGeneration += 1
        session = null
        surfaceGlobalRef = 0L
        sentPreviewPolicy = null
        openGate.reset()
    }

    fun attachSurface(surface: Surface) {
        surfaces.offer(surface)
        controlExecutor.execute {
            attachSurfaceOnControl(surface)
        }
    }

    /**
     * For `surfaceDestroyed`, on the main thread: returns once the playback
     * library has let go of [surface], which Android takes back on return.
     * Whatever was queued before, stopping playback included, runs first.
     *
     * Waiting here cannot deadlock as long as nothing on the control thread
     * waits for the main thread: its tasks only call the session, and the
     * session's listeners only write state flows. The control thread can still
     * be slow (loading the library, a stop that takes long), so the wait is
     * bounded; a late release still runs.
     */
    fun detachSurface(surface: Surface) {
        val wasCurrent = surfaces.release(surface)
        val released = controlExecutor.runAndWait(SURFACE_RELEASE_TIMEOUT_MS) {
            // A surface replaced in the meantime is let go by the attach queued before this.
            if (wasCurrent) detachSurfaceOnControl()
        }
        if (!released) VeloxLog.warn("surface release timed out or failed")
    }

    private fun attachSurfaceOnControl(surface: Surface) {
        if (!surfaces.isCurrent(surface)) return
        // Without a session yet, ensureSession attaches when it has made one.
        val activeSession = session ?: return
        if (!MpvNativeHelper.ensureLoaded()) return
        val newRef = MpvNativeHelper.newGlobalRef(surface)
        if (newRef == 0L) return
        val oldRef = surfaceGlobalRef
        val attached = runCatching {
            activeSession.attachWindow(newRef, "gpu-next", true)
        }.isSuccess
        if (attached) {
            surfaceGlobalRef = newRef
            if (oldRef != 0L && oldRef != newRef) {
                MpvNativeHelper.deleteGlobalRef(oldRef)
            }
        } else {
            VeloxLog.warn("surface attach failed")
            MpvNativeHelper.deleteGlobalRef(newRef)
        }
    }

    private fun detachSurfaceOnControl() {
        runCatching { session?.detachWindow() }
        val oldRef = surfaceGlobalRef
        surfaceGlobalRef = 0L
        if (oldRef != 0L) {
            MpvNativeHelper.deleteGlobalRef(oldRef)
        }
    }

    fun open(target: PlayTarget) {
        currentTarget = target
        playbackEnded = false
        videoSize = null
        seekPicturesHeld = false
        controlExecutor.execute { softwareWatch.reset() }
        pauseRules.onUserAction()
        val restoredPicture = PictureSettings(
            general = pictureStore.loadGeneral(),
            shape = pictureStore.loadShape(PictureRules.shapeKey(target)),
        )
        val restoredSound = soundStore.load()
        val restoredSubStyle = subtitleStore.load()
        currentPlacement = FfiSubtitlePlacement(false, 100u, false, 0.0)
        _uiState.value = PlayerUiState(
            title = target.displayTitle,
            status = FfiPlaybackStatus.LOADING,
            picture = restoredPicture,
            sound = restoredSound,
            subtitleStyle = restoredSubStyle,
        )
        _position.value = PlayerPositionState(positionMs = target.startMs)
        _previewFrame.value = null
        _details.value = null
        bitrateTracker.reset()
        _bitrateHistory.value = emptyList()
        registerAudioSystem()

        controlExecutor.execute {
            val activeSession = ensureSession()
            if (activeSession == null) {
                _uiState.update {
                    it.copy(
                        status = FfiPlaybackStatus.ERROR,
                        nativeMissing = true,
                        canRetry = false,
                    )
                }
                return@execute
            }
            if (surfaceGlobalRef == 0L) surfaces.current?.let(::attachSurfaceOnControl)
            runCatching { activeSession.setPicture(restoredPicture.toFfi()) }
            if (!restoredSound.isDefault) {
                runCatching { activeSession.setSound(restoredSound.toFfi()) }
            }
            runCatching { activeSession.setSubtitleStyle(restoredSubStyle.toFfi()) }

            val startAt = if (target.startMs > 0L) {
                FfiStartAt.Position(target.startMs.toULong())
            } else {
                FfiStartAt.Resume
            }

            try {
                when (target) {
                    is PlayTarget.LocalUri -> {
                        val uri = Uri.parse(target.uriString)
                        val openId = if (uri.scheme == "content") {
                            val pfd = appContext.contentResolver.openFileDescriptor(uri, "r")
                                ?: error("Cannot open content URI")
                            val fd = pfd.detachFd()
                            activeSession.openFd(fd, null, target.displayTitle, startAt, false)
                        } else {
                            val path = uri.path ?: target.uriString
                            activeSession.openLocal(path, null, target.displayTitle, startAt, false)
                        }
                        openGate.expect(openId.toLong())
                    }
                    is PlayTarget.Movie -> {
                        val services = coreHost?.currentServices()
                            ?: throw IllegalStateException("Velox core is not open")
                        scope.launch {
                            runCatching {
                                val openId = activeSession.playTarget(
                                    core = services.core,
                                    target = FfiPlayTarget.Movie(target.movieId.toULong(), target.fileId.toULong()),
                                    startAt = startAt,
                                    paused = false,
                                )
                                openGate.expect(openId.toLong())
                            }.onFailure { err ->
                                _uiState.update { it.copy(status = FfiPlaybackStatus.ERROR, errorMessage = err.message) }
                            }
                        }
                    }
                    is PlayTarget.Episode -> {
                        val services = coreHost?.currentServices()
                            ?: throw IllegalStateException("Velox core is not open")
                        scope.launch {
                            runCatching {
                                val openId = activeSession.playTarget(
                                    core = services.core,
                                    target = FfiPlayTarget.Episode(target.episodeId.toULong(), target.fileId.toULong()),
                                    startAt = startAt,
                                    paused = false,
                                )
                                openGate.expect(openId.toLong())
                            }.onFailure { err ->
                                _uiState.update { it.copy(status = FfiPlaybackStatus.ERROR, errorMessage = err.message) }
                            }
                        }
                    }
                    is PlayTarget.SourceFile -> {
                        val services = coreHost?.currentServices()
                            ?: throw IllegalStateException("Velox core is not open")
                        scope.launch {
                            runCatching {
                                val openId = activeSession.playTarget(
                                    core = services.core,
                                    target = FfiPlayTarget.File(
                                        sourceId = target.sourceId.toULong(),
                                        path = target.path,
                                        fileId = target.fileId?.toULong(),
                                    ),
                                    startAt = startAt,
                                    paused = false,
                                )
                                openGate.expect(openId.toLong())
                            }.onFailure { err ->
                                _uiState.update { it.copy(status = FfiPlaybackStatus.ERROR, errorMessage = err.message) }
                            }
                        }
                    }
                }
            } catch (e: Throwable) {
                _uiState.update {
                    it.copy(
                        status = FfiPlaybackStatus.ERROR,
                        errorMessage = e.message ?: "Playback error",
                    )
                }
            }
        }
    }

    fun togglePlayPause() {
        pauseRules.onUserAction()
        if (_uiState.value.isEnded) {
            seekTo(0L, exact = true)
            playInternal()
            return
        }
        controlExecutor.execute {
            runCatching { session?.togglePlayPause() }
        }
    }

    fun seekTo(positionMs: Long, exact: Boolean) {
        val clamped = positionMs.coerceAtLeast(0L)
        _position.update { it.copy(positionMs = clamped) }
        controlExecutor.execute {
            val mode = if (exact) FfiSeekMode.EXACT else FfiSeekMode.FAST
            runCatching { session?.seekTo(clamped.toULong(), mode) }
        }
    }

    fun seekRelative(deltaMs: Long) {
        controlExecutor.execute {
            runCatching { session?.seekRelative(deltaMs, FfiSeekMode.EXACT) }
        }
    }

    fun seekToChapter(index: Int) {
        controlExecutor.execute {
            runCatching { session?.seekToChapter(index.coerceAtLeast(0).toUInt()) }
        }
    }

    fun setSpeed(rate: Double) {
        val clamped = rate.coerceIn(SpeedScale.MIN_RATE, SpeedScale.MAX_RATE)
        _uiState.update { it.copy(speed = clamped) }
        controlExecutor.execute {
            runCatching { session?.setSpeed(clamped) }
        }
    }

    fun selectAudioTrack(trackId: Long) {
        controlExecutor.execute {
            runCatching { session?.selectAudioTrack(trackId) }
        }
    }

    fun selectSubtitleTrack(trackId: Long?) {
        controlExecutor.execute {
            runCatching { session?.selectSubtitleTrack(trackId) }
        }
    }

    fun selectSecondarySubtitle(trackId: Long?) {
        controlExecutor.execute {
            runCatching { session?.selectSecondarySubtitle(trackId) }
        }
    }

    fun setAudioDelay(delayMs: Long) {
        controlExecutor.execute {
            runCatching { session?.setAudioDelay(delayMs) }
        }
    }

    fun setSubtitleDelay(delayMs: Long) {
        controlExecutor.execute {
            runCatching { session?.setSubtitleDelay(delayMs) }
        }
    }

    fun addExternalSubtitleUri(uri: Uri) {
        controlExecutor.execute {
            val active = session ?: return@execute
            runCatching {
                val pfd = appContext.contentResolver.openFileDescriptor(uri, "r") ?: return@execute
                val fd = pfd.detachFd()
                val name = uri.lastPathSegment?.substringAfterLast('/')
                active.addSubtitleFd(fd, name, null, null, true)
            }
        }
    }

    fun addExternalAudioUri(uri: Uri) {
        controlExecutor.execute {
            val active = session ?: return@execute
            runCatching {
                val pfd = appContext.contentResolver.openFileDescriptor(uri, "r") ?: return@execute
                val fd = pfd.detachFd()
                val name = uri.lastPathSegment?.substringAfterLast('/')
                active.addAudioFd(fd, name, null, null)
            }
        }
    }

    fun setPicture(next: PictureSettings) {
        _uiState.update { it.copy(picture = next) }
        pictureStore.saveGeneral(next.general)
        pictureStore.saveShape(PictureRules.shapeKey(currentTarget), next.shape)
        controlExecutor.execute {
            runCatching { session?.setPicture(next.toFfi()) }
        }
    }

    fun setFit(fit: PictureFit) {
        val cur = _uiState.value.picture
        if (cur.general.fit == fit) return
        setPicture(cur.copy(general = cur.general.copy(fit = fit)))
    }

    fun cycleFit(): PictureFit {
        val nextFit = _uiState.value.picture.general.fit.next()
        setFit(nextFit)
        return nextFit
    }

    fun setAspect(aspect: PictureAspect) {
        val cur = _uiState.value.picture
        if (cur.shape.aspect == aspect) return
        setPicture(cur.copy(shape = cur.shape.copy(aspect = aspect)))
    }

    fun rotateClockwise(): Int {
        val cur = _uiState.value.picture
        val nextShape = cur.shape.rotatedClockwise()
        setPicture(cur.copy(shape = nextShape))
        return nextShape.normalizedRotation
    }

    fun updateColour(transform: (PictureGeneral) -> PictureGeneral) {
        val cur = _uiState.value.picture
        setPicture(cur.copy(general = transform(cur.general)))
    }

    fun resetColour() {
        val cur = _uiState.value.picture
        if (!cur.general.hasColourChanges) return
        setPicture(cur.copy(general = cur.general.resetColour()))
    }

    fun setHdrPassthrough(enabled: Boolean) {
        val cur = _uiState.value.picture
        if (cur.general.hdrPassthrough == enabled) return
        setPicture(cur.copy(general = cur.general.copy(hdrPassthrough = enabled)))
    }

    fun setDeinterlace(mode: PictureDeinterlace) {
        val cur = _uiState.value.picture
        if (cur.general.deinterlace == mode) return
        setPicture(cur.copy(general = cur.general.copy(deinterlace = mode)))
    }

    fun setHardwareDecoding(enabled: Boolean) {
        val cur = _uiState.value.picture
        if (cur.general.hardwareDecoding == enabled) return
        setPicture(cur.copy(general = cur.general.copy(hardwareDecoding = enabled)))
    }

    fun setCropBars(enabled: Boolean) {
        val cur = _uiState.value.picture
        if (cur.general.cropBars == enabled) return
        setPicture(cur.copy(general = cur.general.copy(cropBars = enabled)))
    }

    fun setSubtitlePlacement(belowPicture: Boolean, scalePercent: Int = 100, pictureOnTop: Boolean = false) {
        val next = currentPlacement.copy(
            belowPicture = belowPicture,
            scalePercent = scalePercent.coerceIn(50, 400).toUInt(),
            pictureOnTop = pictureOnTop,
        )
        if (next == currentPlacement) return
        currentPlacement = next
        controlExecutor.execute {
            runCatching { session?.setSubtitlePlacement(next) }
        }
    }

    fun setSubtitlesHidden(hidden: Boolean) {
        controlExecutor.execute {
            runCatching { session?.setSubtitlesHidden(hidden) }
        }
    }

    fun setSound(transform: (SoundChoice) -> SoundChoice) {
        val next = transform(_uiState.value.sound).checked
        if (next == _uiState.value.sound) return
        _uiState.update { it.copy(sound = next) }
        soundStore.save(next)
        controlExecutor.execute {
            when (val answer = soundGate.changed(System.currentTimeMillis())) {
                SendGate.Answer.Send -> {
                    val latest = _uiState.value.sound
                    runCatching { session?.setSound(latest.toFfi()) }
                }
                is SendGate.Answer.Wait -> {
                    controlExecutor.schedule(answer.delayMs) {
                        soundGate.due(System.currentTimeMillis())
                        val latest = _uiState.value.sound
                        runCatching { session?.setSound(latest.toFfi()) }
                    }
                }
                SendGate.Answer.Covered -> Unit
            }
        }
    }

    fun setSubtitleStyle(transform: (SubtitleChoice) -> SubtitleChoice) {
        val next = transform(_uiState.value.subtitleStyle).checked
        if (next == _uiState.value.subtitleStyle) return
        _uiState.update { it.copy(subtitleStyle = next) }
        subtitleStore.save(next)
        controlExecutor.execute {
            when (val answer = subtitleGate.changed(System.currentTimeMillis())) {
                SendGate.Answer.Send -> {
                    val latest = _uiState.value.subtitleStyle
                    runCatching { session?.setSubtitleStyle(latest.toFfi()) }
                }
                is SendGate.Answer.Wait -> {
                    controlExecutor.schedule(answer.delayMs) {
                        subtitleGate.due(System.currentTimeMillis())
                        val latest = _uiState.value.subtitleStyle
                        runCatching { session?.setSubtitleStyle(latest.toFfi()) }
                    }
                }
                SendGate.Answer.Covered -> Unit
            }
        }
    }

    fun setSubtitleMinLift(minLiftPercent: Double) {
        val clamped = minLiftPercent.coerceIn(0.0, 100.0)
        val next = currentPlacement.copy(minLift = clamped)
        if (next == currentPlacement) return
        currentPlacement = next
        controlExecutor.execute {
            runCatching { session?.setSubtitlePlacement(next) }
        }
    }

    fun jumpSubtitleLine(previous: Boolean) {
        controlExecutor.execute {
            runCatching {
                if (previous) session?.previousSubtitleLine() else session?.nextSubtitleLine()
            }
        }
    }

    fun setScrubPicturesEnabled(enabled: Boolean) {
        previewEnabled = enabled
        if (!enabled) _previewFrame.value = null
        applyPreviewPolicyIfChanged()
    }

    fun setNetworkMetered(metered: Boolean) {
        networkMetered = metered
        applyPreviewPolicyIfChanged()
    }

    fun previewAt(positionMs: Long) {
        if (!previewEnabled) return
        val clamped = positionMs.coerceAtLeast(0L)
        val prev = pendingPreviewMs.getAndSet(clamped)
        if (prev < 0L) {
            controlExecutor.execute {
                val target = pendingPreviewMs.getAndSet(-1L)
                if (target >= 0L) {
                    runCatching { session?.previewAt(target.toULong()) }
                }
            }
        }
    }

    fun previewEnd() {
        pendingPreviewMs.set(-1L)
        _previewFrame.value = null
        controlExecutor.execute {
            runCatching { session?.previewEnd() }
        }
    }

    suspend fun pollPlaybackDetails() {
        val active = session ?: return
        val deferred = CompletableDeferred<Unit>()
        controlExecutor.execute {
            try {
                val ffi = active.playbackDetails()
                val outChannels = runCatching {
                    active.getPropertyString("audio-out-params/channel-count")?.trim()?.toIntOrNull()
                }.getOrNull()
                val video = ffi.video
                val audio = ffi.audio
                val snap = PlayerDetailsSnapshot(
                    badges = ffi.badges.map { it.toModel() },
                    videoCodec = video?.codec,
                    videoProfile = video?.profile,
                    videoBitDepth = video?.bitDepth?.toInt(),
                    videoWidth = video?.width?.toInt(),
                    videoHeight = video?.height?.toInt(),
                    videoFps = video?.fps,
                    videoBitrateBps = video?.bitrate?.toLong(),
                    videoHdr = video?.hdr?.toModel(),
                    outputIsHdr = video?.outputIsHdr,
                    dolbyVisionProfile = video?.dolbyVisionProfile?.toInt(),
                    hardwareDecoder = video?.hardwareDecoder,
                    hardwareDecoding = video?.hardware,
                    droppedFrames = video?.droppedFrames?.toLong(),
                    audioCodec = audio?.codec,
                    audioChannels = audio?.channels?.toInt(),
                    audioSampleRate = audio?.sampleRate?.toInt(),
                    audioBitrateBps = audio?.bitrate?.toLong(),
                    outputAudioChannels = outChannels,
                    container = ffi.container,
                    fileSizeBytes = ffi.fileSize?.toLong(),
                )
                _details.value = snap
                _bitrateHistory.value = bitrateTracker.add(snap.videoBitrateBps)
            } catch (_: Throwable) {
            } finally {
                deferred.complete(Unit)
            }
        }
        deferred.await()
    }

    suspend fun pollSourceReadBytes(): Long? {
        val active = session ?: return null
        val deferred = CompletableDeferred<Long?>()
        controlExecutor.execute {
            val bytes = runCatching { active.sourceReadStats().bytesRead.toLong() }.getOrNull()
            deferred.complete(bytes)
        }
        return deferred.await()
    }

    private fun currentPreviewPolicy(): FfiPreviewPolicy {
        val isPowerSave = powerManager?.isPowerSaveMode == true
        val isHot = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q &&
            (powerManager?.currentThermalStatus ?: PowerManager.THERMAL_STATUS_NONE) >= PowerManager.THERMAL_STATUS_SEVERE
        return FfiPreviewPolicy(
            enabled = previewEnabled && !seekPicturesHeld,
            fetchAhead = PreviewPolicyRules.shouldFetchAhead(
                isLocal = !_uiState.value.isNetworkSource,
                isMetered = networkMetered,
                isPowerSave = isPowerSave,
                isHot = isHot,
            ),
        )
    }

    private fun applyPreviewPolicyIfChanged() {
        val policy = currentPreviewPolicy()
        if (policy == sentPreviewPolicy) return
        sentPreviewPolicy = policy
        controlExecutor.execute {
            runCatching { session?.setPreviewPolicy(policy) }
        }
    }

    fun nextItem() {
        controlExecutor.execute { runCatching { session?.next() } }
    }

    fun previousItem() {
        controlExecutor.execute { runCatching { session?.previous() } }
    }

    fun retry() {
        val target = currentTarget
        if (session != null && _uiState.value.errorMessage != null) {
            controlExecutor.execute { runCatching { session?.retry() } }
        } else if (target != null) {
            open(target)
        }
    }

    fun onBackground() {
        if (pauseRules.onBackground(_uiState.value.isPlaying)) {
            pauseInternal()
        }
        controlExecutor.execute { runCatching { session?.onBackground() } }
    }

    fun onForeground() {
        controlExecutor.execute { runCatching { session?.onForeground() } }
        applyPreviewPolicyIfChanged()
        if (pauseRules.onForeground()) {
            playInternal()
        }
    }

    fun stopAndClose() {
        unregisterAudioSystem()
        pendingPreviewMs.set(-1L)
        _previewFrame.value = null
        _details.value = null
        bitrateTracker.reset()
        _bitrateHistory.value = emptyList()
        // The session reports the stop under no open at all, which the open gate drops.
        playbackEnded = true
        _uiState.update { it.copy(status = FfiPlaybackStatus.IDLE, paused = false) }
        controlExecutor.close {
            // Held here: should this be given up, `session` is another one by the time it returns.
            val closing = session
            runCatching { closing?.previewEnd() }
            runCatching { closing?.setSubtitlesHidden(false) }
            runCatching { closing?.stop() }
            // Off this thread: a surface release queued behind this must not wait for the write.
            scope.launch { runCatching { closing?.flush() } }
        }
    }

    fun shutdown() {
        unregisterAudioSystem()
        controlExecutor.execute {
            val s = session
            session = null
            runCatching { s?.setPreviewListener(null) }
            runCatching { s?.shutdown() }
            val oldRef = surfaceGlobalRef
            surfaceGlobalRef = 0L
            if (oldRef != 0L) {
                MpvNativeHelper.deleteGlobalRef(oldRef)
            }
        }
    }

    private fun playInternal() {
        controlExecutor.execute { runCatching { session?.play() } }
    }

    private fun pauseInternal() {
        controlExecutor.execute { runCatching { session?.pause() } }
    }

    private fun ensureSession(): FfiPlayerSession? {
        session?.let { return it }
        FontConfigSetup.ensureConfigured(appContext)
        if (!MpvNativeHelper.ensureLoaded()) return null
        return try {
            val baseConfig = defaultPlayerConfig(FfiPlayerPlatform.ANDROID)
            // Subtitles follow the system languages; sound keeps the file's own default.
            val languages = LocaleList.getDefault().toLanguageTags().split(',').filter { it.isNotEmpty() }
            val wanted = baseConfig.copy(subtitle = baseConfig.subtitle.copy(preferredLanguages = languages))
            val config = if (preferAudioPassthrough) {
                wanted.copy(audioMode = FfiAudioOutputMode.PASSTHROUGH)
            } else {
                wanted
            }
            val cacheDir = File(appContext.cacheDir, "velox-player").apply { mkdirs() }.absolutePath
            val lib = coreHost?.gate?.waitForLibrary(2_000L)
            val created = FfiPlayerSession.newNative(
                config = config,
                listener = listenerFor(sessionGeneration),
                cacheDir = cacheDir,
                initialWid = null,
                debugLogs = BuildConfig.DIAGNOSTICS,
                library = lib,
            )
            val startPolicy = currentPreviewPolicy()
            sentPreviewPolicy = startPolicy
            runCatching { created.setPreviewListener(previewListener) }
            runCatching { created.setPreviewPolicy(startPolicy) }
            session = created
            val surface = surfaces.current
            if (surface != null) {
                attachSurfaceOnControl(surface)
            } else {
                // Until a surface arrives the picture goes to the null output. Left on
                // the default output, which cannot open without a window, a file that
                // loads first would stay without video.
                runCatching { created.detachWindow() }
            }
            created
        } catch (_: Throwable) {
            VeloxLog.warn("player session could not be created")
            null
        }
    }

    /**
     * The playback library falls back to the processor by itself when the
     * hardware decoder refuses a video. A large one then takes every core, so
     * seek bar pictures are held back, and one beyond 4K is stopped with a
     * message.
     */
    private fun watchSoftwareDecoding() {
        runCatching {
            val active = session ?: return
            val (width, height) = videoSize ?: return
            // Nothing is asked of the library for the videos that are nearly all of them.
            if (playbackEnded || !SoftwareDecodeRules.isAboveFullHd(width, height)) return
            // Null while a decoder is being set up: nothing is known, so nothing changes.
            val decoder = active.getPropertyString("hwdec-current") ?: return
            val held = !SoftwareDecodeRules.allowsSeekPictures(decoder, width, height)
            if (held != seekPicturesHeld) {
                seekPicturesHeld = held
                applyPreviewPolicyIfChanged()
            }
            if (softwareWatch.giveUp(decoder, width, height)) {
                stopAsTooLarge(active, width, height)
            }
        }
    }

    private fun stopAsTooLarge(active: FfiPlayerSession, width: Int, height: Int) {
        VeloxLog.warn("video ${width}x$height has no hardware decoder here, playback stopped")
        playbackEnded = true
        _previewFrame.value = null
        _uiState.update {
            it.copy(
                status = FfiPlaybackStatus.ERROR,
                paused = false,
                seeking = false,
                isReconnecting = false,
                canRetry = false,
                errorMessage = appContext.getString(R.string.player_error_too_large, width, height),
            )
        }
        runCatching { active.previewEnd() }
        runCatching { active.stop() }
    }

    /** Decoder in use and dropped frames, for debug and trial builds. */
    private fun logPlayback() {
        val active = session ?: return
        if (!_uiState.value.isPlaying) return
        runCatching {
            val decoder = active.getPropertyString("hwdec-current") ?: "none"
            if (decoder != loggedDecoder) {
                loggedDecoder = decoder
                VeloxLog.info("hwdec-current=$decoder")
            }
            if (dropLog.allow(SystemClock.elapsedRealtime())) {
                val decoded = active.getPropertyString("decoder-frame-drop-count")
                val shown = active.getPropertyString("frame-drop-count")
                VeloxLog.info("dropped frames: decoder=$decoded display=$shown")
            }
        }
    }

    private fun registerAudioSystem() {
        val am = audioManager ?: return
        val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                    .build(),
            )
            .setOnAudioFocusChangeListener(audioFocusListener)
            .build()
        audioFocusRequest = req
        runCatching { am.requestAudioFocus(req) }
        if (!noisyReceiverRegistered) {
            runCatching {
                appContext.registerReceiver(noisyReceiver, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
                noisyReceiverRegistered = true
            }
        }
    }

    private fun unregisterAudioSystem() {
        audioFocusRequest?.let { req -> runCatching { audioManager?.abandonAudioFocusRequest(req) } }
        audioFocusRequest = null
        if (noisyReceiverRegistered) {
            runCatching { appContext.unregisterReceiver(noisyReceiver) }
            noisyReceiverRegistered = false
        }
    }

    private fun FfiMediaTrack.toItem(): PlayerTrackItem = PlayerTrackItem(
        id = id,
        type = trackType,
        title = title,
        lang = lang,
        codec = codec,
        profile = codecProfile,
        channels = channels?.toInt(),
        isDefault = isDefault,
        isForced = isForced,
        isSelected = isSelected,
        isExternal = isExternal,
        externalFilename = externalFilename,
        hearingImpaired = hearingImpaired,
    )

    private fun FfiHdrType.toModel(): HdrFormat = when (this) {
        FfiHdrType.SDR -> HdrFormat.Sdr
        FfiHdrType.HDR10 -> HdrFormat.Hdr10
        FfiHdrType.HDR10_PLUS -> HdrFormat.Hdr10Plus
        FfiHdrType.HLG -> HdrFormat.Hlg
        FfiHdrType.DOLBY_VISION -> HdrFormat.DolbyVision
    }
}

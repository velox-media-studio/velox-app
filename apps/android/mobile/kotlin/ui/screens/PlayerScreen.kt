package io.github.veloxmediastudio.velox.ui.screens

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ActivityInfo
import android.media.AudioManager
import android.net.Uri
import android.view.OrientationEventListener
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.absolutePadding
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.systemGestures
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.ui.platform.LocalLayoutDirection
import io.github.veloxmediastudio.velox.player.bottomControlsMargin
import io.github.veloxmediastudio.velox.ui.components.AspectRatio
import io.github.veloxmediastudio.velox.ui.components.Audiotrack
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import io.github.veloxmediastudio.velox.ui.components.FastForward
import io.github.veloxmediastudio.velox.ui.components.Forward30
import androidx.compose.material.icons.filled.List
import androidx.compose.material.icons.filled.Lock
import io.github.veloxmediastudio.velox.ui.components.LockOpen
import io.github.veloxmediastudio.velox.ui.components.Pause
import androidx.compose.material.icons.filled.PlayArrow
import io.github.veloxmediastudio.velox.ui.components.Replay
import io.github.veloxmediastudio.velox.ui.components.Replay10
import io.github.veloxmediastudio.velox.ui.components.RotateRight
import io.github.veloxmediastudio.velox.ui.components.ScreenRotation
import io.github.veloxmediastudio.velox.ui.components.SkipNext
import io.github.veloxmediastudio.velox.ui.components.SkipPrevious
import io.github.veloxmediastudio.velox.ui.components.Speed
import io.github.veloxmediastudio.velox.ui.components.Subtitles
import io.github.veloxmediastudio.velox.ui.components.Tune
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.player.BlackBarsStatus
import io.github.veloxmediastudio.velox.player.EqualizerPreset
import io.github.veloxmediastudio.velox.player.PictureAspect
import io.github.veloxmediastudio.velox.player.PictureDeinterlace
import io.github.veloxmediastudio.velox.player.PictureFit
import io.github.veloxmediastudio.velox.player.PictureRules
import io.github.veloxmediastudio.velox.player.PictureSettings
import io.github.veloxmediastudio.velox.player.PlayerChapterItem
import io.github.veloxmediastudio.velox.player.PlayerChromeConditions
import io.github.veloxmediastudio.velox.player.PlayerController
import io.github.veloxmediastudio.velox.player.PlayerDirection
import io.github.veloxmediastudio.velox.player.PlayerGestureMachine
import io.github.veloxmediastudio.velox.player.PlayerPositionState
import io.github.veloxmediastudio.velox.player.PlayerSpeedMeter
import io.github.veloxmediastudio.velox.player.PlayerTrackFormatter
import io.github.veloxmediastudio.velox.player.PlayerTurning
import io.github.veloxmediastudio.velox.player.PlayerUiState
import io.github.veloxmediastudio.velox.player.PreviewFrameState
import io.github.veloxmediastudio.velox.player.ScrubCoalescer
import io.github.veloxmediastudio.velox.player.ScrubDrag
import io.github.veloxmediastudio.velox.player.ScrubSpeed
import io.github.veloxmediastudio.velox.player.SoundChoice
import io.github.veloxmediastudio.velox.player.SoundRules
import io.github.veloxmediastudio.velox.player.SpeedScale
import io.github.veloxmediastudio.velox.player.SubtitleBacking
import io.github.veloxmediastudio.velox.player.SubtitleChoice
import io.github.veloxmediastudio.velox.player.SubtitleLift
import io.github.veloxmediastudio.velox.player.SubtitleRules
import io.github.veloxmediastudio.velox.player.SubtitleShade
import io.github.veloxmediastudio.velox.player.UprightLayout
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.CircleIconButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.components.PlayerEqualizer
import io.github.veloxmediastudio.velox.ui.components.PlayerInfoCard
import io.github.veloxmediastudio.velox.ui.components.QualityBadgeSize
import io.github.veloxmediastudio.velox.ui.components.QualityBadgeSurface
import io.github.veloxmediastudio.velox.ui.components.QualityBadges
import io.github.veloxmediastudio.velox.ui.format.formatClock
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.VeloxDarkColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import kotlinx.coroutines.delay
import uniffi.velox_ffi.FfiPlaybackStatus
import kotlin.math.abs
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.roundToLong

private enum class PlayerPanelTab { Picture, Audio, Subtitles, Chapters, Speed }

private fun Context.findActivity(): Activity? {
    var ctx: Context? = this
    while (ctx is ContextWrapper) {
        if (ctx is Activity) return ctx
        ctx = ctx.baseContext
    }
    return null
}

@Composable
fun PlayerScreen(
    controller: PlayerController,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val activity = remember(context) { context.findActivity() }
    val audioManager = remember(context) { context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager }
    val prefs = remember(context) { context.applicationContext.getSharedPreferences("velox_prefs", Context.MODE_PRIVATE) }
    val config = LocalConfiguration.current
    val screenShowsHdr = config.isScreenHdr
    val isPhone = min(config.screenWidthDp, config.screenHeightDp) < UprightLayout.NARROWEST_PAD
    val isPortrait = config.screenHeightDp > config.screenWidthDp
    val isPhoneUpright = isPortrait && isPhone
    val isPadUpright = isPortrait && !isPhone
    val isUpright = isPhoneUpright || isPadUpright
    val shownDirection = if (isPortrait) PlayerDirection.Upright else PlayerDirection.Sideways

    val ui by controller.uiState.collectAsStateWithLifecycle()
    val details by controller.details.collectAsStateWithLifecycle()
    val bitrateHistory by controller.bitrateHistory.collectAsStateWithLifecycle()
    val fmt = rememberFormatStrings()

    var controlsVisible by remember { mutableStateOf(true) }
    var locked by remember { mutableStateOf(false) }
    var unlockPillVisible by remember { mutableStateOf(false) }
    var openPanel by remember { mutableStateOf<PlayerPanelTab?>(null) }
    var infoCardOpen by remember { mutableStateOf(false) }
    var isScrubbingBar by remember { mutableStateOf(false) }
    var slowNetBytesPerSec by remember { mutableStateOf<Long?>(null) }
    var surfaceSize by remember { mutableStateOf(IntSize.Zero) }
    var hudText by remember { mutableStateOf<String?>(null) }
    var holdRate by remember { mutableStateOf<Double?>(null) }
    var gestureSeekMs by remember { mutableStateOf<Long?>(null) }
    var gestureStartBrightness by remember { mutableFloatStateOf(0.5f) }
    var gestureStartVolume by remember { mutableFloatStateOf(0.5f) }
    var gestureDeadlineSignal by remember { mutableIntStateOf(0) }

    val gestureMachine = remember { PlayerGestureMachine() }
    val scrubCoalescer = remember { ScrubCoalescer() }
    val latestLocked by rememberUpdatedState(locked)
    val latestControlsVisible by rememberUpdatedState(controlsVisible)
    val latestSurfaceSize by rememberUpdatedState(surfaceSize)

    val turning = remember {
        PlayerTurning(
            videoIsUpright = null,
            remembered = PlayerDirection.fromStored(prefs.getString("playerDirection", null)),
            device = shownDirection,
        )
    }

    fun applyOrientation(allowed: PlayerTurning.Allowed) {
        if (!isPhone) return
        activity?.requestedOrientation = when (allowed) {
            PlayerTurning.Allowed.Free -> ActivityInfo.SCREEN_ORIENTATION_FULL_USER
            is PlayerTurning.Allowed.Only -> when (allowed.direction) {
                PlayerDirection.Upright -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
                PlayerDirection.Sideways -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            }
            PlayerTurning.Allowed.Held -> ActivityInfo.SCREEN_ORIENTATION_LOCKED
        }
    }

    val onTurnPressed: () -> Unit = {
        val next = turning.press(shownDirection)
        prefs.edit().putString("playerDirection", next.storedValue).apply()
        applyOrientation(turning.allowed)
    }

    val subtitlePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) controller.addExternalSubtitleUri(uri)
    }
    val audioPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) controller.addExternalAudioUri(uri)
    }

    // Manage phone orientation via PlayerTurning + OrientationEventListener; restore on exit.
    DisposableEffect(activity, isPhone) {
        val originalBrightness = activity?.window?.attributes?.screenBrightness
            ?: WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
        var orientationListener: OrientationEventListener? = null
        if (isPhone && activity != null) {
            applyOrientation(turning.allowed)
            orientationListener = object : OrientationEventListener(context) {
                override fun onOrientationChanged(orientation: Int) {
                    val dir = PlayerTurning.directionFromSensorDegrees(orientation) ?: return
                    if (dir != turning.device) {
                        turning.deviceTurned(dir)
                        applyOrientation(turning.allowed)
                    }
                }
            }.also { if (it.canDetectOrientation()) it.enable() }
        }
        onDispose {
            orientationListener?.disable()
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            activity?.window?.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            activity?.window?.let { w ->
                w.attributes = w.attributes.apply { screenBrightness = originalBrightness }
            }
            controller.stopAndClose()
        }
    }
    LaunchedEffect(locked, isPhone) {
        turning.locked = locked
        applyOrientation(turning.allowed)
    }
    LaunchedEffect(ui.effectiveVideoWidth, ui.effectiveVideoHeight, ui.videoRotation, ui.picture.shape.normalizedRotation, isPhone) {
        if (!isPhone) return@LaunchedEffect
        val totalRot = ui.videoRotation + ui.picture.shape.normalizedRotation
        val upright = PlayerTurning.isUpright(ui.effectiveVideoWidth, ui.effectiveVideoHeight, totalRot) ?: return@LaunchedEffect
        val remembered = PlayerDirection.fromStored(prefs.getString("playerDirection", null))
        if (turning.videoShape(upright, remembered) != null) {
            applyOrientation(turning.allowed)
        }
    }
    LaunchedEffect(ui.isPlaying, activity) {
        if (ui.isPlaying) {
            activity?.window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            activity?.window?.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }

    val safeTopDp = WindowInsets.statusBars.asPaddingValues().calculateTopPadding().value
    val safeBottomDp = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding().value
    val totalVideoRotation = ui.videoRotation + ui.picture.shape.normalizedRotation
    val effectiveAspect = UprightLayout.effectiveAspect(
        videoWidth = ui.effectiveVideoWidth,
        videoHeight = ui.effectiveVideoHeight,
        rotation = totalVideoRotation,
        pictureAspect = ui.picture.shape.aspect,
    )
    val uprightLayout = remember(
        isPhoneUpright,
        isPadUpright,
        config.screenWidthDp,
        config.screenHeightDp,
        safeTopDp,
        safeBottomDp,
        effectiveAspect,
        ui.picture.general.fit,
        openPanel,
    ) {
        val fills = ui.picture.general.fit != PictureFit.Fit
        when {
            isPhoneUpright -> UprightLayout.phone(
                width = config.screenWidthDp.toFloat(),
                height = config.screenHeightDp.toFloat(),
                safeTop = safeTopDp,
                safeBottom = safeBottomDp,
                controlsHeight = 256f,
                aspect = effectiveAspect,
                fills = fills,
                panelOpen = openPanel != null,
            )
            isPadUpright -> UprightLayout.pad(
                width = config.screenWidthDp.toFloat(),
                height = config.screenHeightDp.toFloat(),
                safeTop = safeTopDp,
                aspect = effectiveAspect,
                fills = fills,
                panelOpen = openPanel != null,
            )
            else -> null
        }
    }

    // Apply subtitle strip placement on phone portrait (below picture at rest; on top when panel open)
    LaunchedEffect(
        isPhoneUpright,
        uprightLayout?.subtitlesBelow,
        uprightLayout?.pictureOnTop,
        uprightLayout?.picture?.height,
        openPanel,
    ) {
        if (isPhoneUpright && uprightLayout != null) {
            controller.setSubtitlePlacement(
                belowPicture = uprightLayout.subtitlesBelow,
                scalePercent = UprightLayout.subtitleScale(uprightLayout.picture.height, openPanel != null),
                pictureOnTop = uprightLayout.pictureOnTop,
            )
        } else {
            controller.setSubtitlePlacement(belowPicture = false, scalePercent = 100, pictureOnTop = false)
        }
    }

    val showingControls = controlsVisible && !locked && !ui.nativeMissing && ui.errorMessage == null
    val activeSubtitleTrack = remember(ui.subtitleTracks, ui.activeSubtitleTrackId) {
        ui.subtitleTracks.firstOrNull { it.id == ui.activeSubtitleTrackId }
    }
    val subtitleControlsClearanceDp = when {
        isPhoneUpright -> 256f + safeBottomDp + SubtitleLift.UPRIGHT_GAP
        !isPhone -> SubtitleLift.PAD + safeBottomDp
        else -> SubtitleLift.PHONE_SIDEWAYS + safeBottomDp
    }

    // Lift primary subtitles above controls when controls are visible (drops back down when hidden, even while paused)
    LaunchedEffect(
        showingControls,
        isScrubbingBar,
        openPanel,
        ui.activeSubtitleTrackId,
        activeSubtitleTrack?.codec,
        ui.subtitleStyle.size,
        ui.picture.general.fit,
        config.screenWidthDp,
        config.screenHeightDp,
        effectiveAspect,
        uprightLayout,
        subtitleControlsClearanceDp,
    ) {
        val shouldLift = showingControls && !isScrubbingBar && openPanel == null &&
            ui.activeSubtitleTrackId != null && uprightLayout?.subtitlesBelow != true
        if (!shouldLift) {
            controller.setSubtitleMinLift(0.0)
            return@LaunchedEffect
        }
        val winW = config.screenWidthDp.toFloat()
        val winH = config.screenHeightDp.toFloat()
        val (picMaxY, picH) = if (uprightLayout != null) {
            uprightLayout.picture.maxY to uprightLayout.picture.height
        } else if (ui.picture.general.fit != PictureFit.Fit) {
            winH to winH
        } else {
            val (_, fitH) = UprightLayout.fitted(winW, winH, effectiveAspect)
            ((winH + fitH) / 2f) to fitH
        }
        val lift = SubtitleLift.percent(
            windowHeight = winH,
            pictureMaxY = picMaxY,
            pictureHeight = picH,
            controlsHeight = subtitleControlsClearanceDp,
            scale = ui.subtitleStyle.size / 100f,
            styled = SubtitleRules.keepsOwnStyle(activeSubtitleTrack?.codec),
        )
        controller.setSubtitleMinLift(lift.toDouble())
    }

    // Poll playback details for top-bar quality badges and live File Info Card
    LaunchedEffect(showingControls, infoCardOpen, ui.status) {
        if ((!showingControls && !infoCardOpen) || ui.nativeMissing || ui.errorMessage != null) return@LaunchedEffect
        controller.pollPlaybackDetails()
        delay(300L)
        controller.pollPlaybackDetails()
        delay(500L)
        while (true) {
            controller.pollPlaybackDetails()
            delay(1_000L)
        }
    }

    // Slow network buffering speed meter (shown after 2s of waiting on a network stream)
    val waitingNetwork = ui.isLoading && ui.isNetworkSource && ui.connectionLostSec == null &&
        !ui.isReconnecting && ui.errorMessage == null && !ui.nativeMissing
    LaunchedEffect(waitingNetwork) {
        if (!waitingNetwork) {
            slowNetBytesPerSec = null
            return@LaunchedEffect
        }
        val meter = PlayerSpeedMeter()
        val startedAt = System.currentTimeMillis()
        while (true) {
            val bytes = controller.pollSourceReadBytes()
            val now = System.currentTimeMillis()
            if (bytes != null) {
                val bps = meter.record(now, bytes)
                if (now - startedAt >= PlayerSpeedMeter.BUFFERING_DELAY_MS && bps != null) {
                    slowNetBytesPerSec = bps
                }
            }
            delay(100L)
        }
    }

    // Hide subtitles during bar scrub drag so the floating preview card stays uncluttered
    LaunchedEffect(isScrubbingBar) {
        controller.setSubtitlesHidden(isScrubbingBar)
    }

    // Auto-hide controls after 3s of inactivity
    LaunchedEffect(controlsVisible, ui.paused, ui.status, openPanel, infoCardOpen, locked, gestureSeekMs, isScrubbingBar) {
        val canHide = PlayerChromeConditions.canAutoHide(
            paused = ui.paused,
            ended = ui.isEnded,
            loading = ui.isLoading,
            scrubbing = gestureSeekMs != null || scrubCoalescer.isScrubbing || isScrubbingBar,
            panelOpen = openPanel != null || infoCardOpen,
            hasError = ui.errorMessage != null || ui.nativeMissing,
            locked = locked,
        )
        if (controlsVisible && canHide) {
            delay(3_000L)
            controlsVisible = false
        }
    }

    // Auto-hide unlock pill
    LaunchedEffect(unlockPillVisible) {
        if (unlockPillVisible) {
            delay(2_500L)
            unlockPillVisible = false
        }
    }

    // Auto-clear transient HUD text
    LaunchedEffect(hudText) {
        if (hudText != null && holdRate == null && gestureSeekMs == null) {
            delay(1_100L)
            hudText = null
        }
    }

    // Event-driven gesture deadline waiter (zero wakeups while idle)
    LaunchedEffect(gestureDeadlineSignal) {
        while (true) {
            val deadline = gestureMachine.nextDeadlineSec ?: break
            val nowSec = System.nanoTime() / 1_000_000_000.0
            val waitMs = ((deadline - nowSec) * 1000.0).roundToLong()
            if (waitMs > 0L) {
                delay(waitMs)
            }
            val fireSec = System.nanoTime() / 1_000_000_000.0
            gestureMachine.tick(fireSec).forEach { action ->
                when (action) {
                    PlayerGestureMachine.Action.HideControls -> {
                        controlsVisible = false
                        infoCardOpen = false
                    }
                    is PlayerGestureMachine.Action.HoldBegan -> {
                        holdRate = action.rate
                        controller.setSpeed(action.rate)
                    }
                    else -> Unit
                }
            }
        }
    }

    fun dispatchGestureAction(action: PlayerGestureMachine.Action) {
        when (action) {
            PlayerGestureMachine.Action.ShowControls -> controlsVisible = true
            PlayerGestureMachine.Action.HideControls -> {
                controlsVisible = false
                infoCardOpen = false
            }
            PlayerGestureMachine.Action.TogglePlayPause -> controller.togglePlayPause()
            is PlayerGestureMachine.Action.Skip -> {
                controller.seekRelative(action.seconds * 1_000L)
                val sign = if (action.seconds > 0) "+" else "-"
                hudText = "$sign${action.total}s"
            }
            is PlayerGestureMachine.Action.HoldBegan -> {
                holdRate = action.rate
                controller.setSpeed(action.rate)
            }
            is PlayerGestureMachine.Action.HoldEnded -> {
                holdRate = null
                controller.setSpeed(action.restore)
            }
            is PlayerGestureMachine.Action.SeekMoved -> {
                gestureSeekMs = action.targetMs
                val sign = if (action.offsetMs >= 0L) "+" else "-"
                hudText = "${formatClock(action.targetMs / 1000L)} ($sign${abs(action.offsetMs / 1000L)}s)"
                controller.previewAt(action.targetMs)
            }
            is PlayerGestureMachine.Action.SeekEnded -> {
                gestureSeekMs = null
                hudText = null
                controller.previewEnd()
                controller.seekTo(action.targetMs, exact = true)
            }
            PlayerGestureMachine.Action.SeekCancelled -> {
                gestureSeekMs = null
                hudText = null
                controller.previewEnd()
                scrubCoalescer.cancel()
            }
            PlayerGestureMachine.Action.BrightnessBegan -> {
                val cur = activity?.window?.attributes?.screenBrightness ?: -1f
                gestureStartBrightness = if (cur in 0f..1f) cur else 0.5f
            }
            is PlayerGestureMachine.Action.Brightness -> {
                val next = (gestureStartBrightness + action.delta.toFloat()).coerceIn(0.02f, 1f)
                activity?.window?.let { w ->
                    w.attributes = w.attributes.apply { screenBrightness = next }
                }
                hudText = "${context.getString(R.string.player_brightness)} ${(next * 100).roundToInt()}%"
            }
            PlayerGestureMachine.Action.VolumeBegan -> {
                val max = audioManager?.getStreamMaxVolume(AudioManager.STREAM_MUSIC) ?: 15
                val cur = audioManager?.getStreamVolume(AudioManager.STREAM_MUSIC) ?: (max / 2)
                gestureStartVolume = if (max > 0) cur.toFloat() / max.toFloat() else 0.5f
            }
            is PlayerGestureMachine.Action.Volume -> {
                val next = (gestureStartVolume + action.delta.toFloat()).coerceIn(0f, 1f)
                val max = audioManager?.getStreamMaxVolume(AudioManager.STREAM_MUSIC) ?: 15
                audioManager?.setStreamVolume(AudioManager.STREAM_MUSIC, (next * max).roundToInt(), 0)
                hudText = "${context.getString(R.string.player_volume)} ${(next * 100).roundToInt()}%"
            }
            PlayerGestureMachine.Action.RevealUnlock -> {
                unlockPillVisible = true
            }
        }
    }

    CompositionLocalProvider(LocalVeloxColors provides VeloxDarkColors) {
        SystemBarAppearance(darkBackground = true)
        val colors = LocalVeloxColors.current
        val headline = remember(ui.videoWidth, ui.videoHeight, ui.videoHdr, ui.hasAtmos, fmt) {
            PlayerTrackFormatter.headline(ui.videoWidth, ui.videoHeight, ui.videoHdr, ui.hasAtmos, fmt)
        }

        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black)
                .onSizeChanged { surfaceSize = it },
        ) {
            // libmpv SurfaceView (positioned with subtitle strip / panel-raised bounds in portrait)
            val surfaceModifier = if (uprightLayout != null) {
                Modifier
                    .offset(x = uprightLayout.layer.x.dp, y = uprightLayout.layer.y.dp)
                    .size(width = uprightLayout.layer.width.dp, height = uprightLayout.layer.height.dp)
            } else {
                Modifier.fillMaxSize()
            }
            AndroidView(
                factory = { ctx ->
                    SurfaceView(ctx).apply {
                        holder.addCallback(
                            object : SurfaceHolder.Callback {
                                override fun surfaceCreated(holder: SurfaceHolder) {
                                    controller.attachSurface(holder.surface)
                                }

                                override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

                                override fun surfaceDestroyed(holder: SurfaceHolder) {
                                    controller.detachSurface(holder.surface)
                                }
                            },
                        )
                    }
                },
                modifier = surfaceModifier,
            )

            // Gesture surface layer (single-finger gestures + 2-finger pinch-to-fill/fit)
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .pointerInput(Unit) {
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false)
                            val nowSec = System.nanoTime() / 1_000_000_000.0
                            val posSnapshot = controller.position.value
                            val uiSnapshot = controller.uiState.value
                            val size = latestSurfaceSize
                            val ctx = PlayerGestureMachine.Context(
                                width = size.width.toDouble().coerceAtLeast(1.0),
                                height = size.height.toDouble().coerceAtLeast(1.0),
                                durationMs = posSnapshot.durationMs,
                                positionMs = posSnapshot.positionMs,
                                rate = uiSnapshot.speed,
                                controlsVisible = latestControlsVisible,
                                locked = latestLocked,
                            )
                            gestureMachine.down(
                                PlayerGestureMachine.Point(down.position.x.toDouble(), down.position.y.toDouble()),
                                nowSec,
                                ctx,
                            ).forEach(::dispatchGestureAction)
                            if (gestureMachine.nextDeadlineSec != null) gestureDeadlineSignal++

                            var released = false
                            var pinching = false
                            var pinchZoom = 1f
                            var pinchFired = false
                            while (!released) {
                                val event = awaitPointerEvent()
                                val pressedCount = event.changes.count { it.pressed }
                                if (pressedCount >= 2) {
                                    if (!pinching) {
                                        pinching = true
                                        pinchZoom = 1f
                                        pinchFired = false
                                        gestureMachine.cancel().forEach(::dispatchGestureAction)
                                    }
                                    if (!latestLocked && !pinchFired) {
                                        pinchZoom *= event.calculateZoom()
                                        PictureRules.pinched(pinchZoom)?.let { targetFit ->
                                            pinchFired = true
                                            controller.setFit(targetFit)
                                            hudText = context.getString(fitLabelRes(targetFit))
                                        }
                                    }
                                    event.changes.forEach { it.consume() }
                                    continue
                                }
                                if (pinching) {
                                    if (pressedCount == 0) released = true
                                    continue
                                }
                                val change = event.changes.firstOrNull { it.id == down.id }
                                val tSec = System.nanoTime() / 1_000_000_000.0
                                if (change == null) {
                                    gestureMachine.cancel().forEach(::dispatchGestureAction)
                                    released = true
                                } else if (!change.pressed) {
                                    gestureMachine.up(
                                        PlayerGestureMachine.Point(change.position.x.toDouble(), change.position.y.toDouble()),
                                        tSec,
                                    ).forEach(::dispatchGestureAction)
                                    released = true
                                } else {
                                    gestureMachine.move(
                                        PlayerGestureMachine.Point(change.position.x.toDouble(), change.position.y.toDouble()),
                                        tSec,
                                    ).forEach(::dispatchGestureAction)
                                }
                                if (gestureMachine.nextDeadlineSec != null) gestureDeadlineSignal++
                            }
                        }
                    },
            )

            // Network lost banner
            ui.connectionLostSec?.let { bufferedSec ->
                GlassCard(
                    strong = true,
                    shape = RoundedCornerShape(VeloxRadii.pill),
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .statusBarsPadding()
                        .padding(top = 14.dp),
                ) {
                    Text(
                        text = stringResource(R.string.player_lost_connection, bufferedSec),
                        color = colors.lp,
                        style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                }
            }

            // Hold-2x or Gesture HUD pill
            val activeHud = holdRate?.let { stringResource(R.string.player_hold_speed, SpeedScale.formatRate(it)) } ?: hudText
            if (activeHud != null && !isScrubbingBar) {
                GlassCard(
                    strong = true,
                    shape = RoundedCornerShape(VeloxRadii.pill),
                    modifier = Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 64.dp),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (holdRate != null) {
                            Icon(Icons.Default.FastForward, null, tint = colors.lp, modifier = Modifier.size(18.dp))
                        }
                        Text(activeHud, color = colors.tx, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    }
                }
            }

            // Floating preview thumbnail during swipe-seek on video surface
            if (gestureSeekMs != null && !isScrubbingBar) {
                val swipePreview by controller.previewFrame.collectAsStateWithLifecycle()
                if (swipePreview != null) {
                    PlayerScrubPreviewCard(
                        frame = swipePreview,
                        targetMs = gestureSeekMs ?: 0L,
                        chapterTitle = chapterAt(ui.chapters, gestureSeekMs ?: 0L),
                        snapped = false,
                        speed = ScrubSpeed.Full,
                        pictureRotation = ui.picture.shape.normalizedRotation,
                        modifier = Modifier
                            .align(Alignment.Center)
                            .padding(bottom = 110.dp),
                    )
                }
            }

            // Standalone center spinner only when controls are hidden (when visible, Play button renders busy state inline)
            if ((ui.isLoading || ui.isReconnecting) && ui.errorMessage == null && !ui.nativeMissing && !showingControls) {
                Column(
                    modifier = Modifier.align(Alignment.Center),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    CircularProgressIndicator(color = colors.lp, trackColor = Color.White.copy(alpha = 0.2f))
                    if (ui.isReconnecting) {
                        Text(stringResource(R.string.player_reconnecting), color = Color.White, style = VeloxType.small)
                    } else if (slowNetBytesPerSec != null) {
                        SlowNetworkCapsule(bytesPerSec = slowNetBytesPerSec!!)
                    }
                }
            }

            // Slow network speed capsule when controls are visible (placed neatly below center transport)
            if (showingControls && !isScrubbingBar && slowNetBytesPerSec != null) {
                SlowNetworkCapsule(
                    bytesPerSec = slowNetBytesPerSec!!,
                    modifier = Modifier
                        .align(Alignment.Center)
                        .padding(top = 116.dp),
                )
            }

            // Screen lock unlock button
            if (locked && unlockPillVisible) {
                GlassCard(
                    strong = true,
                    shape = RoundedCornerShape(VeloxRadii.pill),
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .padding(bottom = 32.dp)
                        .clickable(role = Role.Button) {
                            locked = false
                            unlockPillVisible = false
                            controlsVisible = true
                        },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 18.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Default.LockOpen, null, tint = colors.lp, modifier = Modifier.size(18.dp))
                        Text(stringResource(R.string.player_unlock), color = colors.tx, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    }
                }
            }

            // Main Controls Overlay
            if (showingControls) {
                val shadeLayout = when {
                    isPhoneUpright -> SubtitleShade.Layout.Upright
                    !isPhone -> SubtitleShade.Layout.Pad
                    else -> SubtitleShade.Layout.Sideways
                }
                val shadeFoot = if (ui.activeSubtitleTrackId != null) subtitleControlsClearanceDp else null
                val scrimBrush = remember(shadeLayout, shadeFoot, config.screenHeightDp) {
                    val stops = SubtitleShade.stops(
                        height = config.screenHeightDp.toFloat(),
                        foot = shadeFoot,
                        layout = shadeLayout,
                    )
                    Brush.verticalGradient(
                        colorStops = stops.map { it.location to Color.Black.copy(alpha = it.opacity) }.toTypedArray(),
                    )
                }
                val chapterStarts = remember(ui.chapters) { ui.chapters.map { it.startMs } }
                val badgeList = details?.badges.orEmpty()
                val qualityOutput = details?.effectiveQualityOutput(screenShowsHdr, ui.picture.general.hdrPassthrough)
                val toggleInfoCard: () -> Unit = {
                    infoCardOpen = !infoCardOpen
                    if (infoCardOpen) openPanel = null
                }
                val lockPlayer: () -> Unit = {
                    locked = true
                    controlsVisible = false
                    openPanel = null
                    infoCardOpen = false
                    unlockPillVisible = true
                }
                val onTogglePanel: (PlayerPanelTab) -> Unit = { tab ->
                    val next = if (openPanel == tab) null else tab
                    openPanel = next
                    if (next != null) infoCardOpen = false
                }
                val onCycleFit: () -> Unit = {
                    val next = controller.cycleFit()
                    hudText = context.getString(fitLabelRes(next))
                }

                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .background(scrimBrush),
                ) {
                    if (isPhoneUpright) {
                        // Phone Portrait Top Bar: Close + Lock only
                        if (!isScrubbingBar) {
                            Row(
                                modifier = Modifier
                                    .align(Alignment.TopStart)
                                    .fillMaxWidth()
                                    .statusBarsPadding()
                                    .padding(horizontal = 16.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                BackButton(onClick = onClose)
                                Spacer(Modifier.weight(1f))
                                CircleIconButton(
                                    icon = Icons.Default.Lock,
                                    contentDescription = stringResource(R.string.player_lock),
                                    onClick = lockPlayer,
                                )
                            }
                        }

                        // Phone Portrait Thumb-Reachable Lower Controls
                        Column(
                            modifier = Modifier
                                .align(Alignment.BottomStart)
                                .fillMaxWidth()
                                .bottomControlsInsets(),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (!isScrubbingBar) {
                                // Heading: Title + tappable QualityBadges + Turn button
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.Top,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Text(
                                            text = ui.title,
                                            color = Color.White,
                                            style = VeloxType.sectionTitle.copy(fontSize = 20.sp, fontWeight = FontWeight.Bold),
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        if (badgeList.isNotEmpty()) {
                                            QualityBadges(
                                                badges = badgeList,
                                                size = QualityBadgeSize.Medium,
                                                surface = QualityBadgeSurface.Artwork,
                                                output = qualityOutput,
                                                modifier = Modifier.clickable(
                                                    role = Role.Button,
                                                    onClickLabel = stringResource(
                                                        if (infoCardOpen) R.string.player_tag_close else R.string.player_tag_open,
                                                    ),
                                                    onClick = toggleInfoCard,
                                                ),
                                            )
                                        } else if (headline != null) {
                                            Text(
                                                text = headline,
                                                color = colors.lp,
                                                style = VeloxType.micro,
                                                maxLines = 1,
                                                modifier = Modifier.clickable(enabled = details != null, role = Role.Button, onClick = toggleInfoCard),
                                            )
                                        }
                                    }
                                    CircleIconButton(
                                        icon = Icons.Default.ScreenRotation,
                                        contentDescription = stringResource(R.string.player_turn_sideways),
                                        onClick = onTurnPressed,
                                    )
                                }
                            }

                            // Timeline bar + Scrub preview card
                            PlayerBottomTimelineSection(
                                controller = controller,
                                gestureSeekMs = gestureSeekMs,
                                chapters = ui.chapters,
                                chapterStarts = chapterStarts,
                                pictureRotation = ui.picture.shape.normalizedRotation,
                                fit = ui.picture.general.fit,
                                speed = ui.speed,
                                openPanel = openPanel,
                                showActionChips = false,
                                onScrubbingChanged = { scrubbing ->
                                    isScrubbingBar = scrubbing
                                    if (scrubbing) {
                                        openPanel = null
                                        infoCardOpen = false
                                    }
                                },
                                onCycleFit = onCycleFit,
                                onTogglePanel = onTogglePanel,
                                modifier = Modifier.fillMaxWidth(),
                            )

                            if (!isScrubbingBar) {
                                // Thumb Transport row
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp),
                                    horizontalArrangement = Arrangement.spacedBy(22.dp, Alignment.CenterHorizontally),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (ui.hasPrevious) {
                                        CircleIconButton(
                                            icon = Icons.Default.SkipPrevious,
                                            contentDescription = stringResource(R.string.player_previous),
                                            onClick = controller::previousItem,
                                        )
                                    }
                                    CircleIconButton(
                                        icon = Icons.Default.Replay10,
                                        contentDescription = "-10s",
                                        onClick = { controller.seekRelative(-10_000L) },
                                        size = 52.dp,
                                    )
                                    PlayerPlayCenterButton(ui = ui, size = 72.dp, onClick = controller::togglePlayPause)
                                    CircleIconButton(
                                        icon = Icons.Default.Forward30,
                                        contentDescription = "+30s",
                                        onClick = { controller.seekRelative(30_000L) },
                                        size = 52.dp,
                                    )
                                    if (ui.hasNext) {
                                        CircleIconButton(
                                            icon = Icons.Default.SkipNext,
                                            contentDescription = stringResource(R.string.player_next),
                                            onClick = controller::nextItem,
                                        )
                                    }
                                }

                                // Bottom Glass Action Bar
                                GlassCard(
                                    strong = true,
                                    shape = RoundedCornerShape(VeloxRadii.pill),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .horizontalScroll(rememberScrollState())
                                            .padding(horizontal = 8.dp, vertical = 6.dp),
                                        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        PlayerPanelChip(
                                            icon = Icons.Default.Subtitles,
                                            label = stringResource(R.string.player_subtitles),
                                            active = openPanel == PlayerPanelTab.Subtitles,
                                            onClick = { onTogglePanel(PlayerPanelTab.Subtitles) },
                                        )
                                        PlayerPanelChip(
                                            icon = Icons.Default.Audiotrack,
                                            label = stringResource(R.string.player_audio),
                                            active = openPanel == PlayerPanelTab.Audio,
                                            onClick = { onTogglePanel(PlayerPanelTab.Audio) },
                                        )
                                        PlayerPanelChip(
                                            icon = Icons.Default.AspectRatio,
                                            label = stringResource(fitLabelRes(ui.picture.general.fit)),
                                            active = false,
                                            onClick = onCycleFit,
                                        )
                                        if (ui.chapters.isNotEmpty()) {
                                            PlayerPanelChip(
                                                icon = Icons.Default.List,
                                                label = stringResource(R.string.player_chapters),
                                                active = openPanel == PlayerPanelTab.Chapters,
                                                onClick = { onTogglePanel(PlayerPanelTab.Chapters) },
                                            )
                                        }
                                        PlayerPanelChip(
                                            icon = Icons.Default.Speed,
                                            label = "${SpeedScale.formatRate(ui.speed)}×",
                                            active = openPanel == PlayerPanelTab.Speed,
                                            onClick = { onTogglePanel(PlayerPanelTab.Speed) },
                                        )
                                        PlayerPanelChip(
                                            icon = Icons.Default.Tune,
                                            label = stringResource(R.string.player_tab_picture),
                                            active = openPanel == PlayerPanelTab.Picture,
                                            onClick = { onTogglePanel(PlayerPanelTab.Picture) },
                                        )
                                    }
                                }
                            }
                        }
                    } else {
                        // Sideways / Tablet Top Bar (hidden during timeline bar scrub so preview picture has clean view)
                        if (!isScrubbingBar) {
                            Row(
                                modifier = Modifier
                                    .align(Alignment.TopStart)
                                    .fillMaxWidth()
                                    .statusBarsPadding()
                                    .padding(horizontal = 16.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                BackButton(onClick = onClose)
                                Column(Modifier.weight(1f)) {
                                    Text(
                                        text = ui.title,
                                        color = Color.White,
                                        style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold),
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    if (badgeList.isNotEmpty()) {
                                        QualityBadges(
                                            badges = badgeList,
                                            size = QualityBadgeSize.Medium,
                                            surface = QualityBadgeSurface.Artwork,
                                            output = qualityOutput,
                                            modifier = Modifier
                                                .padding(top = 4.dp)
                                                .clickable(
                                                    role = Role.Button,
                                                    onClickLabel = stringResource(
                                                        if (infoCardOpen) R.string.player_tag_close else R.string.player_tag_open,
                                                    ),
                                                    onClick = toggleInfoCard,
                                                ),
                                        )
                                    } else if (headline != null) {
                                        Text(
                                            text = headline,
                                            color = colors.lp,
                                            style = VeloxType.micro,
                                            maxLines = 1,
                                            modifier = Modifier.clickable(enabled = details != null, role = Role.Button, onClick = toggleInfoCard),
                                        )
                                    }
                                }
                                if (isPhone) {
                                    CircleIconButton(
                                        icon = Icons.Default.ScreenRotation,
                                        contentDescription = stringResource(R.string.player_turn_upright),
                                        onClick = onTurnPressed,
                                    )
                                }
                                CircleIconButton(
                                    icon = Icons.Default.Lock,
                                    contentDescription = stringResource(R.string.player_lock),
                                    onClick = lockPlayer,
                                )
                            }
                        }

                        // Center Transport (hidden during timeline scrub; keeps middle Play button tappable while buffering)
                        if (!isScrubbingBar) {
                            Row(
                                modifier = Modifier.align(Alignment.Center),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(26.dp),
                            ) {
                                if (ui.hasPrevious) {
                                    CircleIconButton(
                                        icon = Icons.Default.SkipPrevious,
                                        contentDescription = stringResource(R.string.player_previous),
                                        onClick = controller::previousItem,
                                    )
                                }
                                CircleIconButton(
                                    icon = Icons.Default.Replay10,
                                    contentDescription = "-10s",
                                    onClick = { controller.seekRelative(-10_000L) },
                                    size = 52.dp,
                                )
                                PlayerPlayCenterButton(ui = ui, size = 68.dp, onClick = controller::togglePlayPause)
                                CircleIconButton(
                                    icon = Icons.Default.Forward30,
                                    contentDescription = "+30s",
                                    onClick = { controller.seekRelative(30_000L) },
                                    size = 52.dp,
                                )
                                if (ui.hasNext) {
                                    CircleIconButton(
                                        icon = Icons.Default.SkipNext,
                                        contentDescription = stringResource(R.string.player_next),
                                        onClick = controller::nextItem,
                                    )
                                }
                            }
                        }

                        // Bottom Timeline & Panel triggers (isolated position & preview collector)
                        PlayerBottomTimelineSection(
                            controller = controller,
                            gestureSeekMs = gestureSeekMs,
                            chapters = ui.chapters,
                            chapterStarts = chapterStarts,
                            pictureRotation = ui.picture.shape.normalizedRotation,
                            fit = ui.picture.general.fit,
                            speed = ui.speed,
                            openPanel = openPanel,
                            showActionChips = true,
                            onScrubbingChanged = { scrubbing ->
                                isScrubbingBar = scrubbing
                                if (scrubbing) {
                                    openPanel = null
                                    infoCardOpen = false
                                }
                            },
                            onCycleFit = onCycleFit,
                            onTogglePanel = onTogglePanel,
                            modifier = Modifier
                                .align(Alignment.BottomStart)
                                .fillMaxWidth()
                                .bottomControlsInsets(),
                        )
                    }
                }
            }

            // File Information Card (anchored under top-bar badges on landscape, centered above controls on phone portrait)
            val currentDetails = details
            if (infoCardOpen && currentDetails != null && showingControls && !isScrubbingBar) {
                PlayerInfoCard(
                    details = currentDetails,
                    bitrateHistory = bitrateHistory,
                    screenShowsHdr = screenShowsHdr,
                    hdrPassthrough = ui.picture.general.hdrPassthrough,
                    hasAtmos = ui.hasAtmos,
                    onDismiss = { infoCardOpen = false },
                    modifier = if (isPhoneUpright) {
                        Modifier
                            .align(Alignment.Center)
                            .padding(horizontal = 16.dp, vertical = 24.dp)
                    } else {
                        Modifier
                            .align(Alignment.TopStart)
                            .statusBarsPadding()
                            .padding(start = 16.dp, top = 74.dp, end = 16.dp, bottom = 16.dp)
                    },
                )
            }

            // Panel (Bottom Sheet in Portrait on Phone/Tablet; Side Drawer in Landscape)
            openPanel?.let { panel ->
                val panelTopDp = uprightLayout?.panelTop
                val sheetMode = isUpright && panelTopDp != null
                PlayerPanelDrawer(
                    tab = panel,
                    ui = ui,
                    screenShowsHdr = screenShowsHdr,
                    sheetMode = sheetMode,
                    twoColumns = isPadUpright,
                    onSelectTab = { openPanel = it },
                    onDismiss = { openPanel = null },
                    onSetFit = controller::setFit,
                    onSetAspect = controller::setAspect,
                    onRotate = { controller.rotateClockwise() },
                    onUpdateColour = controller::updateColour,
                    onResetColour = controller::resetColour,
                    onSetHdrPassthrough = controller::setHdrPassthrough,
                    onSetDeinterlace = controller::setDeinterlace,
                    onSetHardwareDecoding = controller::setHardwareDecoding,
                    onSetCropBars = controller::setCropBars,
                    onSelectAudio = controller::selectAudioTrack,
                    onAudioDelay = controller::setAudioDelay,
                    onUpdateSound = controller::setSound,
                    onPickExternalAudio = { audioPicker.launch(arrayOf("audio/*")) },
                    onSelectPrimarySub = controller::selectSubtitleTrack,
                    onSelectSecondarySub = controller::selectSecondarySubtitle,
                    onSubtitleDelay = controller::setSubtitleDelay,
                    onUpdateSubtitleStyle = controller::setSubtitleStyle,
                    onJumpSubtitleLine = controller::jumpSubtitleLine,
                    onPickExternalSubtitle = { subtitlePicker.launch(arrayOf("*/*")) },
                    onSelectChapter = { idx -> controller.seekToChapter(idx); openPanel = null },
                    onSetSpeed = controller::setSpeed,
                    modifier = if (sheetMode) {
                        Modifier
                            .align(Alignment.TopStart)
                            .fillMaxSize()
                            .padding(top = panelTopDp!!.dp)
                    } else {
                        Modifier
                            .align(Alignment.CenterEnd)
                            .statusBarsPadding()
                            .navigationBarsPadding()
                            .padding(16.dp)
                    },
                )
            }

            // Error / Native Library Missing Overlay
            if (ui.nativeMissing || ui.errorMessage != null) {
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.88f))) {
                    BackButton(
                        onClick = onClose,
                        modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(16.dp),
                    )
                    Column(
                        modifier = Modifier
                            .align(Alignment.Center)
                            .widthIn(max = 420.dp)
                            .padding(24.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = ui.title.ifBlank { stringResource(R.string.player_error_title) },
                            color = Color.White,
                            style = VeloxType.sectionTitle,
                        )
                        Text(
                            text = if (ui.nativeMissing) stringResource(R.string.player_error_mpv_missing)
                            else ui.errorMessage ?: stringResource(R.string.player_error_title),
                            color = colors.t2,
                            style = VeloxType.body,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            if (ui.canRetry && !ui.nativeMissing) {
                                Box(
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(VeloxRadii.pill))
                                        .background(colors.lp)
                                        .clickable(onClick = controller::retry)
                                        .padding(horizontal = 22.dp, vertical = 10.dp),
                                ) {
                                    Text(stringResource(R.string.retry), color = PlayInk, style = VeloxType.button)
                                }
                            }
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(VeloxRadii.pill))
                                    .background(colors.sf)
                                    .clickable(onClick = onClose)
                                    .padding(horizontal = 22.dp, vertical = 10.dp),
                            ) {
                                Text(stringResource(R.string.cd_close), color = Color.White, style = VeloxType.button)
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun fitLabelRes(fit: PictureFit): Int = when (fit) {
    PictureFit.Fit -> R.string.player_fit_fit
    PictureFit.Fill -> R.string.player_fit_fill
    PictureFit.Stretch -> R.string.player_fit_stretch
}

private fun chapterAt(chapters: List<PlayerChapterItem>, positionMs: Long): String? {
    if (chapters.isEmpty()) return null
    var matched: String? = null
    for (ch in chapters) {
        if (ch.startMs <= positionMs) matched = ch.title else break
    }
    return matched
}

@Composable
private fun SlowNetworkCapsule(
    bytesPerSec: Long,
    modifier: Modifier = Modifier,
) {
    val label = stringResource(R.string.player_net_buffering, PlayerSpeedMeter.formatSpeed(bytesPerSec))
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(VeloxRadii.pill))
            .background(Color.Black.copy(alpha = 0.68f))
            .border(0.5.dp, Color.White.copy(alpha = 0.16f), RoundedCornerShape(VeloxRadii.pill))
            .padding(horizontal = 14.dp, vertical = 7.dp),
    ) {
        Text(
            text = label,
            color = Color.White.copy(alpha = 0.92f),
            style = VeloxType.micro.copy(fontWeight = FontWeight.Medium),
        )
    }
}

@Composable
private fun PlayerScrubPreviewCard(
    frame: PreviewFrameState?,
    targetMs: Long,
    chapterTitle: String?,
    snapped: Boolean,
    speed: ScrubSpeed,
    pictureRotation: Int,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = modifier,
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (frame != null) {
            val imageBitmap = remember(frame.bitmap) { frame.bitmap.asImageBitmap() }
            Box(
                modifier = Modifier
                    .size(width = 176.dp, height = 99.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(Color.Black)
                    .border(1.5.dp, Color.White.copy(alpha = 0.78f), RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Image(
                    bitmap = imageBitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer { rotationZ = pictureRotation.toFloat() },
                )
            }
        }
        Column(
            modifier = Modifier
                .clip(RoundedCornerShape(10.dp))
                .background(Color.Black.copy(alpha = 0.74f))
                .padding(horizontal = 10.dp, vertical = 5.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = formatClock(targetMs / 1000L),
                color = Color.White,
                style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
            )
            val subline = when {
                snapped -> stringResource(R.string.player_scrub_original)
                !chapterTitle.isNullOrBlank() -> chapterTitle
                else -> null
            }
            if (subline != null) {
                Text(
                    text = subline,
                    color = Color.White.copy(alpha = 0.78f),
                    style = VeloxType.micro,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.widthIn(max = 180.dp),
                )
            }
            if (speed != ScrubSpeed.Full) {
                Text(
                    text = stringResource(R.string.player_scrub_speed, speed.label),
                    color = colors.lp,
                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                )
            }
        }
    }
}

@Composable
private fun PlayerPlayCenterButton(
    ui: PlayerUiState,
    size: androidx.compose.ui.unit.Dp,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .size(size)
            .clip(CircleShape)
            .background(Color.White.copy(alpha = 0.92f))
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        if (ui.isLoading || ui.isReconnecting) {
            CircularProgressIndicator(
                color = Color.Black,
                trackColor = Color.Black.copy(alpha = 0.18f),
                strokeWidth = 3.dp,
                modifier = Modifier.size(30.dp),
            )
        } else {
            Icon(
                imageVector = when {
                    ui.isEnded -> Icons.Default.Replay
                    ui.paused || ui.status == FfiPlaybackStatus.IDLE -> Icons.Default.PlayArrow
                    else -> Icons.Default.Pause
                },
                contentDescription = stringResource(R.string.cd_play),
                tint = Color.Black,
                modifier = Modifier.size(34.dp),
            )
        }
    }
}

@Composable
private fun PlayerBottomTimelineSection(
    controller: PlayerController,
    gestureSeekMs: Long?,
    chapters: List<PlayerChapterItem>,
    chapterStarts: List<Long>,
    pictureRotation: Int,
    fit: PictureFit,
    speed: Double,
    openPanel: PlayerPanelTab?,
    showActionChips: Boolean = true,
    onScrubbingChanged: (Boolean) -> Unit,
    onCycleFit: () -> Unit,
    onTogglePanel: (PlayerPanelTab) -> Unit,
    modifier: Modifier = Modifier,
) {
    val position by controller.position.collectAsStateWithLifecycle()
    val previewFrame by controller.previewFrame.collectAsStateWithLifecycle()

    var scrubActive by remember { mutableStateOf(false) }
    var scrubTargetMs by remember { mutableLongStateOf(0L) }
    var scrubFraction by remember { mutableFloatStateOf(0f) }
    var scrubSpeed by remember { mutableStateOf(ScrubSpeed.Full) }
    var scrubSnapped by remember { mutableStateOf(true) }

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (scrubActive) {
            val density = LocalDensity.current
            BoxWithConstraints(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 2.dp),
            ) {
                val maxW = with(density) { maxWidth.toPx() }
                val cardW = with(density) { 180.dp.toPx() }
                val offsetX = (scrubFraction * maxW - cardW / 2f)
                    .coerceIn(0f, (maxW - cardW).coerceAtLeast(0f))
                    .roundToInt()
                PlayerScrubPreviewCard(
                    frame = previewFrame,
                    targetMs = scrubTargetMs,
                    chapterTitle = chapterAt(chapters, scrubTargetMs),
                    snapped = scrubSnapped,
                    speed = scrubSpeed,
                    pictureRotation = pictureRotation,
                    modifier = Modifier.offset { IntOffset(offsetX, 0) },
                )
            }
        }
        PlayerTimelineBar(
            position = position,
            overridePositionMs = if (scrubActive) scrubTargetMs else gestureSeekMs,
            chapters = chapterStarts,
            onTapSeek = { ms -> controller.seekTo(ms, exact = true) },
            onScrubStart = { targetMs, fraction ->
                scrubActive = true
                scrubTargetMs = targetMs
                scrubFraction = fraction
                scrubSpeed = ScrubSpeed.Full
                scrubSnapped = true
                onScrubbingChanged(true)
                controller.previewAt(targetMs)
            },
            onScrubMove = { targetMs, fraction, spd, snapped ->
                scrubTargetMs = targetMs
                scrubFraction = fraction
                scrubSpeed = spd
                scrubSnapped = snapped
                controller.previewAt(targetMs)
            },
            onScrubEnd = { seekTargetMs ->
                scrubActive = false
                scrubSpeed = ScrubSpeed.Full
                onScrubbingChanged(false)
                controller.previewEnd()
                if (seekTargetMs != null) {
                    controller.seekTo(seekTargetMs, exact = true)
                }
            },
            onScrubCancel = {
                scrubActive = false
                scrubSpeed = ScrubSpeed.Full
                onScrubbingChanged(false)
                controller.previewEnd()
            },
        )
        if (!scrubActive) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val shownPos = gestureSeekMs ?: position.positionMs
                if (showActionChips) {
                    Text(
                        text = "${formatClock(shownPos / 1000L)} / ${formatClock(position.durationMs / 1000L)}",
                        color = Color.White.copy(alpha = 0.85f),
                        style = VeloxType.micro,
                    )
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        PlayerPanelChip(
                            icon = Icons.Default.AspectRatio,
                            label = stringResource(fitLabelRes(fit)),
                            active = false,
                            onClick = onCycleFit,
                        )
                        PlayerPanelChip(
                            icon = Icons.Default.Tune,
                            label = stringResource(R.string.player_tab_picture),
                            active = openPanel == PlayerPanelTab.Picture,
                            onClick = { onTogglePanel(PlayerPanelTab.Picture) },
                        )
                        PlayerPanelChip(
                            icon = Icons.Default.Audiotrack,
                            label = stringResource(R.string.player_audio),
                            active = openPanel == PlayerPanelTab.Audio,
                            onClick = { onTogglePanel(PlayerPanelTab.Audio) },
                        )
                        PlayerPanelChip(
                            icon = Icons.Default.Subtitles,
                            label = stringResource(R.string.player_subtitles),
                            active = openPanel == PlayerPanelTab.Subtitles,
                            onClick = { onTogglePanel(PlayerPanelTab.Subtitles) },
                        )
                        if (chapters.isNotEmpty()) {
                            PlayerPanelChip(
                                icon = Icons.Default.List,
                                label = stringResource(R.string.player_chapters),
                                active = openPanel == PlayerPanelTab.Chapters,
                                onClick = { onTogglePanel(PlayerPanelTab.Chapters) },
                            )
                        }
                        PlayerPanelChip(
                            icon = Icons.Default.Speed,
                            label = "${SpeedScale.formatRate(speed)}×",
                            active = openPanel == PlayerPanelTab.Speed,
                            onClick = { onTogglePanel(PlayerPanelTab.Speed) },
                        )
                    }
                } else {
                    Text(
                        text = formatClock(shownPos / 1000L),
                        color = Color.White.copy(alpha = 0.85f),
                        style = VeloxType.micro,
                    )
                    Text(
                        text = formatClock(position.durationMs / 1000L),
                        color = Color.White.copy(alpha = 0.65f),
                        style = VeloxType.micro,
                    )
                }
            }
        }
    }
}

/**
 * Keeps the bottom controls, the seek bar among them, clear of the back gesture
 * strips, the camera cutout and a navigation bar at the side or bottom.
 */
@Composable
private fun Modifier.bottomControlsInsets(): Modifier {
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val insets = listOf(WindowInsets.systemGestures, WindowInsets.displayCutout, WindowInsets.navigationBars)
    val base = with(density) { 20.dp.toPx() }
    val clearance = with(density) { 8.dp.toPx() }
    val left = bottomControlsMargin(base, clearance, *FloatArray(insets.size) { insets[it].getLeft(density, direction).toFloat() })
    val right = bottomControlsMargin(base, clearance, *FloatArray(insets.size) { insets[it].getRight(density, direction).toFloat() })
    return windowInsetsPadding(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom))
        .absolutePadding(
            left = with(density) { left.toDp() },
            top = 14.dp,
            right = with(density) { right.toDp() },
            bottom = 14.dp,
        )
}

@Composable
private fun PlayerTimelineBar(
    position: PlayerPositionState,
    overridePositionMs: Long?,
    chapters: List<Long>,
    onTapSeek: (Long) -> Unit,
    onScrubStart: (Long, Float) -> Unit,
    onScrubMove: (Long, Float, ScrubSpeed, Boolean) -> Unit,
    onScrubEnd: (Long?) -> Unit,
    onScrubCancel: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val density = LocalDensity.current.density
    val scrubDrag = remember { ScrubDrag() }
    var barWidthPx by remember { mutableFloatStateOf(1f) }
    val latestPosition by rememberUpdatedState(position)

    val duration = position.durationMs.coerceAtLeast(1L)
    val shownFraction = ((overridePositionMs ?: position.positionMs).toFloat() / duration.toFloat()).coerceIn(0f, 1f)
    val bufferedFraction = position.bufferedMs?.let { (it.toFloat() / duration.toFloat()).coerceIn(0f, 1f) } ?: 0f

    Box(
        modifier = Modifier
            .fillMaxWidth()
            // A drag that starts on the bar seeks; it is not a back gesture.
            .systemGestureExclusion()
            .height(48.dp)
            .onSizeChanged { barWidthPx = it.width.toFloat().coerceAtLeast(1f) }
            .pointerInput(duration, density) {
                val slopPx = viewConfiguration.touchSlop
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val downX = down.position.x
                    val downY = down.position.y
                    var dragging = false
                    var finished = false
                    while (!finished) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id }
                        if (change == null) {
                            if (dragging) {
                                scrubDrag.cancel()
                                onScrubCancel()
                            }
                            finished = true
                            continue
                        }
                        if (!change.pressed) {
                            if (dragging) {
                                onScrubEnd(scrubDrag.finish())
                            } else {
                                val f = (downX / barWidthPx).coerceIn(0f, 1f)
                                onTapSeek((f * duration).roundToLong())
                            }
                            change.consume()
                            finished = true
                            continue
                        }
                        if (!dragging) {
                            val dx = abs(change.position.x - downX)
                            val dy = abs(change.position.y - downY)
                            if (dx > slopPx || dy > slopPx) {
                                dragging = true
                                val startFrac = (downX / barWidthPx).coerceIn(0f, 1f)
                                val startMs = if (abs(startFrac - (latestPosition.positionMs.toFloat() / duration.toFloat())) < 0.06f) {
                                    latestPosition.positionMs
                                } else {
                                    (startFrac * duration).roundToLong()
                                }
                                scrubDrag.begin(
                                    x = downX,
                                    y = downY,
                                    startMs = startMs,
                                    durationMs = duration,
                                    barWidthPx = barWidthPx,
                                )
                                onScrubStart(scrubDrag.targetMs, scrubDrag.dragFraction)
                            }
                        }
                        if (dragging) {
                            val target = scrubDrag.move(change.position.x, change.position.y, density)
                            onScrubMove(target, scrubDrag.dragFraction, scrubDrag.speed, scrubDrag.snappedToOrigin)
                            change.consume()
                        }
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.fillMaxWidth().height(12.dp)) {
            val y = size.height / 2f
            val stroke = 4.dp.toPx()
            // Background track
            drawLine(Color.White.copy(alpha = 0.25f), Offset(0f, y), Offset(size.width, y), stroke, StrokeCap.Round)
            // Buffered track
            if (bufferedFraction > 0f) {
                drawLine(Color.White.copy(alpha = 0.45f), Offset(0f, y), Offset(size.width * bufferedFraction, y), stroke, StrokeCap.Round)
            }
            // Active progress
            drawLine(colors.lp, Offset(0f, y), Offset(size.width * shownFraction, y), stroke, StrokeCap.Round)
            // Chapter slit marks
            for (chMs in chapters) {
                if (chMs > 0L && chMs < duration) {
                    val x = size.width * (chMs.toFloat() / duration.toFloat())
                    drawLine(Color.Black.copy(alpha = 0.85f), Offset(x, y - stroke / 2f), Offset(x, y + stroke / 2f), 2.dp.toPx())
                }
            }
            // Thumb
            drawCircle(Color.White, radius = 6.dp.toPx(), center = Offset(size.width * shownFraction, y))
        }
    }
}

@Composable
private fun PlayerPanelChip(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    active: Boolean,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier
            .clip(RoundedCornerShape(VeloxRadii.pill))
            .background(if (active) colors.lp else Color.White.copy(alpha = 0.14f))
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Icon(icon, null, tint = if (active) PlayInk else Color.White, modifier = Modifier.size(16.dp))
        Text(
            text = label,
            color = if (active) PlayInk else Color.White,
            style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
        )
    }
}

@Composable
private fun PlayerPanelDrawer(
    tab: PlayerPanelTab,
    ui: PlayerUiState,
    screenShowsHdr: Boolean,
    sheetMode: Boolean = false,
    twoColumns: Boolean = false,
    onSelectTab: (PlayerPanelTab) -> Unit,
    onDismiss: () -> Unit,
    onSetFit: (PictureFit) -> Unit,
    onSetAspect: (PictureAspect) -> Unit,
    onRotate: () -> Unit,
    onUpdateColour: ((io.github.veloxmediastudio.velox.player.PictureGeneral) -> io.github.veloxmediastudio.velox.player.PictureGeneral) -> Unit,
    onResetColour: () -> Unit,
    onSetHdrPassthrough: (Boolean) -> Unit,
    onSetDeinterlace: (PictureDeinterlace) -> Unit,
    onSetHardwareDecoding: (Boolean) -> Unit,
    onSetCropBars: (Boolean) -> Unit,
    onSelectAudio: (Long) -> Unit,
    onAudioDelay: (Long) -> Unit,
    onUpdateSound: ((SoundChoice) -> SoundChoice) -> Unit,
    onPickExternalAudio: () -> Unit,
    onSelectPrimarySub: (Long?) -> Unit,
    onSelectSecondarySub: (Long?) -> Unit,
    onSubtitleDelay: (Long) -> Unit,
    onUpdateSubtitleStyle: ((SubtitleChoice) -> SubtitleChoice) -> Unit,
    onJumpSubtitleLine: (Boolean) -> Unit,
    onPickExternalSubtitle: () -> Unit,
    onSelectChapter: (Int) -> Unit,
    onSetSpeed: (Double) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    var subtitleSlotSecondary by remember { mutableStateOf(false) }

    val cardShape = if (sheetMode) {
        RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp)
    } else {
        RoundedCornerShape(VeloxRadii.panel)
    }
    val cardModifier = if (sheetMode) {
        modifier.fillMaxWidth()
    } else {
        modifier.widthIn(min = 290.dp, max = 370.dp).fillMaxHeight(0.86f)
    }

    GlassCard(
        strong = true,
        shape = cardShape,
        modifier = cardModifier,
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .then(if (sheetMode) Modifier.navigationBarsPadding() else Modifier)
                .padding(horizontal = if (twoColumns) 20.dp else 14.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = when (tab) {
                        PlayerPanelTab.Picture -> stringResource(R.string.player_tab_picture)
                        PlayerPanelTab.Audio -> stringResource(R.string.player_audio)
                        PlayerPanelTab.Subtitles -> stringResource(R.string.player_subtitles)
                        PlayerPanelTab.Chapters -> stringResource(R.string.player_chapters)
                        PlayerPanelTab.Speed -> stringResource(R.string.player_speed)
                    },
                    color = colors.tx,
                    style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold),
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    Icons.Default.Close,
                    contentDescription = stringResource(R.string.cd_close),
                    tint = colors.t2,
                    modifier = Modifier.size(22.dp).clickable(onClick = onDismiss),
                )
            }

            when (tab) {
                PlayerPanelTab.Picture -> {
                    PicturePanelContent(
                        picture = ui.picture,
                        barsStatus = ui.barsStatus,
                        screenShowsHdr = screenShowsHdr,
                        twoColumns = twoColumns,
                        onSetFit = onSetFit,
                        onSetAspect = onSetAspect,
                        onRotate = onRotate,
                        onUpdateColour = onUpdateColour,
                        onResetColour = onResetColour,
                        onSetHdrPassthrough = onSetHdrPassthrough,
                        onSetDeinterlace = onSetDeinterlace,
                        onSetHardwareDecoding = onSetHardwareDecoding,
                        onSetCropBars = onSetCropBars,
                        modifier = Modifier.weight(1f),
                    )
                }
                PlayerPanelTab.Audio -> {
                    val tracksBlock: @Composable () -> Unit = {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            for (track in ui.audioTracks) {
                                val (name, detail) = PlayerTrackFormatter.audioRow(
                                    track.lang, track.title, track.codec, track.profile, track.channels, fmt,
                                )
                                TrackChoiceRow(
                                    title = name,
                                    subtitle = detail,
                                    selected = track.id == ui.activeAudioTrackId,
                                    onClick = { onSelectAudio(track.id) },
                                )
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button, onClick = onPickExternalAudio)
                                    .padding(vertical = 10.dp, horizontal = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Icon(Icons.Default.Add, null, tint = colors.lp, modifier = Modifier.size(18.dp))
                                Text(stringResource(R.string.player_add_audio), color = colors.lp, style = VeloxType.small)
                            }
                        }
                    }

                    val levelsBlock: @Composable () -> Unit = {
                        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            DelayStepperRow(
                                label = stringResource(R.string.player_audio_delay),
                                delayMs = ui.audioDelayMs,
                                onChange = onAudioDelay,
                            )
                            // Volume Boost (100%..200%, 5% step)
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(VeloxRadii.thumb))
                                    .background(colors.g)
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                            ) {
                                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        text = stringResource(R.string.player_sound_boost),
                                        color = colors.tx,
                                        style = VeloxType.small,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Text(
                                        text = "${ui.sound.boost}%",
                                        color = if (ui.sound.boost > 100) colors.lp else colors.t2,
                                        style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                    )
                                }
                                Slider(
                                    value = SoundRules.shareOfBoost(ui.sound.boost),
                                    onValueChange = { share ->
                                        onUpdateSound { it.copy(boost = SoundRules.boostAtShare(share)) }
                                    },
                                    colors = SliderDefaults.colors(
                                        thumbColor = colors.lp,
                                        activeTrackColor = colors.lp,
                                        inactiveTrackColor = Color.White.copy(alpha = 0.2f),
                                    ),
                                    modifier = Modifier.height(30.dp),
                                )
                            }
                            // Night mode toggle
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(VeloxRadii.thumb))
                                    .background(colors.g)
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(stringResource(R.string.player_sound_night), color = colors.tx, style = VeloxType.small)
                                    Text(stringResource(R.string.player_sound_night_note), color = colors.t2, style = VeloxType.micro)
                                }
                                Switch(
                                    checked = ui.sound.night,
                                    onCheckedChange = { checked -> onUpdateSound { it.copy(night = checked) } },
                                    colors = SwitchDefaults.colors(
                                        checkedThumbColor = colors.knob,
                                        checkedTrackColor = colors.lp,
                                    ),
                                )
                            }
                        }
                    }

                    val equalizerBlock: @Composable () -> Unit = {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(
                                text = stringResource(R.string.player_eq_title),
                                color = colors.t2,
                                style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                            )
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(VeloxRadii.thumb))
                                    .background(colors.g)
                                    .padding(vertical = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                val chosenPreset = SoundRules.presetOf(ui.sound.equalizer)
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .horizontalScroll(rememberScrollState())
                                        .padding(horizontal = 10.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    val presets = listOf(
                                        EqualizerPreset.Flat to R.string.player_eq_flat,
                                        EqualizerPreset.Bass to R.string.player_eq_bass,
                                        EqualizerPreset.Voice to R.string.player_eq_voice,
                                        EqualizerPreset.Cinema to R.string.player_eq_cinema,
                                        EqualizerPreset.Night to R.string.player_eq_night,
                                    )
                                    for ((preset, labelRes) in presets) {
                                        val active = chosenPreset == preset
                                        Box(
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(VeloxRadii.pill))
                                                .background(if (active) colors.lp else Color.White.copy(alpha = 0.12f))
                                                .clickable(role = Role.Button) {
                                                    onUpdateSound { it.copy(equalizer = preset.gains) }
                                                }
                                                .padding(horizontal = 10.dp, vertical = 5.dp),
                                        ) {
                                            Text(
                                                text = stringResource(labelRes),
                                                color = if (active) PlayInk else colors.tx,
                                                style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                            )
                                        }
                                    }
                                }
                                PlayerEqualizer(
                                    gains = ui.sound.equalizer,
                                    onChange = { nextGains -> onUpdateSound { it.copy(equalizer = nextGains) } },
                                )
                            }
                        }
                    }

                    if (twoColumns) {
                        Row(
                            modifier = Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(24.dp),
                            verticalAlignment = Alignment.Top,
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                tracksBlock()
                                levelsBlock()
                            }
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                equalizerBlock()
                            }
                        }
                    } else {
                        Column(
                            modifier = Modifier.weight(1f).verticalScroll(rememberScrollState()),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            tracksBlock()
                            levelsBlock()
                            equalizerBlock()
                        }
                    }
                }
                PlayerPanelTab.Subtitles -> {
                    val activeId = if (subtitleSlotSecondary) ui.secondarySubtitleTrackId else ui.activeSubtitleTrackId
                    val otherId = if (subtitleSlotSecondary) ui.activeSubtitleTrackId else ui.secondarySubtitleTrackId
                    val shownTrack = ui.subtitleTracks.firstOrNull { it.id == ui.activeSubtitleTrackId }
                    val fixedStyle = SubtitleRules.keepsOwnStyle(shownTrack?.codec)

                    val tracksColumnBlock: @Composable () -> Unit = {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Row(
                                modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(VeloxRadii.pill)).background(colors.g).padding(3.dp),
                            ) {
                                listOf(false to R.string.player_sub_primary, true to R.string.player_sub_secondary).forEach { (sec, labelRes) ->
                                    val selected = subtitleSlotSecondary == sec
                                    Box(
                                        modifier = Modifier
                                            .weight(1f)
                                            .clip(RoundedCornerShape(VeloxRadii.pill))
                                            .background(if (selected) colors.lp else Color.Transparent)
                                            .clickable { subtitleSlotSecondary = sec }
                                            .padding(vertical = 7.dp),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Text(
                                            text = stringResource(labelRes),
                                            color = if (selected) PlayInk else colors.tx,
                                            style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                        )
                                    }
                                }
                            }
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                TrackChoiceRow(
                                    title = stringResource(R.string.player_off),
                                    subtitle = "",
                                    selected = activeId == null,
                                    onClick = {
                                        if (subtitleSlotSecondary) onSelectSecondarySub(null) else onSelectPrimarySub(null)
                                    },
                                )
                                for (track in ui.subtitleTracks) {
                                    val (name, detail) = PlayerTrackFormatter.subtitleRow(
                                        track.lang, track.title, track.codec, track.isExternal,
                                        track.externalFilename, track.isForced, track.hearingImpaired,
                                    )
                                    val disabled = track.id == otherId
                                    TrackChoiceRow(
                                        title = name,
                                        subtitle = detail,
                                        selected = track.id == activeId,
                                        enabled = !disabled,
                                        onClick = {
                                            if (subtitleSlotSecondary) onSelectSecondarySub(track.id) else onSelectPrimarySub(track.id)
                                        },
                                    )
                                }
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(onClick = onPickExternalSubtitle)
                                        .padding(vertical = 10.dp, horizontal = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Icon(Icons.Default.Add, null, tint = colors.lp, modifier = Modifier.size(18.dp))
                                    Text(stringResource(R.string.player_add_subtitle), color = colors.lp, style = VeloxType.small)
                                }
                            }
                        }
                    }

                    val primarySettingsBlock: @Composable () -> Unit = {
                        if (!subtitleSlotSecondary) {
                            val style = ui.subtitleStyle
                            val hasSub = ui.activeSubtitleTrackId != null
                            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                // Previous / Next subtitle line jump
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(VeloxRadii.thumb))
                                        .background(colors.g)
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Text(
                                        text = stringResource(R.string.player_sub_jump),
                                        color = colors.t2,
                                        style = VeloxType.micro,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Box(
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(VeloxRadii.pill))
                                            .background(Color.White.copy(alpha = if (hasSub) 0.14f else 0.06f))
                                            .clickable(enabled = hasSub, role = Role.Button) { onJumpSubtitleLine(true) }
                                            .padding(horizontal = 10.dp, vertical = 5.dp),
                                    ) {
                                        Text(
                                            text = stringResource(R.string.player_sub_line_prev),
                                            color = if (hasSub) colors.tx else colors.t3,
                                            style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                        )
                                    }
                                    Box(
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(VeloxRadii.pill))
                                            .background(Color.White.copy(alpha = if (hasSub) 0.14f else 0.06f))
                                            .clickable(enabled = hasSub, role = Role.Button) { onJumpSubtitleLine(false) }
                                            .padding(horizontal = 10.dp, vertical = 5.dp),
                                    ) {
                                        Text(
                                            text = stringResource(R.string.player_sub_line_next),
                                            color = if (hasSub) colors.tx else colors.t3,
                                            style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                        )
                                    }
                                }

                                DelayStepperRow(
                                    label = stringResource(R.string.player_subtitle_delay),
                                    delayMs = ui.subtitleDelayMs,
                                    onChange = onSubtitleDelay,
                                )

                                // Position & Size sliders
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(VeloxRadii.thumb))
                                        .background(colors.g)
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                        Text(stringResource(R.string.player_sub_position), color = colors.tx, style = VeloxType.small, modifier = Modifier.weight(1f))
                                        Text("${style.position}", color = if (style.position > 0) colors.lp else colors.t2, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold))
                                    }
                                    Slider(
                                        value = style.position / 100f,
                                        onValueChange = { share ->
                                            onUpdateSubtitleStyle { it.copy(position = (share * 100f).roundToInt()) }
                                        },
                                        colors = SliderDefaults.colors(
                                            thumbColor = colors.lp,
                                            activeTrackColor = colors.lp,
                                            inactiveTrackColor = Color.White.copy(alpha = 0.2f),
                                        ),
                                        modifier = Modifier.height(28.dp),
                                    )
                                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                        Text(stringResource(R.string.player_sub_size), color = colors.tx, style = VeloxType.small, modifier = Modifier.weight(1f))
                                        Text("${style.size}%", color = if (style.size != 100) colors.lp else colors.t2, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold))
                                    }
                                    Slider(
                                        value = SubtitleRules.shareOfSize(style.size),
                                        onValueChange = { share ->
                                            onUpdateSubtitleStyle { it.copy(size = SubtitleRules.sizeAtShare(share)) }
                                        },
                                        colors = SliderDefaults.colors(
                                            thumbColor = colors.lp,
                                            activeTrackColor = colors.lp,
                                            inactiveTrackColor = Color.White.copy(alpha = 0.2f),
                                        ),
                                        modifier = Modifier.height(28.dp),
                                    )
                                }

                                // Style section (dimmed when ASS/SSA/graphic track carries its own look)
                                Text(
                                    text = stringResource(R.string.player_sub_style),
                                    color = colors.t2,
                                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                )
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .alpha(if (fixedStyle) 0.4f else 1f)
                                        .clip(RoundedCornerShape(VeloxRadii.thumb))
                                        .background(colors.g)
                                        .padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    // Colour swatches
                                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                        Text(stringResource(R.string.player_sub_color), color = colors.tx, style = VeloxType.small, modifier = Modifier.weight(1f))
                                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                                            for (hex in SubtitleRules.COLORS) {
                                                val chosen = style.color == hex
                                                Box(
                                                    modifier = Modifier
                                                        .size(28.dp)
                                                        .clip(CircleShape)
                                                        .then(
                                                            if (chosen) Modifier.border(2.dp, colors.lp, CircleShape)
                                                            else Modifier,
                                                        )
                                                        .clickable(enabled = !fixedStyle, role = Role.Button) {
                                                            onUpdateSubtitleStyle { it.copy(color = hex) }
                                                        },
                                                    contentAlignment = Alignment.Center,
                                                ) {
                                                    Box(
                                                        modifier = Modifier
                                                            .size(20.dp)
                                                            .clip(CircleShape)
                                                            .background(Color(0xFF000000L or hex.toLong()))
                                                            .border(1.dp, Color.White.copy(alpha = 0.25f), CircleShape),
                                                    )
                                                }
                                            }
                                        }
                                    }

                                    // Outline slider (0..6)
                                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                            Text(stringResource(R.string.player_sub_outline), color = colors.tx, style = VeloxType.small, modifier = Modifier.weight(1f))
                                            Text("${style.outline}", color = colors.t2, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold))
                                        }
                                        Slider(
                                            value = style.outline.toFloat() / SubtitleRules.OUTLINE_MAX.toFloat(),
                                            enabled = !fixedStyle,
                                            onValueChange = { share ->
                                                onUpdateSubtitleStyle {
                                                    it.copy(outline = (share * SubtitleRules.OUTLINE_MAX).roundToInt())
                                                }
                                            },
                                            colors = SliderDefaults.colors(
                                                thumbColor = colors.lp,
                                                activeTrackColor = colors.lp,
                                                inactiveTrackColor = Color.White.copy(alpha = 0.2f),
                                            ),
                                            modifier = Modifier.height(28.dp),
                                        )
                                    }

                                    // Background segmented row
                                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                        Text(stringResource(R.string.player_sub_backing), color = colors.t2, style = VeloxType.micro)
                                        PictureSegmentedRow(
                                            options = listOf(
                                                SubtitleBacking.None to stringResource(R.string.player_sub_backing_none),
                                                SubtitleBacking.Translucent to stringResource(R.string.player_sub_backing_dimmed),
                                                SubtitleBacking.Black to stringResource(R.string.player_sub_backing_black),
                                            ),
                                            selected = style.backing,
                                            onSelect = { backing ->
                                                if (!fixedStyle) onUpdateSubtitleStyle { it.copy(backing = backing) }
                                            },
                                        )
                                    }
                                }
                                Text(
                                    text = stringResource(
                                        if (fixedStyle) R.string.player_sub_style_fixed else R.string.player_sub_style_remembered,
                                    ),
                                    color = colors.t3,
                                    style = VeloxType.micro,
                                    modifier = Modifier.padding(horizontal = 4.dp),
                                )
                            }
                        }
                    }

                    if (twoColumns) {
                        Row(
                            modifier = Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(24.dp),
                            verticalAlignment = Alignment.Top,
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                tracksColumnBlock()
                            }
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                primarySettingsBlock()
                            }
                        }
                    } else {
                        Column(
                            modifier = Modifier.weight(1f).verticalScroll(rememberScrollState()),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            tracksColumnBlock()
                            primarySettingsBlock()
                        }
                    }
                }
                PlayerPanelTab.Chapters -> {
                    LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        items(ui.chapters, key = { it.index }) { ch ->
                            TrackChoiceRow(
                                title = "${ch.index + 1}. ${ch.title}",
                                subtitle = formatClock(ch.startMs / 1000L),
                                selected = ui.currentChapter == ch.index,
                                onClick = { onSelectChapter(ch.index) },
                            )
                        }
                    }
                }
                PlayerPanelTab.Speed -> {
                    Text(
                        text = "${SpeedScale.formatRate(ui.speed)}×",
                        color = colors.lp,
                        style = VeloxType.heroTitle,
                        modifier = Modifier.align(Alignment.CenterHorizontally),
                    )
                    Slider(
                        value = SpeedScale.rateToSlider(ui.speed),
                        onValueChange = { onSetSpeed(SpeedScale.sliderToRate(it)) },
                        colors = SliderDefaults.colors(thumbColor = colors.lp, activeTrackColor = colors.lp),
                    )
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        SpeedScale.PRESETS.chunked(3).forEach { row ->
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                for (preset in row) {
                                    val selected = abs(ui.speed - preset) < 0.01
                                    Box(
                                        modifier = Modifier
                                            .weight(1f)
                                            .clip(RoundedCornerShape(VeloxRadii.thumb))
                                            .background(if (selected) colors.lp else colors.g)
                                            .clickable { onSetSpeed(preset) }
                                            .padding(vertical = 10.dp),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Text(
                                            text = "${SpeedScale.formatRate(preset)}×",
                                            color = if (selected) PlayInk else colors.tx,
                                            style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun DelayStepperRow(
    label: String,
    delayMs: Long,
    onChange: (Long) -> Unit,
) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(VeloxRadii.thumb))
            .background(colors.g)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(label, color = colors.t2, style = VeloxType.micro, modifier = Modifier.weight(1f))
        Text("−100", color = colors.lp, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold), modifier = Modifier.clickable { onChange(delayMs - 100L) })
        Text(stringResource(R.string.player_delay_ms, delayMs.toInt()), color = colors.tx, style = VeloxType.micro)
        Text("+100", color = colors.lp, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold), modifier = Modifier.clickable { onChange(delayMs + 100L) })
    }
}

@Composable
private fun TrackChoiceRow(
    title: String,
    subtitle: String,
    selected: Boolean,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(VeloxRadii.thumb))
            .background(if (selected) colors.lp.copy(alpha = 0.16f) else Color.Transparent)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                text = title,
                color = if (!enabled) colors.t3 else if (selected) colors.lp else colors.tx,
                style = VeloxType.small.copy(fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle.isNotEmpty()) {
                Text(subtitle, color = colors.t2, style = VeloxType.micro, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (selected) {
            Icon(Icons.Default.Check, null, tint = colors.lp, modifier = Modifier.size(18.dp))
        }
    }
}

@Composable
private fun PicturePanelContent(
    picture: PictureSettings,
    barsStatus: BlackBarsStatus,
    screenShowsHdr: Boolean,
    twoColumns: Boolean = false,
    onSetFit: (PictureFit) -> Unit,
    onSetAspect: (PictureAspect) -> Unit,
    onRotate: () -> Unit,
    onUpdateColour: ((io.github.veloxmediastudio.velox.player.PictureGeneral) -> io.github.veloxmediastudio.velox.player.PictureGeneral) -> Unit,
    onResetColour: () -> Unit,
    onSetHdrPassthrough: (Boolean) -> Unit,
    onSetDeinterlace: (PictureDeinterlace) -> Unit,
    onSetHardwareDecoding: (Boolean) -> Unit,
    onSetCropBars: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    val general = picture.general
    val shape = picture.shape

    val geometryAndDecoding: @Composable () -> Unit = {
        // 1. Fit segmented bar
        PictureSegmentedRow(
            options = listOf(
                PictureFit.Fit to stringResource(R.string.player_fit_fit),
                PictureFit.Fill to stringResource(R.string.player_fit_fill),
                PictureFit.Stretch to stringResource(R.string.player_fit_stretch),
            ),
            selected = general.fit,
            onSelect = onSetFit,
        )

        // 2. Aspect ratio pills + Rotate button + Cut black bars switch
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(R.string.player_aspect), color = colors.t2, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold))
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val aspects = listOf(
                    PictureAspect.Auto to stringResource(R.string.player_aspect_auto),
                    PictureAspect.Wide to "16:9",
                    PictureAspect.Classic to "4:3",
                    PictureAspect.Cinema to "21:9",
                    PictureAspect.Flat to "1.85",
                )
                for ((aspect, label) in aspects) {
                    val selected = shape.aspect == aspect
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(VeloxRadii.pill))
                            .background(if (selected) colors.lp else colors.g)
                            .clickable(role = Role.Button) { onSetAspect(aspect) }
                            .padding(horizontal = 11.dp, vertical = 6.dp),
                    ) {
                        Text(
                            text = label,
                            color = if (selected) PlayInk else colors.tx,
                            style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                        )
                    }
                }
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(VeloxRadii.thumb))
                    .background(colors.g)
                    .clickable(role = Role.Button, onClick = onRotate)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Default.RotateRight, null, tint = colors.lp, modifier = Modifier.size(18.dp))
                Text(stringResource(R.string.player_rotate), color = colors.tx, style = VeloxType.small, modifier = Modifier.weight(1f))
                Text(
                    text = stringResource(R.string.player_degrees, shape.normalizedRotation),
                    color = if (shape.normalizedRotation != 0) colors.lp else colors.t2,
                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                )
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(VeloxRadii.thumb))
                    .background(colors.g)
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(stringResource(R.string.player_crop_bars), color = colors.tx, style = VeloxType.small)
                    val noteRes = if (general.cropBars) {
                        when (barsStatus) {
                            BlackBarsStatus.Finding -> R.string.player_crop_bars_finding
                            BlackBarsStatus.Found -> R.string.player_crop_bars_found
                            BlackBarsStatus.NotFound -> R.string.player_crop_bars_none
                            BlackBarsStatus.Unknown -> R.string.player_crop_bars_note
                        }
                    } else {
                        R.string.player_crop_bars_note
                    }
                    Text(
                        text = stringResource(noteRes),
                        color = if (general.cropBars && barsStatus == BlackBarsStatus.Found) colors.lp else colors.t2,
                        style = VeloxType.micro,
                    )
                }
                Switch(
                    checked = general.cropBars,
                    onCheckedChange = onSetCropBars,
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = colors.knob,
                        checkedTrackColor = colors.lp,
                    ),
                )
            }
        }
    }

    val colourBlock: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(R.string.player_colour),
                    color = colors.t2,
                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = stringResource(R.string.player_reset),
                    color = if (general.hasColourChanges) colors.lp else colors.t3,
                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                    modifier = Modifier
                        .clickable(enabled = general.hasColourChanges, onClick = onResetColour)
                        .padding(horizontal = 4.dp, vertical = 2.dp),
                )
            }
            PictureColourSlider(stringResource(R.string.player_brightness), general.brightness) { v ->
                onUpdateColour { it.copy(brightness = v) }
            }
            PictureColourSlider(stringResource(R.string.player_contrast), general.contrast) { v ->
                onUpdateColour { it.copy(contrast = v) }
            }
            PictureColourSlider(stringResource(R.string.player_saturation), general.saturation) { v ->
                onUpdateColour { it.copy(saturation = v) }
            }
            PictureColourSlider(stringResource(R.string.player_gamma), general.gamma) { v ->
                onUpdateColour { it.copy(gamma = v) }
            }
            PictureColourSlider(stringResource(R.string.player_hue), general.hue) { v ->
                onUpdateColour { it.copy(hue = v) }
            }
        }
    }

    val decodingBlock: @Composable () -> Unit = {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.player_decoding), color = colors.t2, style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold))
            if (screenShowsHdr) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(stringResource(R.string.player_hdr), color = colors.t2, style = VeloxType.micro)
                    PictureSegmentedRow(
                        options = listOf(
                            true to stringResource(R.string.player_hdr_direct),
                            false to stringResource(R.string.player_hdr_sdr),
                        ),
                        selected = general.hdrPassthrough,
                        onSelect = onSetHdrPassthrough,
                    )
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.player_deinterlace), color = colors.t2, style = VeloxType.micro)
                PictureSegmentedRow(
                    options = listOf(
                        PictureDeinterlace.Auto to stringResource(R.string.player_deinterlace_auto),
                        PictureDeinterlace.On to stringResource(R.string.player_deinterlace_on),
                        PictureDeinterlace.Off to stringResource(R.string.player_deinterlace_off),
                    ),
                    selected = general.deinterlace,
                    onSelect = onSetDeinterlace,
                )
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(VeloxRadii.thumb))
                    .background(colors.g)
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(stringResource(R.string.player_hardware), color = colors.tx, style = VeloxType.small)
                    Text(stringResource(R.string.player_hardware_note), color = colors.t2, style = VeloxType.micro)
                }
                Switch(
                    checked = general.hardwareDecoding,
                    onCheckedChange = onSetHardwareDecoding,
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = colors.knob,
                        checkedTrackColor = colors.lp,
                    ),
                )
            }
        }
    }

    if (twoColumns) {
        Row(
            modifier = modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(24.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                geometryAndDecoding()
                decodingBlock()
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                colourBlock()
            }
        }
    } else {
        Column(
            modifier = modifier.verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            geometryAndDecoding()
            colourBlock()
            decodingBlock()
        }
    }
}

@Composable
private fun <T> PictureSegmentedRow(
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(VeloxRadii.pill))
            .background(colors.g)
            .padding(3.dp),
    ) {
        for ((value, label) in options) {
            val isSelected = value == selected
            Box(
                modifier = Modifier
                    .weight(1f)
                    .clip(RoundedCornerShape(VeloxRadii.pill))
                    .background(if (isSelected) colors.lp else Color.Transparent)
                    .clickable(role = Role.Button) { onSelect(value) }
                    .padding(vertical = 7.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    color = if (isSelected) PlayInk else colors.tx,
                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun PictureColourSlider(
    label: String,
    value: Int,
    onChange: (Int) -> Unit,
) {
    val colors = LocalVeloxColors.current
    Column {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(label, color = colors.tx, style = VeloxType.micro, modifier = Modifier.weight(1f))
            Text(
                text = if (value > 0) "+$value" else value.toString(),
                color = if (value != 0) colors.lp else colors.t2,
                style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
            )
        }
        Slider(
            value = value.toFloat(),
            onValueChange = { raw ->
                val snapped = PictureRules.snapColour(raw.roundToInt())
                if (snapped != value) onChange(snapped)
            },
            valueRange = PictureRules.MIN_COLOUR.toFloat()..PictureRules.MAX_COLOUR.toFloat(),
            colors = SliderDefaults.colors(thumbColor = colors.lp, activeTrackColor = colors.lp),
        )
    }
}

/** Kept as a lightweight fallback for sample-only scenarios if needed. */
@Composable
fun PlayerPlaceholderScreen(
    title: String,
    startMs: Long,
    fileId: Long? = null,
    qualityId: String? = null,
    onBack: () -> Unit,
) {
    CompositionLocalProvider(LocalVeloxColors provides VeloxDarkColors) {
        SystemBarAppearance(darkBackground = true)
        val colors = LocalVeloxColors.current
        Box(Modifier.fillMaxSize().background(colors.g)) {
            Column(modifier = Modifier.align(Alignment.CenterStart).padding(horizontal = 32.dp)) {
                Text(text = title, color = colors.tx, style = VeloxType.heroTitlePad)
                Text(
                    text = stringResource(R.string.player_starts_at, formatClock(startMs / 1000)),
                    color = colors.t2,
                    style = VeloxType.body,
                    modifier = Modifier.padding(top = 12.dp),
                )
            }
            BackButton(
                onClick = onBack,
                modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(start = 16.dp, top = 10.dp),
            )
        }
    }
}

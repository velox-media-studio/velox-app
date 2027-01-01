package io.github.veloxmediastudio.velox.tv

import android.content.Intent
import android.content.pm.ActivityInfo
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.PlayTarget
import io.github.veloxmediastudio.velox.player.PlayerController
import uniffi.velox_ffi.FfiPlaybackStatus
import kotlin.math.abs

/**
 * Android TV / Google TV native shell entry point.
 *
 * Mounts a dedicated hardware [SurfaceView] beneath Compose controls (never TextureView),
 * requests [ActivityInfo.COLOR_MODE_HDR], enables bitstream audio passthrough for AV receivers,
 * matches the TV refresh rate via [Surface.setFrameRate] on Android 11+, and drives playback
 * through the shared Rust `FfiPlayerSession` + `libmpv` (`vo=gpu-next`, `gpu-context=android`).
 */
class TvMainActivity : ComponentActivity() {
    private lateinit var controller: PlayerController
    private var activeSurface: Surface? = null
    private var appliedFrameRate: Float = 0f

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            window.colorMode = ActivityInfo.COLOR_MODE_HDR
        }

        controller = PlayerController(
            context = this,
            coreHost = null,
            onCloseRequested = { finish() },
            preferAudioPassthrough = true,
        )

        setContent {
            TvShellRoot(
                controller = controller,
                onSurfaceReady = { surface ->
                    activeSurface = surface
                    appliedFrameRate = 0f
                    controller.attachSurface(surface)
                },
                onSurfaceDestroyed = {
                    resetSurfaceFrameRate()
                    activeSurface?.let(controller::detachSurface)
                    activeSurface = null
                },
                onVideoFpsChanged = { fps ->
                    applySurfaceFrameRate(fps)
                },
            )
        }

        handleIncomingIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        controller.onForeground()
    }

    override fun onStop() {
        super.onStop()
        controller.onBackground()
    }

    override fun onDestroy() {
        resetSurfaceFrameRate()
        controller.shutdown()
        super.onDestroy()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
                KeyEvent.KEYCODE_DPAD_CENTER,
                KeyEvent.KEYCODE_ENTER,
                -> {
                    controller.togglePlayPause()
                    return true
                }
                KeyEvent.KEYCODE_DPAD_LEFT,
                KeyEvent.KEYCODE_MEDIA_REWIND,
                -> {
                    controller.seekRelative(-10_000L)
                    return true
                }
                KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_MEDIA_FAST_FORWARD,
                -> {
                    controller.seekRelative(10_000L)
                    return true
                }
                KeyEvent.KEYCODE_MEDIA_STOP -> {
                    controller.stopAndClose()
                    return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        val safeIntent = intent ?: return
        val uriString = safeIntent.dataString
            ?: safeIntent.getStringExtra(EXTRA_MEDIA_PATH)
            ?: return
        if (uriString.isBlank()) return
        val title = safeIntent.getStringExtra(EXTRA_MEDIA_TITLE)
            ?: uriString.substringAfterLast('/').ifBlank { "Velox" }
        controller.open(
            PlayTarget.LocalUri(
                uriString = uriString,
                displayTitle = title,
            ),
        )
    }

    private fun applySurfaceFrameRate(fps: Double?) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        val surface = activeSurface ?: return
        val target = fps?.toFloat()?.takeIf { it > 1f } ?: 0f
        if (abs(appliedFrameRate - target) < 0.01f) return
        runCatching {
            val compatibility = if (target > 0f) {
                Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE
            } else {
                Surface.FRAME_RATE_COMPATIBILITY_DEFAULT
            }
            surface.setFrameRate(target, compatibility)
            appliedFrameRate = target
        }
    }

    private fun resetSurfaceFrameRate() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        val surface = activeSurface ?: return
        if (appliedFrameRate == 0f) return
        runCatching {
            surface.setFrameRate(0f, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
            appliedFrameRate = 0f
        }
    }

    companion object {
        const val EXTRA_MEDIA_PATH = "velox.media_path"
        const val EXTRA_MEDIA_TITLE = "velox.media_title"
    }
}

@Composable
private fun TvShellRoot(
    controller: PlayerController,
    onSurfaceReady: (Surface) -> Unit,
    onSurfaceDestroyed: () -> Unit,
    onVideoFpsChanged: (Double?) -> Unit,
) {
    val ui by controller.uiState.collectAsState()
    val isActive = ui.status == FfiPlaybackStatus.LOADING ||
        ui.status == FfiPlaybackStatus.BUFFERING ||
        ui.status == FfiPlaybackStatus.PLAYING ||
        ui.status == FfiPlaybackStatus.PAUSED

    LaunchedEffect(ui.videoFps, isActive) {
        onVideoFpsChanged(if (isActive) ui.videoFps else null)
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black),
    ) {
        // Hardware SurfaceView wired directly to libmpv (`vo=gpu-next`, `gpu-context=android`).
        AndroidView(
            factory = { context ->
                SurfaceView(context).apply {
                    holder.addCallback(
                        object : SurfaceHolder.Callback {
                            override fun surfaceCreated(holder: SurfaceHolder) {
                                onSurfaceReady(holder.surface)
                            }

                            override fun surfaceChanged(
                                holder: SurfaceHolder,
                                format: Int,
                                width: Int,
                                height: Int,
                            ) = Unit

                            override fun surfaceDestroyed(holder: SurfaceHolder) {
                                onSurfaceDestroyed()
                            }
                        },
                    )
                }
            },
            modifier = Modifier.fillMaxSize(),
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .align(Alignment.TopCenter)
                .padding(horizontal = 32.dp, vertical = 24.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = ui.title.ifBlank { "Velox" },
                color = Color.White,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
            )

            Row(
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = hdrBadgeLabel(ui.videoHdr),
                    color = Color.White,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier
                        .background(Color(0x99111111), RoundedCornerShape(999.dp))
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                )
                ui.videoFps?.takeIf { it > 0.0 }?.let { fps ->
                    Text(
                        text = String.format("%.2f Hz", fps),
                        color = Color(0xCCFFFFFF),
                        fontSize = 12.sp,
                    )
                }
            }
        }

        if (!isActive) {
            Column(
                modifier = Modifier.align(Alignment.Center),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Velox",
                    color = Color.White,
                    fontSize = 32.sp,
                    fontWeight = FontWeight.Bold,
                )
                Text(
                    text = "Android TV · libmpv vo=gpu-next · SurfaceView HDR & Audio Passthrough",
                    color = Color.LightGray,
                    fontSize = 14.sp,
                )
                ui.errorMessage?.let { message ->
                    Text(
                        text = message,
                        color = Color(0xFFFF6B6B),
                        fontSize = 13.sp,
                    )
                }
            }
        }
    }
}

private fun hdrBadgeLabel(hdr: HdrFormat): String = when (hdr) {
    HdrFormat.DolbyVision -> "Dolby Vision"
    HdrFormat.Hdr10Plus -> "HDR10+"
    HdrFormat.Hdr10 -> "HDR10"
    HdrFormat.Hlg -> "HLG"
    HdrFormat.Sdr -> "SDR"
}

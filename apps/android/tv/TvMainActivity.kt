package io.github.veloxmediastudio.velox.tv

import android.content.pm.ActivityInfo
import android.os.Build
import android.os.Bundle
import android.view.SurfaceView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.viewinterop.AndroidView

/**
 * Android TV / Google TV native shell entry point.
 *
 * Mounts a dedicated [SurfaceView] beneath Compose controls (never TextureView)
 * and requests [ActivityInfo.COLOR_MODE_HDR] so `libmpv` (`vo=gpu-next`) can
 * present 10-bit HDR frames directly to the TV compositor.
 */
class TvMainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            window.colorMode = ActivityInfo.COLOR_MODE_HDR
        }

        setContent {
            TvShellRoot()
        }
    }
}

@Composable
private fun TvShellRoot() {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black),
    ) {
        // Hardware SurfaceView reserved for libmpv (vo=gpu-next, gpu-context=android).
        AndroidView(
            factory = { context -> SurfaceView(context) },
            modifier = Modifier.fillMaxSize(),
        )

        Column(modifier = Modifier.align(Alignment.Center)) {
            Text(text = "Velox", color = Color.White)
            Text(
                text = "Android TV native shell (Compose for TV + SurfaceView HDR)",
                color = Color.LightGray,
            )
        }
    }
}

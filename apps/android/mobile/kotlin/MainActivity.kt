package io.github.veloxmediastudio.velox

import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import io.github.veloxmediastudio.velox.ui.LaunchConfig
import io.github.veloxmediastudio.velox.ui.VeloxApp

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        val launch = LaunchConfig(
            screen = intent?.getStringExtra("screen"),
            scenario = intent?.getStringExtra("scenario"),
            theme = intent?.getStringExtra("theme"),
            fontScale = intent?.getFloatExtra("fontScale", 1f) ?: 1f,
            open = intent?.getStringExtra("open"),
        )
        setContent {
            VeloxApp(launch = launch, onExit = { finish() })
        }
    }
}

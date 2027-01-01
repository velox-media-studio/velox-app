package io.github.veloxmediastudio.velox.player

import android.util.Log

/**
 * The app's lines in the device log. Never pass file names, paths, addresses or
 * account names.
 */
object VeloxLog {
    private const val TAG = "Velox"

    fun info(message: String) {
        Log.i(TAG, message)
    }

    fun warn(message: String) {
        Log.w(TAG, message)
    }
}

package io.github.veloxmediastudio.velox.player

import android.util.Log

/**
 * The app's lines in the device log. Never pass file names, paths, addresses or
 * account names.
 */
object VeloxLog {
    private const val TAG = "Velox"

    // Not Log.i: release builds strip that call, and the trial build is a release
    // build that needs these lines. Callers decide which builds write them.
    fun info(message: String) {
        Log.println(Log.INFO, TAG, message)
    }

    fun warn(message: String) {
        Log.w(TAG, message)
    }
}

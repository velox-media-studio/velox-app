package io.github.veloxmediastudio.velox.player

import android.content.Context
import android.system.Os
import java.io.File

/**
 * JNI helper implemented inside `libvelox_ffi.so` (`crates/velox-ffi/src/android_jni.rs`).
 * Registers `JavaVM*` with `libmpv.so`'s `av_jni_set_java_vm` and manages JNI GlobalRefs
 * for `android.view.Surface` passed to libmpv's `wid` option.
 */
object MpvNativeHelper {
    @Volatile
    private var loaded = false

    fun ensureLoaded(): Boolean {
        if (loaded) return true
        return runCatching {
            System.loadLibrary("velox_ffi")
            System.loadLibrary("mpv")
            initMpvJvm()
            loaded = true
            true
        }.getOrDefault(false)
    }

    @JvmStatic external fun initMpvJvm(): Int
    @JvmStatic external fun newGlobalRef(obj: Any): Long
    @JvmStatic external fun deleteGlobalRef(globalRef: Long)
}

/**
 * Copies bundled `assets/fonts.conf` to cache and configures `FONTCONFIG_FILE` and
 * `XDG_CACHE_HOME` before `libmpv.so` is loaded, matching libmpv-android's instructions.
 */
object FontConfigSetup {
    @Volatile
    private var configured = false

    fun ensureConfigured(context: Context) {
        if (configured) return
        runCatching {
            val appCtx = context.applicationContext
            val cacheDir = File(appCtx.cacheDir, "mpv").apply { mkdirs() }
            val fontsConf = File(cacheDir, "fonts.conf")
            if (!fontsConf.isFile || fontsConf.length() == 0L) {
                appCtx.assets.open("fonts.conf").use { input ->
                    fontsConf.outputStream().use { output -> input.copyTo(output) }
                }
            }
            Os.setenv("XDG_CACHE_HOME", cacheDir.absolutePath, true)
            Os.setenv("FONTCONFIG_FILE", fontsConf.absolutePath, true)
            configured = true
        }
    }
}

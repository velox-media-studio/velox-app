package io.github.veloxmediastudio.velox.player

import android.content.Context
import android.system.Os
import android.view.Surface
import com.sun.jna.Library
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.Structure
import com.sun.jna.Union
import com.sun.jna.ptr.DoubleByReference
import com.sun.jna.ptr.IntByReference
import com.sun.jna.ptr.LongByReference
import com.sun.jna.ptr.PointerByReference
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

/** JNA mapping to `libmpv.so` (`include/mpv/client.h`). */
interface MpvLibrary : Library {
    fun mpv_create(): Pointer?
    fun mpv_initialize(ctx: Pointer): Int
    fun mpv_destroy(ctx: Pointer)
    fun mpv_terminate_destroy(ctx: Pointer)
    fun mpv_wakeup(ctx: Pointer)
    fun mpv_error_string(error: Int): String?
    fun mpv_request_log_messages(ctx: Pointer, minLevel: String): Int

    fun mpv_set_option(ctx: Pointer, name: String, format: Int, data: Pointer): Int
    fun mpv_set_option_string(ctx: Pointer, name: String, data: String): Int
    fun mpv_set_property(ctx: Pointer, name: String, format: Int, data: Pointer): Int
    fun mpv_set_property_string(ctx: Pointer, name: String, data: String): Int
    fun mpv_get_property(ctx: Pointer, name: String, format: Int, data: PointerByReference): Int
    fun mpv_observe_property(ctx: Pointer, replyUserdata: Long, name: String, format: Int): Int

    fun mpv_command(ctx: Pointer, args: Array<String?>): Int
    fun mpv_command_ret(ctx: Pointer, args: Array<String?>, result: MpvNode): Int
    fun mpv_free(data: Pointer)
    fun mpv_free_node_contents(node: MpvNode)
    fun mpv_wait_event(ctx: Pointer, timeout: Double): MpvEvent?

    companion object {
        // mpv_format enum values from mpv/client.h
        const val MPV_FORMAT_NONE = 0
        const val MPV_FORMAT_STRING = 1
        const val MPV_FORMAT_FLAG = 3
        const val MPV_FORMAT_INT64 = 4
        const val MPV_FORMAT_DOUBLE = 5
        const val MPV_FORMAT_NODE_ARRAY = 7
        const val MPV_FORMAT_NODE_MAP = 8

        // mpv_event_id enum values from mpv/client.h
        const val MPV_EVENT_NONE = 0
        const val MPV_EVENT_SHUTDOWN = 1
        const val MPV_EVENT_LOG_MESSAGE = 2
        const val MPV_EVENT_START_FILE = 6
        const val MPV_EVENT_END_FILE = 7
        const val MPV_EVENT_FILE_LOADED = 8
        const val MPV_EVENT_SEEK = 20
        const val MPV_EVENT_PLAYBACK_RESTART = 21
        const val MPV_EVENT_PROPERTY_CHANGE = 22

        // mpv_end_file_reason values
        const val MPV_END_FILE_REASON_EOF = 0
        const val MPV_END_FILE_REASON_STOP = 2
        const val MPV_END_FILE_REASON_QUIT = 3
        const val MPV_END_FILE_REASON_ERROR = 4
        const val MPV_END_FILE_REASON_REDIRECT = 5

        // mpv_error values
        const val MPV_ERROR_NOMEM = -2
        const val MPV_ERROR_UNINITIALIZED = -3
        const val MPV_ERROR_INVALID_PARAMETER = -4
        const val MPV_ERROR_PROPERTY_NOT_FOUND = -8
        const val MPV_ERROR_PROPERTY_UNAVAILABLE = -10

        @Volatile
        private var instance: MpvLibrary? = null

        fun load(): MpvLibrary {
            instance?.let { return it }
            synchronized(this) {
                instance?.let { return it }
                val loaded = Native.load("mpv", MpvLibrary::class.java)
                instance = loaded
                return loaded
            }
        }
    }
}

@Structure.FieldOrder("event_id", "error", "reply_userdata", "data")
open class MpvEvent : Structure() {
    @JvmField var event_id: Int = 0
    @JvmField var error: Int = 0
    @JvmField var reply_userdata: Long = 0L
    @JvmField var data: Pointer? = null
}

@Structure.FieldOrder("name", "format", "data")
open class MpvEventProperty(p: Pointer) : Structure(p) {
    @JvmField var name: String? = null
    @JvmField var format: Int = 0
    @JvmField var data: Pointer? = null

    init { read() }
}

@Structure.FieldOrder("playlist_entry_id")
open class MpvEventStartFile(p: Pointer) : Structure(p) {
    @JvmField var playlist_entry_id: Long = 0L

    init { read() }
}

@Structure.FieldOrder("reason", "error", "playlist_entry_id", "playlist_insert_id", "playlist_insert_num_entries")
open class MpvEventEndFile(p: Pointer) : Structure(p) {
    @JvmField var reason: Int = 0
    @JvmField var error: Int = 0
    @JvmField var playlist_entry_id: Long = 0L
    @JvmField var playlist_insert_id: Long = 0L
    @JvmField var playlist_insert_num_entries: Int = 0

    init { read() }
}

open class MpvNodeUnion : Union() {
    @JvmField var string: Pointer? = null
    @JvmField var flag: Int = 0
    @JvmField var int64: Long = 0L
    @JvmField var double_: Double = 0.0
    @JvmField var list: Pointer? = null
}

@Structure.FieldOrder("u", "format")
open class MpvNode : Structure {
    @JvmField var u: MpvNodeUnion = MpvNodeUnion()
    @JvmField var format: Int = 0

    constructor() : super()
    constructor(p: Pointer) : super(p) { read() }
}

@Structure.FieldOrder("num", "values", "keys")
open class MpvNodeList(p: Pointer) : Structure(p) {
    @JvmField var num: Int = 0
    @JvmField var values: Pointer? = null
    @JvmField var keys: Pointer? = null

    init { read() }
}

fun Pointer.readInt32(): Int = getInt(0)
fun Pointer.readInt64(): Long = getLong(0)
fun Pointer.readDouble(): Double = getDouble(0)
fun Pointer.readCStringPtr(): String? = getPointer(0)?.getString(0, "UTF-8")

fun MpvLibrary.setFlagProperty(handle: Pointer, name: String, value: Boolean): Int {
    val ref = IntByReference(if (value) 1 else 0)
    return mpv_set_property(handle, name, MpvLibrary.MPV_FORMAT_FLAG, ref.pointer)
}

fun MpvLibrary.setDoubleProperty(handle: Pointer, name: String, value: Double): Int {
    val ref = DoubleByReference(value)
    return mpv_set_property(handle, name, MpvLibrary.MPV_FORMAT_DOUBLE, ref.pointer)
}

fun MpvLibrary.setInt64Option(handle: Pointer, name: String, value: Long): Int {
    val ref = LongByReference(value)
    return mpv_set_option(handle, name, MpvLibrary.MPV_FORMAT_INT64, ref.pointer)
}

fun MpvLibrary.setInt64Property(handle: Pointer, name: String, value: Long): Int {
    val ref = LongByReference(value)
    return mpv_set_property(handle, name, MpvLibrary.MPV_FORMAT_INT64, ref.pointer)
}

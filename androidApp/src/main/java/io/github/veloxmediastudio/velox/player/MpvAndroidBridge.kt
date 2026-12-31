package io.github.veloxmediastudio.velox.player

import android.view.Surface
import com.sun.jna.Native
import com.sun.jna.Pointer
import com.sun.jna.ptr.PointerByReference
import io.github.veloxmediastudio.velox.BuildConfig
import uniffi.velox_ffi.FfiEndFileReason
import uniffi.velox_ffi.FfiMpvBridge
import uniffi.velox_ffi.FfiPlayerErrorKind
import uniffi.velox_ffi.FfiPlayerEvent
import uniffi.velox_ffi.FfiPlayerSession
import uniffi.velox_ffi.FfiPropertyFormat
import uniffi.velox_ffi.FfiPropertyValue
import uniffi.velox_ffi.VeloxFfiException
import java.lang.ref.WeakReference
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * Android implementation of UniFFI `FfiMpvBridge` over `libmpv.so`,
 * directly mirroring `iosApp/Sources/VeloxPlayer/MpvSwiftBridge.swift`.
 *
 * Lock order: never acquire `handleLock` while holding `eventLock`.
 */
class MpvAndroidBridge(
    private val mpvLib: MpvLibrary = MpvLibrary.load(),
) : FfiMpvBridge {
    private val handleLock = ReentrantLock()
    private val handleCond = handleLock.newCondition()
    private var mpv: Pointer? = null
    private var activeCalls = 0
    private var destroying = false

    private val eventLock = ReentrantLock()
    private val eventCond = eventLock.newCondition()
    private var eventThread: Thread? = null
    private var eventThreadRunning = false
    private var stopRequested = false
    private var eventSession: WeakReference<FfiPlayerSession>? = null

    private var surfaceGlobalRef: Long = 0L

    init {
        val handle = mpvLib.mpv_create() ?: throw mpvError(MpvLibrary.MPV_ERROR_NOMEM)
        handleLock.withLock { mpv = handle }
    }

    /** Attaches an Android `Surface` to libmpv via JNI global ref `wid` and enables `gpu-next`. */
    fun attachSurface(surface: Surface) {
        val newRef = MpvNativeHelper.newGlobalRef(surface)
        if (newRef == 0L) return
        val oldRef = handleLock.withLock {
            val prev = surfaceGlobalRef
            surfaceGlobalRef = newRef
            prev
        }
        runCatching {
            withHandle { handle ->
                mpvLib.setInt64Property(handle, "wid", newRef)
                mpvLib.mpv_set_property_string(handle, "vo", "gpu-next")
                mpvLib.mpv_set_property_string(handle, "force-window", "yes")
            }
        }
        if (oldRef != 0L) {
            MpvNativeHelper.deleteGlobalRef(oldRef)
        }
    }

    /** Detaches the Android `Surface` cleanly before it is destroyed by SurfaceHolder. */
    fun detachSurface() {
        runCatching {
            withHandle { handle ->
                mpvLib.mpv_set_property_string(handle, "vo", "null")
                mpvLib.setInt64Property(handle, "wid", 0L)
            }
        }
        val oldRef = handleLock.withLock {
            val prev = surfaceGlobalRef
            surfaceGlobalRef = 0L
            prev
        }
        if (oldRef != 0L) {
            MpvNativeHelper.deleteGlobalRef(oldRef)
        }
    }

    // MARK: - FfiMpvBridge

    override fun setOption(name: String, value: String) {
        withHandle { handle ->
            val rc = mpvLib.mpv_set_option_string(handle, name, value)
            if (rc < 0) throw mpvError(rc)
        }
    }

    override fun setPropertyString(name: String, value: String) {
        withHandle { handle ->
            val rc = mpvLib.mpv_set_property_string(handle, name, value)
            if (rc < 0) throw mpvError(rc)
        }
    }

    override fun setPropertyBool(name: String, value: Boolean) {
        withHandle { handle ->
            val rc = mpvLib.setFlagProperty(handle, name, value)
            if (rc < 0) throw mpvError(rc)
        }
    }

    override fun setPropertyDouble(name: String, value: Double) {
        withHandle { handle ->
            val rc = mpvLib.setDoubleProperty(handle, name, value)
            if (rc < 0) throw mpvError(rc)
        }
    }

    override fun command(args: List<String>) {
        withHandle { handle ->
            val argv = Array<String?>(args.size + 1) { idx -> args.getOrNull(idx) }
            val rc = mpvLib.mpv_command(handle, argv)
            if (rc < 0) throw mpvError(rc)
        }
    }

    override fun initialize() {
        withHandle { handle ->
            val rc = mpvLib.mpv_initialize(handle)
            if (rc < 0) throw mpvError(rc)
            if (BuildConfig.DEBUG) {
                mpvLib.mpv_request_log_messages(handle, "warn")
            }
        }
    }

    override fun observeProperty(name: String, format: FfiPropertyFormat) {
        withHandle { handle ->
            val mpvFmt = when (format) {
                FfiPropertyFormat.FLAG -> MpvLibrary.MPV_FORMAT_FLAG
                FfiPropertyFormat.INT64 -> MpvLibrary.MPV_FORMAT_INT64
                FfiPropertyFormat.DOUBLE -> MpvLibrary.MPV_FORMAT_DOUBLE
                FfiPropertyFormat.STRING -> MpvLibrary.MPV_FORMAT_STRING
            }
            val rc = mpvLib.mpv_observe_property(handle, 0L, name, mpvFmt)
            if (rc < 0) throw mpvError(rc)
        }
    }

    override fun loadFile(args: List<String>): Long = withHandle { handle ->
        val argv = Array<String?>(args.size + 1) { idx -> args.getOrNull(idx) }
        val reply = MpvNode()
        val rc = mpvLib.mpv_command_ret(handle, argv, reply)
        if (rc < 0) throw mpvError(rc)
        try {
            reply.read()
            extractMapInt64(reply, "playlist_entry_id")
                ?: throw mpvError(MpvLibrary.MPV_ERROR_INVALID_PARAMETER)
        } finally {
            mpvLib.mpv_free_node_contents(reply)
        }
    }

    override fun getPropertyString(name: String): String? = withHandle { handle ->
        val outPtr = PointerByReference()
        val rc = mpvLib.mpv_get_property(handle, name, MpvLibrary.MPV_FORMAT_STRING, outPtr)
        if (rc < 0) {
            if (rc == MpvLibrary.MPV_ERROR_PROPERTY_UNAVAILABLE || rc == MpvLibrary.MPV_ERROR_PROPERTY_NOT_FOUND) {
                return@withHandle null
            }
            throw mpvError(rc)
        }
        val ptr = outPtr.value ?: return@withHandle null
        try {
            ptr.getString(0, "UTF-8")
        } finally {
            mpvLib.mpv_free(ptr)
        }
    }

    // MARK: - Event loop

    fun startEventLoop(session: FfiPlayerSession) {
        val threadToStart = eventLock.withLock {
            eventSession = WeakReference(session)
            if (eventThreadRunning) return
            stopRequested = false
            eventThreadRunning = true
            Thread({ runEventLoop() }, "velox-mpv-events").also { eventThread = it }
        }
        threadToStart.start()
    }

    fun stopEventLoop() {
        val (running, thread) = eventLock.withLock {
            stopRequested = true
            eventThreadRunning to eventThread
        }
        if (running) {
            runCatching { withHandle { mpvLib.mpv_wakeup(it) } }
        }
        if (running && thread != null && thread !== Thread.currentThread()) {
            eventLock.withLock {
                while (eventThreadRunning) {
                    runCatching { eventCond.await() }
                }
            }
        }
        eventLock.withLock {
            eventThread = null
            eventSession = null
        }
    }

    private fun runEventLoop() {
        try {
            val handle = handleLock.withLock { mpv } ?: return
            while (true) {
                if (eventLock.withLock { stopRequested }) break
                val event = mpvLib.mpv_wait_event(handle, -1.0) ?: continue
                if (eventLock.withLock { stopRequested }) break
                event.read()
                if (event.event_id == MpvLibrary.MPV_EVENT_NONE) continue
                handleEvent(event)
            }
        } finally {
            eventLock.withLock {
                eventThreadRunning = false
                eventThread = null
                eventCond.signalAll()
            }
        }
    }

    private fun handleEvent(event: MpvEvent) {
        when (event.event_id) {
            MpvLibrary.MPV_EVENT_PROPERTY_CHANGE -> {
                val ptr = event.data ?: return
                val prop = MpvEventProperty(ptr)
                val name = prop.name ?: return
                val value = convertPropertyValue(prop)
                deliverToSession { it.onPropertyChanged(name, value) }
            }
            MpvLibrary.MPV_EVENT_START_FILE -> {
                val entryId = event.data?.let { MpvEventStartFile(it).playlist_entry_id } ?: 0L
                deliverToSession { it.onEvent(FfiPlayerEvent.StartFile(entryId)) }
            }
            MpvLibrary.MPV_EVENT_FILE_LOADED -> deliverToSession { it.onEvent(FfiPlayerEvent.FileLoaded) }
            MpvLibrary.MPV_EVENT_SEEK -> deliverToSession { it.onEvent(FfiPlayerEvent.Seek) }
            MpvLibrary.MPV_EVENT_PLAYBACK_RESTART -> deliverToSession { it.onEvent(FfiPlayerEvent.PlaybackRestart) }
            MpvLibrary.MPV_EVENT_END_FILE -> {
                var entryId = 0L
                var reason = FfiEndFileReason.UNKNOWN
                var errorCode = 0L
                event.data?.let { ptr ->
                    val end = MpvEventEndFile(ptr)
                    entryId = end.playlist_entry_id
                    errorCode = end.error.toLong()
                    reason = when (end.reason) {
                        MpvLibrary.MPV_END_FILE_REASON_EOF -> FfiEndFileReason.EOF
                        MpvLibrary.MPV_END_FILE_REASON_STOP -> FfiEndFileReason.STOP
                        MpvLibrary.MPV_END_FILE_REASON_QUIT -> FfiEndFileReason.QUIT
                        MpvLibrary.MPV_END_FILE_REASON_ERROR -> FfiEndFileReason.ERROR
                        MpvLibrary.MPV_END_FILE_REASON_REDIRECT -> FfiEndFileReason.REDIRECT
                        else -> FfiEndFileReason.UNKNOWN
                    }
                }
                deliverToSession { it.onEvent(FfiPlayerEvent.EndFile(entryId, reason, errorCode)) }
            }
            MpvLibrary.MPV_EVENT_SHUTDOWN -> deliverToSession { it.onEvent(FfiPlayerEvent.Shutdown) }
        }
    }

    private fun deliverToSession(block: (FfiPlayerSession) -> Unit) {
        val session = eventLock.withLock { eventSession?.get() } ?: return
        runCatching { block(session) }
    }

    private fun convertPropertyValue(prop: MpvEventProperty): FfiPropertyValue {
        val data = prop.data ?: return FfiPropertyValue.Unavailable
        return when (prop.format) {
            MpvLibrary.MPV_FORMAT_FLAG -> FfiPropertyValue.Flag(data.readInt32() != 0)
            MpvLibrary.MPV_FORMAT_INT64 -> FfiPropertyValue.Int64(data.readInt64())
            MpvLibrary.MPV_FORMAT_DOUBLE -> FfiPropertyValue.Double(data.readDouble())
            MpvLibrary.MPV_FORMAT_STRING -> data.readCStringPtr()?.let { FfiPropertyValue.Text(it) } ?: FfiPropertyValue.Unavailable
            else -> FfiPropertyValue.Unavailable
        }
    }

    // MARK: - Teardown

    fun terminateMpv() {
        stopEventLoop()
        detachSurface()
        destroyHandle()
    }

    private fun destroyHandle() {
        val handle = handleLock.withLock {
            if (destroying) return
            destroying = true
            while (activeCalls > 0) {
                runCatching { handleCond.await() }
            }
            val current = mpv
            mpv = null
            handleCond.signalAll()
            current
        }
        if (handle != null) {
            mpvLib.mpv_terminate_destroy(handle)
        }
    }

    private inline fun <T> withHandle(block: (Pointer) -> T): T {
        val handle = handleLock.withLock {
            while (destroying && mpv != null) {
                runCatching { handleCond.await() }
            }
            val h = mpv
            if (h == null || destroying) throw mpvError(MpvLibrary.MPV_ERROR_UNINITIALIZED)
            activeCalls++
            h
        }
        return try {
            block(handle)
        } finally {
            handleLock.withLock {
                activeCalls--
                if (activeCalls == 0) handleCond.signalAll()
            }
        }
    }

    private fun extractMapInt64(node: MpvNode, key: String): Long? {
        if (node.format != MpvLibrary.MPV_FORMAT_NODE_MAP) return null
        node.u.setType(Pointer::class.java)
        node.u.read()
        val listPtr = node.u.list ?: return null
        val list = MpvNodeList(listPtr)
        val keysPtr = list.keys ?: return null
        val valuesPtr = list.values ?: return null
        val nodeSize = MpvNode().size().toLong()
        val ptrSize = Native.POINTER_SIZE.toLong()
        for (i in 0 until list.num) {
            val kPtr = keysPtr.getPointer(i * ptrSize) ?: continue
            if (kPtr.getString(0, "UTF-8") == key) {
                val entryNode = MpvNode(valuesPtr.share(i * nodeSize))
                return when (entryNode.format) {
                    MpvLibrary.MPV_FORMAT_INT64 -> {
                        entryNode.u.setType(Long::class.javaPrimitiveType)
                        entryNode.u.read()
                        entryNode.u.int64
                    }
                    MpvLibrary.MPV_FORMAT_DOUBLE -> {
                        entryNode.u.setType(Double::class.javaPrimitiveType)
                        entryNode.u.read()
                        entryNode.u.double_.toLong()
                    }
                    else -> null
                }
            }
        }
        return null
    }

    private fun mpvError(code: Int): VeloxFfiException {
        val msg = runCatching { mpvLib.mpv_error_string(code) }.getOrNull() ?: "mpv error $code"
        return VeloxFfiException.Playback(FfiPlayerErrorKind.OTHER, code.toLong(), msg)
    }
}

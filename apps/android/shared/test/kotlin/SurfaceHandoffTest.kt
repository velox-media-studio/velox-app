package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.player.LogInterval
import io.github.veloxmediastudio.velox.player.SurfaceLease
import io.github.veloxmediastudio.velox.player.bottomControlsMargin
import io.github.veloxmediastudio.velox.player.runAndWait
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

class SurfaceHandoffTest {
    @Test
    fun aLateReleaseOfTheOldSurfaceKeepsTheNewOne() {
        val lease = SurfaceLease<Any>()
        val old = Any()
        val new = Any()
        lease.offer(old)
        lease.offer(new)
        assertFalse(lease.release(old))
        assertTrue(lease.isCurrent(new))
        assertTrue(lease.release(new))
        assertNull(lease.current)
    }

    @Test
    fun theSurfaceIsReleasedAfterPlaybackStoppedAndBeforeTheCallReturns() {
        val executor = Executors.newSingleThreadExecutor()
        val steps = Collections.synchronizedList(mutableListOf<String>())
        executor.execute {
            Thread.sleep(50)
            steps.add("stop")
        }
        assertTrue(executor.runAndWait(5_000) { steps.add("detach") })
        assertEquals(listOf("stop", "detach"), steps.toList())
        executor.shutdown()
    }

    @Test
    fun aBusyPlayerThreadDoesNotHoldTheCallerAndStillReleasesLater() {
        val executor = Executors.newSingleThreadExecutor()
        val gate = CountDownLatch(1)
        val detached = CountDownLatch(1)
        executor.execute { gate.await() }
        assertFalse(executor.runAndWait(50) { detached.countDown() })
        gate.countDown()
        assertTrue(detached.await(5, TimeUnit.SECONDS))
        executor.shutdown()
    }

    @Test
    fun aFailedReleaseIsReported() {
        val executor = Executors.newSingleThreadExecutor()
        assertFalse(executor.runAndWait(5_000) { error("no window") })
        executor.shutdown()
    }

    @Test
    fun logLinesAreSpacedOut() {
        val interval = LogInterval(5_000)
        assertTrue(interval.allow(0))
        assertFalse(interval.allow(4_999))
        assertTrue(interval.allow(5_000))
    }

    @Test
    fun theSeekBarStaysClearOfGestureStripsAndCutouts() {
        assertEquals(20f, bottomControlsMargin(20f, 8f, 0f, 0f, 0f))
        assertEquals(38f, bottomControlsMargin(20f, 8f, 30f, 0f, 0f))
        assertEquals(57f, bottomControlsMargin(20f, 8f, 30f, 49f, 0f))
        assertEquals(20f, bottomControlsMargin(20f, 8f, 4f))
    }
}

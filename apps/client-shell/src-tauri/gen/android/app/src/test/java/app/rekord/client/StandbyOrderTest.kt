package app.rekord.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The order in which [RekordStandby] plays the queue without the page. */
class StandbyOrderTest {
    @Test
    fun nextFollowsTheRepeatMode() {
        assertEquals(1, StandbyOrder.next(0, 3, "all", skipped = false))
        assertEquals("starts over", 0, StandbyOrder.next(2, 3, "all", skipped = false))
        assertNull("the queue ends", StandbyOrder.next(2, 3, "off", skipped = false))
        assertEquals("same track again", 1, StandbyOrder.next(1, 3, "one", skipped = false))
        assertEquals("but NEXT still moves on", 2, StandbyOrder.next(1, 3, "one", skipped = true))
        assertNull(StandbyOrder.next(0, 0, "all", skipped = false))
    }

    @Test
    fun previousRestartsATrackAlreadyUnderWay() {
        assertEquals(1, StandbyOrder.previous(1, 3, "all", positionMs = 40_000L))
        assertEquals(0, StandbyOrder.previous(1, 3, "all", positionMs = 1_000L))
        assertEquals(2, StandbyOrder.previous(0, 3, "all", positionMs = 0L))
        assertEquals(0, StandbyOrder.previous(0, 3, "off", positionMs = 0L))
    }

    @Test
    fun aTunnelIsWaitedOutABadFileIsNot() {
        val waits = (1..5).map { StandbyOrder.retryDelayMs(it) }
        assertEquals(listOf(1_000L, 3_000L, 8_000L, 20_000L, null), waits)
    }
}

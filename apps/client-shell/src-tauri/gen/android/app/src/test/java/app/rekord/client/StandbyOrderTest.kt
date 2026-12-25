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
    fun previousGoesBackPastWhatDoesNotPlay() {
        fun before(index: Int, repeat: String, positionMs: Long = 0L, there: Set<Int>) =
            StandbyOrder.previousThere(index, 4, repeat, positionMs) { it in there }
        assertEquals(0, before(3, "all", there = setOf(0, 3)))
        assertEquals("round the queue", 3, before(0, "all", there = setOf(0, 3)))
        assertEquals("starts over first", 3, before(3, "all", positionMs = 40_000L, there = setOf(0, 3)))
        assertEquals("nothing before it", 2, before(2, "off", there = setOf(2, 3)))
        assertEquals("nothing else at all", 1, before(1, "all", there = setOf(1)))
        assertEquals("not even this one", 1, before(1, "all", there = emptySet()))
    }

    @Test
    fun aTunnelIsWaitedOutABadFileIsNot() {
        val waits = (1..5).map { StandbyOrder.retryDelayMs(it) }
        assertEquals(listOf(1_000L, 3_000L, 8_000L, 20_000L, null), waits)
        assertNull("a file does not come back by waiting", StandbyOrder.retryDelayMs(1, file = true))
    }

    @Test
    fun aCardTakenOutIsPassedOver() {
        val onCard = setOf(1, 2, 3)
        fun after(index: Int, repeat: String, gone: Set<Int> = onCard) =
            StandbyOrder.nextThere(index, 5, repeat) { it !in gone }
        assertEquals(4, after(1, "all"))
        assertEquals(0, after(4, "all"))
        assertEquals("over, not back to the start", null, after(4, "off"))
        assertEquals("one track on repeat does not hold the music", 4, after(1, "one"))
        assertNull("nothing left", after(0, "all", gone = (0..4).toSet()))
        assertNull(StandbyOrder.nextThere(0, 0, "all") { true })
    }
}

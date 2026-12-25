package app.rekord.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** When [RekordStandby] gives up a file that makes no sound and says nothing. */
class StandbyStallTest {
    /** Seconds until it says stuck; null = never, in ten minutes. */
    private fun stuckAfter(position: (Long) -> Long): Int? {
        val stall = StandbyStall()
        stall.from(0L, position(0L))
        return (1..600).firstOrNull { stall.stuck(it * 1000L, position(it * 1000L)) }
    }

    @Test
    fun aSongThatPlaysIsLeftAlone() {
        assertEquals(null, stuckAfter { it })
        assertEquals("slow to start", null, stuckAfter { maxOf(0L, it - 1_200L) })
        assertEquals("positions in steps", null, stuckAfter { it / 1_000L * 1_000L })
        assertEquals("a car slow to connect", null, stuckAfter { maxOf(0L, it - 4_800L) })
        assertEquals("one gap", null, stuckAfter { if (it < 60_000L) it else it - 2_000L })
    }

    @Test
    fun aFileWithoutADecoderIsGivenUp() {
        assertEquals("still", 10, stuckAfter { 33_000L })
        // As measured on a Xiaomi with an ALAC file: 22 seconds in 36.
        assertEquals("by fits and starts", 10, stuckAfter { it * 6 / 10 })
    }

    @Test
    fun aPauseOrASeekIsNotAStall() {
        val stall = StandbyStall()
        stall.from(0L, 50_000L)
        assertFalse(stall.stuck(5_000L, 55_000L))
        stall.from(60_000L, 55_000L)
        assertFalse("resumed a minute later", stall.stuck(65_000L, 60_000L))
        stall.from(66_000L, 1_000L)
        assertFalse("moved back", stall.stuck(71_000L, 6_000L))
        assertFalse("asked again at once", stall.stuck(71_100L, 6_000L))
    }

    @Test
    fun aSongPlaysOnlyOnceItMoves() {
        val stall = StandbyStall()
        stall.from(0L, 0L)
        assertEquals(5_000L, stall.waitMs(0L))
        stall.stuck(3_000L, 3_000L)
        assertFalse("too early to say", stall.plays)
        assertEquals("the beat of the service puts nothing off", 2_000L, stall.waitMs(3_000L))
        stall.stuck(5_000L, 4_800L)
        assertTrue(stall.plays)
        stall.stuck(10_000L, 5_000L)
        assertFalse(stall.plays)
        assertEquals(0L, stall.waitMs(60_000L))
    }
}

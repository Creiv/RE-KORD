package app.rekord.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The notification and the session are redrawn only when they would look different. */
class DrawnMediaTest {
    private val look = MediaLook(
        title = "Song",
        artist = "Artist",
        album = "Album",
        durationMs = 200_000L,
        playing = true,
        art = null,
        castTarget = null,
        opensToResume = false,
    )

    @Test
    fun aMinuteOfPlaybackIsDrawnOnce() {
        val drawn = DrawnMedia()
        var looks = 0
        var positions = 0
        for (s in 0..60 step 5) {
            if (drawn.show(look.copy(), 50_000L + s * 1_000L)) looks++
            // The page's clock and Android's are never in step to the millisecond.
            if (drawn.move(s * 1_000L + s % 7 * 100L, playing = true, now = 50_000L + s * 1_000L)) positions++
        }
        assertEquals(1, looks)
        assertEquals(1, positions)
    }

    @Test
    fun whateverShowsIsDrawn() {
        val drawn = DrawnMedia()
        assertTrue(drawn.show(look, 0L))
        val cover = Any()
        for (next in listOf(
            look.copy(title = "Other"),
            look.copy(art = cover),
            look.copy(playing = false),
            look.copy(durationMs = 1L),
            look.copy(castTarget = "TV"),
            look.copy(opensToResume = true),
        )) {
            assertTrue("$next", drawn.show(next, 0L))
            assertFalse("$next again", drawn.show(next.copy(), 0L))
        }
        drawn.forget()
        assertTrue(drawn.show(look, 0L))
    }

    /** The last of a burst of updates may be one Android dropped. */
    @Test
    fun aChangeIsDrawnOnceMoreWhenThingsAreQuiet() {
        val drawn = DrawnMedia()
        assertFalse("nothing shown yet", drawn.settle(10_000L))
        for (n in 1..20) {
            val now = 20_000L + n * 100L
            assertTrue(drawn.show(look.copy(title = "Song $n"), now))
            assertFalse("in the burst", drawn.settle(now + 90L))
        }
        assertTrue(drawn.settle(27_000L))
        assertFalse("once", drawn.settle(32_000L))
        assertTrue(drawn.show(look.copy(playing = false), 33_000L))
        drawn.forget()
        assertFalse("cleared", drawn.settle(60_000L))
    }

    @Test
    fun seeksStallsAndPausesMoveThePosition() {
        val drawn = DrawnMedia()
        assertTrue(drawn.move(0L, playing = true, now = 1_000L))
        assertFalse(drawn.move(5_000L, playing = true, now = 6_000L))
        assertTrue("seek", drawn.move(90_000L, playing = true, now = 7_000L))
        assertTrue("stalled for 5 s", drawn.move(91_000L, playing = true, now = 13_000L))
        assertTrue("pause", drawn.move(92_000L, playing = false, now = 14_000L))
        assertFalse("still paused", drawn.move(92_000L, playing = false, now = 900_000L))
        assertTrue("play", drawn.move(92_000L, playing = true, now = 900_100L))
        // Slow drift adds up: it is measured from the last position sent.
        assertFalse(drawn.move(92_900L, playing = true, now = 902_000L))
        assertTrue(drawn.move(94_000L, playing = true, now = 904_000L))
    }

    @Test
    fun aNewTrackFromTheStartIsAMove() {
        val drawn = DrawnMedia()
        drawn.move(180_000L, playing = true, now = 0L)
        assertTrue(drawn.move(0L, playing = true, now = 5_000L))
        drawn.forget()
        assertTrue(drawn.move(0L, playing = true, now = 5_000L))
    }
}

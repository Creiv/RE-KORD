package app.rekord.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What [RekordStandby] does with songs that do not play. */
class StandbyFailuresTest {
    private val failures = StandbyFailures()

    private fun path(i: Int) = "A/B/$i.m4a"

    /**
     * Plays a queue of files as [RekordStandby] does, up to [songs] songs heard: the ones
     * opened, in order. The player opens them all, and only [good] ones make a sound.
     */
    private fun drive(from: Int, size: Int, repeat: String = "all", songs: Int = 1, good: (Int) -> Boolean): List<Int> {
        val asked = mutableListOf<Int>()
        var heard = 0
        var at: Int? = from
        fun next(index: Int) = StandbyOrder.nextThere(index, size, repeat) { !failures.passesOver(path(it)) }
        failures.startOver()
        while (at != null && heard < songs) {
            val index: Int = at
            check(asked.size < 1_000) { "it never stops" }
            asked += index
            failures.firstTry()
            failures.opening()
            failures.opened()
            if (good(index)) {
                heard += 1
                failures.plays(path(index))
                at = next(index)
            } else {
                assertNull(failures.retryDelayMs(file = true))
                at = failures.giveUp(path(index), file = true, there = true) { next(index) }
            }
        }
        return asked
    }

    @Test
    fun aQueueThatDoesNotPlayComesToAnEnd() {
        assertEquals("one song", listOf(0), drive(0, size = 1) { false })
        assertEquals("on repeat", listOf(0), drive(0, size = 1, repeat = "one") { false })
        assertEquals("an album", listOf(1, 2, 0), drive(1, size = 3) { false })
    }

    @Test
    fun anAlbumThatDoesNotPlayIsPassedOverOnce() {
        assertEquals((0..12).toList(), drive(0, size = 14) { it >= 12 })
        assertEquals("the second time round", listOf(12, 13, 12), drive(12, size = 14, songs = 3) { it >= 12 })
    }

    @Test
    fun silenceDoesNotLastForEver() {
        val first = drive(0, size = 500) { false }
        assertEquals(StandbyFailures.MAX_MUTE, first.size)
        val second = drive(first.last(), size = 500) { false }
        assertEquals("a play goes on from there", first.last() + StandbyFailures.MAX_MUTE - 1, second.last())
    }

    @Test
    fun songsPassedOverByMistakeComeBack() {
        // The car let no sound out for as long as the queue lasted.
        drive(0, size = 3) { false }
        assertEquals("all there again", listOf(2, 0, 1, 2), drive(2, size = 3, songs = 4) { true })
        failures.giveUp(path(1), file = true, there = true) { 2 }
        assertFalse("it had played", failures.passesOver(path(1)))
        failures.opening()
        failures.giveUp(path(1), file = true, there = true) { 2 }
        assertTrue(failures.passesOver(path(1)))
        failures.plays(path(1))
        assertFalse("asked for by hand, and it plays", failures.passesOver(path(1)))
    }

    @Test
    fun aFileWithNothingInItIsNotASongThatPlayed() {
        failures.opening()
        failures.opened()
        assertTrue(failures.endedEmpty(0L, 210_000L))
        assertTrue("not known how long", failures.endedEmpty(0L, 0L))
        assertFalse("half a second is all there is", failures.endedEmpty(480L, 500L))
        assertFalse("taken up near its end", failures.endedEmpty(200_000L, 210_000L))
        failures.plays(path(0))
        assertFalse("a player that says 0 once it is over", failures.endedEmpty(0L, 210_000L))
    }

    @Test
    fun aFileOfACardTakenOutIsNotHeldAgainstIt() {
        failures.opening()
        assertEquals(1, failures.giveUp(path(0), file = true, there = false) { 1 })
        assertFalse(failures.passesOver(path(0)))
    }

    /** Tries until the song of the hub is given up. */
    private fun tries(opens: Boolean): Int {
        var n = 0
        failures.firstTry()
        do {
            n += 1
            check(n < 100) { "tried for ever" }
            failures.opening()
            if (opens) failures.opened()
        } while (failures.retryDelayMs(file = false) != null)
        return n
    }

    @Test
    fun aSongOfTheHubThatOnlyOpensIsGivenUp() {
        assertEquals("not tried for ever", 5, tries(opens = true))
        // The hub answers: it is the song, or a bad network, and the next one may play.
        repeat(5) {
            tries(opens = true)
            assertEquals(1, failures.giveUp(path(0), file = false, there = true) { 1 })
        }
        assertFalse("another day it may play", failures.passesOver(path(0)))
    }

    @Test
    fun aHubThatIsGoneIsNotAskedForTheWholeQueue() {
        val left = (1..StandbyFailures.MAX_GIVEN_UP).map {
            assertEquals(5, tries(opens = false))
            failures.giveUp(path(it), file = false, there = true) { 9 }
        }
        assertEquals(listOf(9, 9, null), left)
    }
}

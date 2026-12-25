package app.rekord.client

import kotlin.math.abs

/** Everything the media session and the notification show, apart from the position. */
data class MediaLook(
    val title: String,
    val artist: String,
    val album: String,
    val durationMs: Long,
    val playing: Boolean,
    /** The cover bitmap, compared by identity. */
    val art: Any?,
    val castTarget: String?,
    /** Tapping it opens the app and resumes. */
    val opensToResume: Boolean,
)

/**
 * What was drawn last. The page sends its state every 5 seconds of playback, and
 * nearly always only the position has moved, which Android works out by itself from
 * the last one it got. Metadata with the cover in them go through the system to
 * everyone who listens (lock screen, Bluetooth, the maker's own controls), 720 times
 * an hour with the screen off: they are sent when there is something to show.
 */
class DrawnMedia {
    private var look: MediaLook? = null
    private var lookAt = 0L
    private var settled = true
    private var positionMs = -1L
    private var positionAt = 0L
    private var running = false

    /** Is [next] different from what is shown? From now on it is what is shown. */
    fun show(next: MediaLook, now: Long): Boolean {
        if (next == look) return false
        look = next
        lookAt = now
        settled = false
        return true
    }

    /**
     * Once more, a moment after the last change. Android drops the updates of a
     * notification that come in a burst (over five a second: Next pressed again
     * and again), the last one too, and another track would stay on show.
     */
    fun settle(now: Long): Boolean {
        if (settled || now - lookAt < SETTLE_MS) return false
        settled = true
        return true
    }

    /**
     * Is [nextMs] away from where the listeners already believe the track is (a
     * seek, a stall, another track)? From now on they count from here.
     */
    fun move(nextMs: Long, playing: Boolean, now: Long): Boolean {
        val expected = if (running) positionMs + (now - positionAt) else positionMs
        if (positionMs >= 0L && playing == running && abs(nextMs - expected) <= POSITION_SLACK_MS) return false
        positionMs = nextMs
        positionAt = now
        running = playing
        return true
    }

    /** The session was cleared: the next state is drawn in full. */
    fun forget() {
        look = null
        settled = true
        positionMs = -1L
    }

    companion object {
        const val POSITION_SLACK_MS = 1_500L
        private const val SETTLE_MS = 3_000L
    }
}

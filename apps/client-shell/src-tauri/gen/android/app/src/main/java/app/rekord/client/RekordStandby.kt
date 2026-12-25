package app.rekord.client

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileInputStream

/**
 * One track of the queue the page left with the shell, ready to play: from the hub
 * ([url]) or, in RE-KORD LITE, from its [file] on this device, which needs neither a
 * hub nor the network. At least one of the two is there; the file wins.
 */
data class StandbyTrack(
    val path: String,
    val url: String?,
    val file: String?,
    val title: String,
    val artist: String,
    val album: String,
    val artworkUrl: String?,
    val durationMs: Long,
)

/** Which track comes next. Plain Kotlin, covered by `StandbyOrderTest`. */
object StandbyOrder {
    /** After [index] ended or was skipped; null = the queue is over. */
    fun next(index: Int, size: Int, repeat: String, skipped: Boolean): Int? = when {
        size <= 0 -> null
        repeat == "one" && !skipped -> index
        index + 1 < size -> index + 1
        repeat == "off" -> null
        else -> 0
    }

    /**
     * [next] among the tracks that [there] can still be played: with a card taken out
     * all of its tracks are passed over at once. Null = none left.
     */
    fun nextThere(index: Int, size: Int, repeat: String, there: (Int) -> Boolean): Int? {
        var at = index
        repeat(size) {
            at = next(at, size, repeat, skipped = true) ?: return null
            if (there(at)) return at
        }
        return null
    }

    /** "Previous" restarts a track that has been playing for a while, as in the app. */
    fun previous(index: Int, size: Int, repeat: String, positionMs: Long): Int = when {
        positionMs > RESTART_AFTER_MS || size <= 0 -> index
        index > 0 -> index - 1
        repeat == "off" -> 0
        else -> size - 1
    }

    /**
     * [previous], going back past what cannot be played: landing on it would only come
     * forward again. With nothing to go back to the track of now starts over.
     */
    fun previousThere(index: Int, size: Int, repeat: String, positionMs: Long, there: (Int) -> Boolean): Int {
        var at = previous(index, size, repeat, positionMs)
        repeat(size) {
            if (at == index || there(at)) return at
            at = previous(at, size, repeat, 0L).takeIf { it != at } ?: return index
        }
        return index
    }

    /**
     * Wait before trying a track again after a network error; null = give the track up.
     * A file on this device that cannot be read now cannot be read in a second either.
     */
    fun retryDelayMs(failures: Int, file: Boolean = false): Long? = when {
        file -> null
        failures == 1 -> 1_000L
        failures == 2 -> 3_000L
        failures == 3 -> 8_000L
        failures == 4 -> 20_000L
        else -> null
    }

    const val RESTART_AFTER_MS = 3_000L
}

/**
 * Tells a file that plays from one that only says so. Some phones announce a decoder
 * for Apple Lossless that never starts: MediaPlayer reports neither sound nor error,
 * and the position stands still or moves by fits and starts. Plain Kotlin, covered by
 * `StandbyStallTest`.
 */
class StandbyStall {
    private var sinceMs = 0L
    private var fromMs = 0L
    private var slow = 0

    /** Something is wrong, and it takes another look to say so. */
    val suspect: Boolean
        get() = slow > 0

    /** The last look found it playing as it should. */
    var plays = false
        private set

    /** Playing from here: a start, or a seek. */
    fun from(nowMs: Long, positionMs: Long) {
        sinceMs = nowMs
        fromMs = positionMs
        slow = 0
        plays = false
    }

    /** How long until the next look has something to say. */
    fun waitMs(nowMs: Long): Long = maxOf(0L, sinceMs + WINDOW_MS - nowMs)

    /** Asked every now and then while the track should be playing. */
    fun stuck(nowMs: Long, positionMs: Long): Boolean {
        val elapsed = nowMs - sinceMs
        if (elapsed < WINDOW_MS) return false
        val moved = positionMs - fromMs
        sinceMs = nowMs
        fromMs = positionMs
        // Twice in a row: a car that is slow to connect holds a good song for a while too.
        slow = if (moved * 10 < elapsed * 8) slow + 1 else 0
        plays = slow == 0
        return slow >= 2
    }

    companion object {
        const val WINDOW_MS = 5_000L
    }
}

/**
 * What to do with a track that does not play: try it again, go on to another one, or
 * stop. A player that opens a file has not played it yet: what failed is only forgotten
 * once something is heard, or a queue of bad files would go round for ever. Plain
 * Kotlin, covered by `StandbyFailuresTest`.
 */
class StandbyFailures {
    /** Of the track of now, in a row. */
    private var tries = 0
    /** Tracks that did not even open, in a row: the hub is gone, not one bad song. */
    private var givenUp = 0
    /** Tracks given up in a row that opened, or are files, with nothing heard. */
    private var mute = 0
    private var opened = false
    private var heard = false
    private val undecodable = HashSet<String>()

    /** A file that this device turned out not to play. */
    fun passesOver(path: String): Boolean = path in undecodable

    /** Music was asked for by hand. */
    fun startOver() {
        tries = 0
        givenUp = 0
        mute = 0
    }

    /** Another track, or the network is back: the tries are counted again. */
    fun firstTry() {
        tries = 0
    }

    /** The track of now goes to the player, for the first time or again. */
    fun opening() {
        opened = false
        heard = false
    }

    /** The player has it, which is not to say that it plays. */
    fun opened() {
        opened = true
        givenUp = 0
    }

    /** It plays, or did to its end. */
    fun plays(path: String) {
        heard = true
        startOver()
        undecodable.remove(path)
    }

    /**
     * Over at [positionMs], before anything was heard: an empty or broken file, unless
     * it is a song that lasts no longer ([durationMs], 0 = not known).
     */
    fun endedEmpty(positionMs: Long, durationMs: Long): Boolean =
        !heard && positionMs < EMPTY_MS && durationMs !in 1L until EMPTY_MS

    /** It failed: wait this long and try it again, or null = give it up. */
    fun retryDelayMs(file: Boolean): Long? {
        tries += 1
        return StandbyOrder.retryDelayMs(tries, file)
    }

    /**
     * Given up: the track to go on with, null = stop. [file]: it is on this device, and
     * still [there]. [next] is asked once this one is passed over.
     */
    fun giveUp(path: String, file: Boolean, there: Boolean, next: () -> Int?): Int? {
        when {
            !file && !opened -> givenUp += 1
            !heard -> {
                mute += 1
                if (file && there) undecodable.add(path)
            }
        }
        val to = next()
        // None is left. It may as well be the phone, or the car, that lets no sound out:
        // the next play finds them all again.
        if (to == null) forget()
        return to?.takeIf { givenUp < MAX_GIVEN_UP && mute < MAX_MUTE }
    }

    /** A file passed over by mistake is not lost for as long as the service lives. */
    fun forget() = undecodable.clear()

    companion object {
        const val MAX_GIVEN_UP = 3
        /** At ten seconds each: the silence after which a page is let go too. */
        const val MAX_MUTE = 60
        private const val EMPTY_MS = 1_000L
    }
}

/**
 * Plays the queue when there is no page to do it.
 *
 * The app's player lives in the page, and the page lives in the activity. Phones close
 * apps in the background (memory, the "clean" button, an update of the system WebView),
 * and Android does not let a car PLAY open an activity again, least of all with the
 * phone locked: the service came back with the title and nobody to play it. This is
 * that somebody: the system's own MediaPlayer, the queue the page left in the app's
 * private files, the car's buttons. No visualizer, no crossfade, no lyrics: those are
 * the page's, and the page takes over (same track, same second) as soon as the app is
 * opened. While a page exists this class does nothing.
 *
 * Main thread only.
 */
class RekordStandby(private val context: Context, private val onState: (NowPlaying) -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val prefs = context.getSharedPreferences("rekord.standby", Context.MODE_PRIVATE)

    private var tracks: List<StandbyTrack> = emptyList()
    private var repeat = "all"
    private var index = 0
    private var startAtMs = 0L

    private var player: MediaPlayer? = null
    private var prepared = false
    private var pauseReason = ""
    private var focus: AudioFocusRequest? = null
    /** Paused by a short interruption (a call, the navigator): resumes by itself. */
    private var pausedByFocus = false
    private val played = LinkedHashSet<String>()
    private val stall = StandbyStall()
    private val failures = StandbyFailures()
    /** Queue received while handing over: the page's, for after it has taken over. */
    private var next: String? = null

    /** It has the sound (playing, paused or loading) and nobody has taken over yet. */
    var active = false
        private set
    /** It means to play: playing, loading, or waiting to retry. */
    var wantsPlay = false
        private set
    /** The page was asked to take over and has not sounded yet. */
    var handingOver = false
        private set

    val available: Boolean
        get() = tracks.isNotEmpty()

    /** There is progress the page does not know about (also from an earlier process). */
    val handoverPending: Boolean
        get() = available && (active || prefs.getBoolean(KEY_USED, false))

    private val retry = Runnable { open(play = true) }
    private val check = Runnable { tick() }
    private val handoverTimeout = Runnable {
        if (handingOver) RekordLog.w("standby: the page did not take over, going on here")
        handingOver = false
    }

    init {
        try {
            file(context).takeIf { it.exists() }?.let { read(JSONObject(it.readText())) }
            if (prefs.getBoolean(KEY_USED, false)) {
                index = prefs.getInt(KEY_INDEX, index).coerceIn(0, maxOf(0, tracks.size - 1))
                startAtMs = prefs.getLong(KEY_POSITION, 0L)
                val counted = JSONArray(prefs.getString(KEY_PLAYED, "[]"))
                for (i in 0 until counted.length()) played.add(counted.getString(i))
            }
        } catch (e: Exception) {
            RekordLog.w("standby: queue not readable: ${e.javaClass.simpleName}")
            tracks = emptyList()
        }
    }

    /** The page's queue changed. Kept for later, never touches the sound. */
    fun accept(json: String) {
        if (handingOver) {
            next = json
            return
        }
        // Older than what was played here meanwhile: the page sends it again after
        // it has heard about it.
        if (handoverPending) return
        try {
            val o = JSONObject(json)
            read(o)
            startAtMs = 0L
            file(context).writeText(json)
        } catch (e: Exception) {
            // Without the message: it quotes the queue, and its addresses carry the key.
            RekordLog.w("standby: queue refused: ${e.javaClass.simpleName}")
        }
    }

    private fun read(o: JSONObject) {
        val list = o.getJSONArray("tracks")
        tracks = List(list.length()) { i ->
            val t = list.getJSONObject(i)
            StandbyTrack(
                path = t.getString("path"),
                url = t.optString("url").ifEmpty { null },
                file = t.optString("file").ifEmpty { null },
                title = t.optString("title"),
                artist = t.optString("artist"),
                album = t.optString("album"),
                artworkUrl = t.optString("cover").ifEmpty { t.optString("artwork") }.ifEmpty { null },
                durationMs = t.optLong("durationMs"),
            ).also { require(it.url != null || it.file != null) { "track $i has no address and no file" } }
        }
        repeat = o.optString("repeat", "all")
        index = o.optInt("index").coerceIn(0, maxOf(0, tracks.size - 1))
    }

    /** [last]: what the page was playing when it was last heard of. */
    fun play(last: NowPlaying?) {
        if (!available) return
        if (active && wantsPlay) return
        pauseReason = ""
        pausedByFocus = false
        failures.startOver()
        if (!active) {
            active = true
            val track = tracks[index]
            if (startAtMs == 0L && last != null && last.title == track.title) startAtMs = last.positionMs
            keep()
            RekordLog.i("standby: no page, playing here (track ${index + 1} of ${tracks.size})")
        }
        val p = player
        if (p != null && prepared) {
            if (!takeFocus()) return
            wantsPlay = true
            start(p, p.currentPosition.toLong())
            report()
        } else {
            open(play = true)
        }
    }

    fun pause(reason: String) {
        if (!active) return
        main.removeCallbacks(retry)
        main.removeCallbacks(check)
        wantsPlay = false
        pauseReason = reason
        if (prepared && player?.isPlaying == true) player?.pause()
        if (reason == "user") {
            pausedByFocus = false
            dropFocus()
        }
        report()
        keep()
    }

    fun skip(forward: Boolean) {
        if (!available) return
        count()
        val to = if (forward) {
            val next = StandbyOrder.next(index, tracks.size, repeat, skipped = true) ?: return finish()
            thereFrom(next) ?: next
        } else {
            StandbyOrder.previousThere(index, tracks.size, repeat, positionMs(), ::playable)
        }
        failures.startOver()
        go(to)
    }

    fun seek(ms: Long) {
        if (!active) return
        if (prepared) player?.seekTo(ms.toInt()) else startAtMs = ms
        stall.from(SystemClock.uptimeMillis(), ms)
        report(ms)
    }

    /** The network is back: a track that was waiting to retry does it now. */
    fun onNetwork() {
        if (active && wantsPlay && !prepared && tracks[index].file == null) {
            main.removeCallbacks(retry)
            failures.firstTry()
            open(play = true)
        }
    }

    /** Every few seconds while playing: position for the session, progress on disk. */
    fun tick() {
        if (!active) return
        if (wantsPlay && prepared) {
            val track = tracks[index]
            val stuck = stall.stuck(SystemClock.uptimeMillis(), positionMs())
            if (stall.plays) failures.plays(track.path)
            // From the hub it may be waiting for the network, as long as that takes.
            if (track.file != null) {
                if (stuck) return failed("the position does not move")
                if (stall.suspect) lookAgain()
            }
        }
        count()
        report()
        keep()
    }

    /** For the page: where to go on from, and the tracks listened to meanwhile. */
    fun handover(): String {
        val track = tracks[index]
        val json = JSONObject()
            .put("path", track.path)
            .put("time", positionMs() / 1000.0)
            .put("playing", wantsPlay)
            .put("played", JSONArray(played.toList()))
            .toString()
        if (wantsPlay) {
            // Goes on until the page sounds: Chromium then takes the audio focus.
            handingOver = true
            main.removeCallbacks(handoverTimeout)
            main.postDelayed(handoverTimeout, 20_000L)
        } else {
            release()
        }
        return json
    }

    /** Silent and out of the way; the queue stays for the next time. */
    fun release() {
        main.removeCallbacks(retry)
        main.removeCallbacks(handoverTimeout)
        handingOver = false
        active = false
        wantsPlay = false
        startAtMs = 0L
        played.clear()
        failures.forget()
        closePlayer()
        dropFocus()
        prefs.edit().clear().apply()
        next?.let { json ->
            next = null
            accept(json)
        }
    }

    /** The queue was emptied: nothing left to play, now or later. */
    fun forget() {
        next = null
        release()
        tracks = emptyList()
        file(context).delete()
    }

    /** The service ends (or the process with it): keep the place. */
    fun close() {
        if (active) keep()
        main.removeCallbacksAndMessages(null)
        closePlayer()
        dropFocus()
        active = false
        wantsPlay = false
    }

    private fun go(to: Int) {
        index = to
        startAtMs = 0L
        failures.firstTry()
        val play = wantsPlay || !active
        active = true
        open(play)
        keep()
    }

    private fun finish() {
        RekordLog.i("standby: end of the queue")
        pause("user")
    }

    private fun open(play: Boolean) {
        main.removeCallbacks(retry)
        closePlayer()
        if (play && !takeFocus()) return
        wantsPlay = play
        report(startAtMs)
        if (!play) return
        val track = tracks[index]
        val p = MediaPlayer()
        player = p
        failures.opening()
        try {
            p.setAudioAttributes(ATTRIBUTES)
            p.setOnPreparedListener {
                if (player !== p) return@setOnPreparedListener
                prepared = true
                failures.opened()
                if (startAtMs > 0L) p.seekTo(startAtMs.toInt())
                if (wantsPlay) start(p, startAtMs)
                report(startAtMs)
                startAtMs = 0L
            }
            p.setOnCompletionListener {
                if (player !== p) return@setOnCompletionListener
                if (failures.endedEmpty(positionMs(), track.durationMs)) {
                    failed("over as soon as it started")
                    return@setOnCompletionListener
                }
                played.add(track.path)
                failures.plays(track.path)
                val to = StandbyOrder.next(index, tracks.size, repeat, skipped = false)?.let(::thereFrom)
                if (to == null) finish() else go(to)
            }
            p.setOnErrorListener { _, what, extra ->
                if (player === p) failed("error $what/$extra")
                true
            }
            // Opened here: given a path, the player takes what comes before a colon in a
            // name ("Mezzanine: Live") for the scheme of an address.
            if (track.file != null) {
                FileInputStream(track.file).use { p.setDataSource(it.fd) }
            } else {
                p.setDataSource(track.url)
            }
            p.prepareAsync()
        } catch (e: Exception) {
            // Without the message: it may name the address, and the address the key.
            failed(e.javaClass.simpleName)
        }
    }

    private fun start(p: MediaPlayer, at: Long) {
        p.start()
        stall.from(SystemClock.uptimeMillis(), at)
        lookAgain()
    }

    /** Before the next beat of the service: a file that makes no sound is a silence. */
    private fun lookAgain() {
        main.removeCallbacks(check)
        main.postDelayed(check, stall.waitMs(SystemClock.uptimeMillis()))
    }

    private fun failed(why: String) {
        val at = if (prepared) positionMs() else startAtMs
        closePlayer()
        startAtMs = at
        // Paused while it was loading: trying again would start the music by itself.
        if (!wantsPlay) {
            RekordLog.i("standby: $why while paused")
            return
        }
        val track = tracks[index]
        val wait = failures.retryDelayMs(file = track.file != null)
        if (wait != null) {
            RekordLog.i("standby: $why at ${at / 1000}s, trying again in ${wait / 1000}s")
            main.postDelayed(retry, wait)
            return
        }
        val to = failures.giveUp(track.path, file = track.file != null, there = isThere(track)) {
            StandbyOrder.nextThere(index, tracks.size, repeat, ::playable)
        }
        if (to == null) {
            RekordLog.w("standby: $why, nothing plays: giving up")
            pause("error")
            return
        }
        RekordLog.w("standby: $why, skipping the track")
        go(to)
    }

    /** [to], or the first after it that can be played. Null = none. */
    private fun thereFrom(to: Int): Int? =
        if (playable(to)) to else StandbyOrder.nextThere(to, tracks.size, repeat, ::playable)

    private fun playable(i: Int): Boolean = !failures.passesOver(tracks[i].path) && isThere(tracks[i])

    private fun isThere(track: StandbyTrack) = track.file == null || File(track.file).canRead()

    private fun closePlayer() {
        prepared = false
        main.removeCallbacks(check)
        val p = player ?: return
        player = null
        try {
            p.reset()
            p.release()
        } catch (e: Exception) {
            RekordLog.w("standby: player not released: ${e.message}")
        }
    }

    private fun positionMs(): Long =
        if (prepared) player?.currentPosition?.toLong() ?: startAtMs else startAtMs

    /** Heard for more than half: counts as a play, like in the page. */
    private fun count() {
        val track = tracks.getOrNull(index) ?: return
        if (track.durationMs > 0 && positionMs() * 2 >= track.durationMs) played.add(track.path)
    }

    private fun report(at: Long = positionMs()) {
        val track = tracks[index]
        onState(
            NowPlaying(
                title = track.title,
                artist = track.artist,
                album = track.album,
                artworkUrl = track.artworkUrl,
                playing = wantsPlay && prepared,
                durationMs = track.durationMs,
                positionMs = at,
                wantsPlay = wantsPlay,
                pauseReason = pauseReason,
            ),
        )
    }

    private fun keep() {
        prefs.edit()
            .putBoolean(KEY_USED, true)
            .putInt(KEY_INDEX, index)
            .putLong(KEY_POSITION, positionMs())
            .putString(KEY_PLAYED, JSONArray(played.toList()).toString())
            .apply()
    }

    // The page's audio focus is Chromium's business; without a page it is ours.
    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        when (change) {
            AudioManager.AUDIOFOCUS_GAIN -> if (pausedByFocus) play(null)
            AudioManager.AUDIOFOCUS_LOSS -> {
                if (handingOver) {
                    RekordLog.i("standby: the page plays now")
                    release()
                } else {
                    pause("external")
                    dropFocus()
                }
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> if (wantsPlay) {
                pause("external")
                pausedByFocus = true
            }
            // AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK: Android lowers the volume by itself.
        }
    }

    private fun takeFocus(): Boolean {
        val request = focus ?: AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(ATTRIBUTES)
            .setOnAudioFocusChangeListener(focusListener, main)
            .build()
            .also { focus = it }
        if (audio.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return true
        RekordLog.i("standby: audio focus refused (a call?)")
        wantsPlay = false
        report()
        return false
    }

    private fun dropFocus() {
        focus?.let { audio.abandonAudioFocusRequest(it) }
        focus = null
    }

    companion object {
        private const val KEY_USED = "used"
        private const val KEY_INDEX = "index"
        private const val KEY_POSITION = "positionMs"
        private const val KEY_PLAYED = "played"

        private val ATTRIBUTES: AudioAttributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build()

        private fun file(context: Context) = File(context.filesDir, "standby-queue.json")
    }
}

package app.rekord.client

import android.app.ActivityManager
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONObject

/**
 * Playback diagnostics, under one tag so a logcat from a phone tells the story:
 * `adb logcat -s RekordMedia`. Only transitions, stalls, retries and failures are
 * logged, never the 5 s position refreshes.
 */
object RekordLog {
    private const val TAG = "RekordMedia"
    private const val MAX_LINES = 400
    private const val FILE_NAME = "rekord-media.log"

    private val lines = ArrayDeque<String>()
    private val main = Handler(Looper.getMainLooper())
    private val io = java.util.concurrent.Executors.newSingleThreadExecutor()
    private val flushPosted = java.util.concurrent.atomic.AtomicBoolean(false)
    private val stamp = java.text.SimpleDateFormat("MM-dd HH:mm:ss.SSS", java.util.Locale.US)
    @Volatile
    private var file: java.io.File? = null

    /**
     * Keeps the last lines in the app's files dir, so the story of a play from the
     * car survives the process and reaches the client's diagnostics report
     * (Settings › System › Copy report) without a cable. Loads what the previous
     * process left.
     */
    fun attach(context: Context) {
        if (file != null) return
        val f = java.io.File(context.filesDir, FILE_NAME)
        file = f
        io.execute {
            val old = try {
                if (f.exists()) f.readLines().takeLast(MAX_LINES) else emptyList()
            } catch (e: Exception) {
                emptyList()
            }
            if (old.isEmpty()) return@execute
            synchronized(lines) {
                for (line in old.asReversed()) lines.addFirst(line)
                while (lines.size > MAX_LINES) lines.removeFirst()
            }
        }
        i("--- process started ---")
        logLastExits(context)
    }

    /**
     * Why Android ended the app the last times (Android 11+): a phone that kills it
     * in the background and one that leaves it alone need different answers when a
     * play from the car does nothing.
     */
    private fun logLastExits(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        try {
            val am = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return
            val exits = am.getHistoricalProcessExitReasons(context.packageName, 0, 3)
            for (e in exits.asReversed()) {
                val at = synchronized(lines) { stamp.format(java.util.Date(e.timestamp)) }
                i("earlier exit $at: reason ${e.reason}, importance ${e.importance}, ${e.description ?: "no description"}")
            }
        } catch (e: Exception) {
            w("exit reasons unavailable: ${e.message}")
        }
    }

    fun i(message: String) {
        Log.i(TAG, message)
        keep("I", message)
    }

    fun w(message: String) {
        Log.w(TAG, message)
        keep("W", message)
    }

    /** The kept lines, oldest first. */
    fun recent(): String = synchronized(lines) { lines.joinToString("\n") }

    private fun keep(level: String, message: String) {
        synchronized(lines) {
            // Inside the lock: lines come from the page's thread too, and
            // SimpleDateFormat is not thread safe.
            lines.addLast("${stamp.format(java.util.Date())} $level $message")
            while (lines.size > MAX_LINES) lines.removeFirst()
        }
        if (file != null && flushPosted.compareAndSet(false, true)) {
            main.postDelayed({
                flushPosted.set(false)
                flush()
            }, 1_000L)
        }
    }

    /** Before the process ends on purpose: the delayed write would be lost. */
    fun flushNow() {
        val f = file ?: return
        try {
            f.writeText(recent())
        } catch (e: Exception) {
            Log.w(TAG, "log not saved: ${e.message}")
        }
    }

    private fun flush() {
        val f = file ?: return
        val snapshot = recent()
        io.execute {
            try {
                f.writeText(snapshot)
            } catch (e: Exception) {
                Log.w(TAG, "log not saved: ${e.message}")
            }
        }
    }
}

/**
 * The track now playing, as reported by the player in the WebView.
 *
 * The audio plays inside the page: nothing is played here, we just tell the
 * system what is playing so it can draw the notification and the lock
 * screen.
 */
data class NowPlaying(
    val title: String,
    val artist: String,
    val album: String,
    /** An address on the hub, or the path of a file on this device ([CoverArt]). */
    val artworkUrl: String?,
    val playing: Boolean,
    val durationMs: Long,
    val positionMs: Long,
    /**
     * The player means to play even if no sound comes out yet: a track loading,
     * a `play()` being retried, a stream reconnecting, the hub coming back.
     * Keeps the service in the foreground and the CPU and Wi-Fi awake.
     */
    val wantsPlay: Boolean = playing,
    /** Why it is paused: `external` (another app took the audio), `user`, … */
    val pauseReason: String = "",
) {
    companion object {
        fun fromJson(raw: String): NowPlaying? {
            return try {
                val o = JSONObject(raw)
                val title = o.optString("title").trim()
                if (title.isEmpty()) return null
                NowPlaying(
                    title = title,
                    artist = o.optString("artist").trim(),
                    album = o.optString("album").trim(),
                    // RE-KORD LITE gives the file: no port and no key in what is kept.
                    artworkUrl = o.optString("artworkFile").trim().ifEmpty { o.optString("artworkUrl").trim() }
                        .ifEmpty { null },
                    playing = o.optBoolean("playing", false),
                    durationMs = o.optLong("durationMs", 0L).coerceAtLeast(0L),
                    positionMs = o.optLong("positionMs", 0L).coerceAtLeast(0L),
                    wantsPlay = o.optBoolean("wantsPlay", false) || o.optBoolean("playing", false),
                    pauseReason = o.optString("pauseReason").trim(),
                )
            } catch (e: Exception) {
                RekordLog.w("unreadable state: ${e.javaClass.simpleName}")
                null
            }
        }
    }
}

/**
 * Notification commands travel back to the player along the path the client
 * already has for native shells: a DOM event, with the same action names as the
 * Media Session (see `src/lib/mediaSession.ts`).
 *
 * With the screen off, delivery is not guaranteed: the WebView may be suspended,
 * the CPU may fall back asleep before the script runs, the process may have been
 * frozen until a moment ago, the page may still be loading (or, after the
 * activity was started for a car PLAY, not exist yet). So: a wake lock for the
 * whole delivery window, the WebView woken up before every attempt, and a script
 * that answers `true` only if the player is there (`window.__rekordNativeMediaReady`,
 * set by `nativeMedia.ts` on the first state sent). It retries every
 * [RETRY_MS] until the window ends ([DEFAULT_WINDOW_MS], longer for a play the
 * service is waiting on), then gives up and tells [onDropped].
 */
object RekordMediaBridge {
    @Volatile
    var webView: WebView? = null
        set(value) {
            field = value
            pageSeen = false
        }

    /**
     * The page in [webView] has sent a state at least once: its player is up. A
     * WebView that has just been created is still loading the app and restoring
     * the queue, which takes longer than a page that only slept.
     */
    @Volatile
    var pageSeen = false

    /** Delivery window of a command (5.1 gave up after 3 s). */
    const val DEFAULT_WINDOW_MS = 15_000L
    private const val RETRY_MS = 250L
    /** `evaluateJavascript` normally answers within milliseconds; after this it did not. */
    private const val ANSWER_MS = 3_000L
    /** A page that wakes up later than this no longer runs the command (see [PageCommand]). */
    private const val EXPIRY_MS = 2 * 60_000L
    /** How long the page is kept awake for a command (longer than the watchdog's beat). */
    private const val AWAKE_MS = 30_000L
    /** Once it plays it stays awake by itself: the sound keeps it so. */
    private const val PLAYING_REST_MS = 2_000L

    private val main = Handler(Looper.getMainLooper())
    private var wakeLock: PowerManager.WakeLock? = null

    /** Only one command in flight: a "play" followed by "pause" counts as "pause". */
    private var pending: PageCommand? = null
    private var nextId = 0L

    /**
     * The page exists but let a command go without any answer: asleep, or frozen by
     * the system. The notification then offers to open the app. Cleared by any sign
     * of life.
     */
    @Volatile
    var unresponsive = false
    private var attempts = 0
    private var startedAt = 0L
    private var deadline = 0L
    /** Last reason an attempt failed, logged once per reason. */
    private var lastMiss = ""
    private val retry = Runnable { deliver() }
    private val answerCheck = Runnable { miss("no answer from the page (asleep or frozen)", unanswered = true) }

    /** Main thread: a command was dropped without reaching the page. */
    var onDropped: ((action: String) -> Unit)? = null

    /** Tests only (`dumpsys … no-wake`): leaves a frozen page frozen. */
    var neverWake = false
    private var heldAwake = false
    private val rest = Runnable { letRest() }

    /**
     * Main thread. Makes the page able to do what it is told next.
     *
     * Chromium freezes a page that is hidden and silent (after five minutes, one
     * since version 139): scripts sent from here still run and answer, but events,
     * timers and downloads wait until the page is seen again, so a play from the
     * car was taken, answered and left without sound until someone turned the screen
     * on. There is no call to unfreeze it: it is told that its window is visible,
     * and the truth again a little later. Nothing is drawn meanwhile.
     */
    fun wake() {
        val view = webView ?: return
        view.onResume()
        view.resumeTimers()
        if (neverWake || view.windowVisibility == View.VISIBLE) return
        heldAwake = true
        view.dispatchWindowVisibilityChanged(View.VISIBLE)
        main.removeCallbacks(rest)
        main.postDelayed(rest, AWAKE_MS)
    }

    /** Main thread: the page plays, no need to keep it awake from here. */
    fun onPlaying() {
        if (!heldAwake) return
        main.removeCallbacks(rest)
        main.postDelayed(rest, PLAYING_REST_MS)
    }

    private fun letRest() {
        main.removeCallbacks(rest)
        if (!heldAwake) return
        heldAwake = false
        val view = webView ?: return
        view.dispatchWindowVisibilityChanged(view.windowVisibility)
    }

    fun attach(context: Context) {
        RekordLog.attach(context)
        if (wakeLock != null) return
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Rekord:MediaCommand").apply {
            setReferenceCounted(false)
        }
    }

    /** True while a command waits for the page. */
    val busy: Boolean
        get() = pending != null

    fun send(
        action: String,
        value: Double? = null,
        source: String = "",
        windowMs: Long = DEFAULT_WINDOW_MS,
        event: Pair<String, String>? = null,
    ) {
        main.post {
            if (source.isNotEmpty()) RekordLog.i("command $action ($source)")
            pending = PageCommand(++nextId, action, value, System.currentTimeMillis() + EXPIRY_MS, event)
            attempts = 0
            lastMiss = ""
            startedAt = SystemClock.elapsedRealtime()
            deadline = startedAt + windowMs
            main.removeCallbacks(retry)
            try {
                wakeLock?.acquire(windowMs + 1_000L)
            } catch (e: Exception) {
                RekordLog.w("command wake lock unavailable: ${e.message}")
            }
            deliver()
        }
    }

    private fun deliver() {
        val command = pending ?: return
        val view = webView
        if (view == null) {
            miss("no WebView yet (activity not created)")
            return
        }
        val action = command.action
        // With the app in the background and the music paused, the WebView is suspended:
        // a play from the notification would talk to a sleeping player. Wake it up
        // first, then tell it what to do.
        wake()
        // A frozen page never answers. Asking again is safe (the command is numbered:
        // the page runs it once) and needed if the page was replaced in the meantime.
        main.removeCallbacks(answerCheck)
        main.postDelayed(answerCheck, ANSWER_MS)
        view.evaluateJavascript(command.script()) { result ->
            unresponsive = false
            if (pending !== command) return@evaluateJavascript
            main.removeCallbacks(answerCheck)
            if (result == "true") {
                val ms = SystemClock.elapsedRealtime() - startedAt
                if (attempts > 0) RekordLog.i("command $action delivered after ${attempts + 1} attempts (${ms} ms)")
                done()
            } else {
                miss("page not ready (player not mounted yet)")
            }
        }
    }

    /**
     * Fire-and-forget event for the page (watchdog heartbeat, network change).
     * No retry and no wake lock of its own (the playback wake lock is held while
     * these are sent), and it never replaces a pending command.
     * [silent]: no sound is coming out although it should, so the page may be
     * frozen, or about to be, and could not do anything about it.
     */
    fun signal(event: String, detailJson: String = "{}", silent: Boolean = false) {
        main.post {
            val view = webView ?: return@post
            // Same as for commands: a WebView paused by the activity would leave the
            // player asleep. While these are sent the page means to play.
            if (silent) {
                wake()
            } else {
                view.onResume()
                view.resumeTimers()
            }
            view.evaluateJavascript(
                "(function(){if(!window.__rekordNativeMediaReady)return false;" +
                    "window.dispatchEvent(new CustomEvent('$event',{detail:$detailJson}));" +
                    "return true})()",
                null,
            )
        }
    }

    /**
     * The page has nothing left to do in the background (paused for a while,
     * Cast over): pause the WebView as WryActivity would have, unless the
     * activity is in front or a Cast session needs the page.
     */
    fun sleepIfHidden() {
        main.post {
            if (MainActivity.inFront || RekordCast.isConnected) return@post
            if (RekordMediaService.keepWebViewAwake) return@post
            val view = webView ?: return@post
            letRest()
            view.onPause()
            RekordLog.i("WebView paused: nothing to do in the background")
        }
    }

    private fun miss(reason: String, unanswered: Boolean = false) {
        if (reason != lastMiss) {
            lastMiss = reason
            RekordLog.i("command ${pending?.action}: $reason, retrying")
        }
        attempts += 1
        if (SystemClock.elapsedRealtime() >= deadline) {
            val action = pending?.action
            unresponsive = unanswered
            RekordLog.w("command $action not delivered after ${attempts} attempts: $reason")
            done()
            if (action != null) onDropped?.invoke(action)
            return
        }
        main.removeCallbacks(retry)
        main.postDelayed(retry, RETRY_MS)
    }

    private fun done() {
        pending = null
        attempts = 0
        main.removeCallbacks(retry)
        main.removeCallbacks(answerCheck)
        try {
            if (wakeLock?.isHeld == true) wakeLock?.release()
        } catch (e: Exception) {
            RekordLog.w("command wake lock not released: ${e.message}")
        }
    }
}

/**
 * A command for the page, as the script that delivers it. `evaluateJavascript` on a
 * page the system froze does not fail: every attempt waits in line and they all run,
 * one after the other, when the page wakes up. So the command carries a number and
 * the page runs each number once; and it expires, so a play pressed in the car does
 * not start the music when the app is opened at home hours later.
 *
 * The script answers `true` when the command is dealt with, `false` when the player
 * is not mounted yet. Plain Kotlin, covered by `RemotePlayTest`.
 */
class PageCommand(
    val id: Long,
    val action: String,
    val value: Double?,
    private val expiresAtMs: Long,
    /** An event of its own instead of a media action: name to JSON detail. */
    private val event: Pair<String, String>? = null,
) {
    fun script(): String {
        val name = event?.first ?: "rekord:media-action"
        val detail = event?.second
            ?: if (value == null) "{action:'$action'}" else "{action:'$action',value:$value}"
        return "(function(){if(!window.__rekordNativeMediaReady)return false;" +
            "if(window.__rekordCommandId===$id)return true;" +
            "window.__rekordCommandId=$id;" +
            "if(Date.now()>$expiresAtMs)return true;" +
            "window.dispatchEvent(new CustomEvent('$name',{detail:$detail}));" +
            "return true})()"
    }
}

/**
 * Surface exposed to the page as `window.RekordMediaNative`. The WebView
 * loads only our local bundle, so no third-party page can
 * call it.
 */
class RekordMedia(private val activity: MainActivity) {
    @JavascriptInterface
    fun update(json: String) {
        val state = NowPlaying.fromJson(json) ?: return
        activity.runOnUiThread {
            RekordMediaBridge.pageSeen = true
            RekordMediaBridge.unresponsive = false
            // The permission is requested on the first track, not at startup: first
            // there is something to show, then we ask to be allowed to show it.
            if (state.playing) activity.ensureNotificationPermission()
            // A track that starts (or is being loaded) while the activity is in the
            // background: the WebView may have been paused when the activity was,
            // and a paused WebView is a silent one.
            if (state.wantsPlay) activity.keepWebViewAwake()
            RekordMediaService.publish(activity, state)
        }
    }

    /** The queue, for [RekordStandby]: what to play when this page is gone. */
    @JavascriptInterface
    fun queue(json: String) {
        activity.runOnUiThread { RekordMediaService.publishQueue(json) }
    }

    /** Diagnostics from the page (`nativeMedia.ts` `nativeLog`), into the same logcat tag. */
    @JavascriptInterface
    fun log(message: String) {
        RekordLog.i("page: ${message.take(400)}")
    }

    /** The kept shell log (`RekordLog`), for Settings › System › Copy report. */
    @JavascriptInterface
    fun recentLog(): String = RekordLog.recent()

    /**
     * Is the app really on the screen? The page's own visibility says yes also while
     * it is kept awake with the phone in a pocket ([RekordMediaBridge.wake]).
     */
    @JavascriptInterface
    fun inFront(): Boolean = MainActivity.inFront

    /** The queue emptied: end the session and forget the last track. */
    @JavascriptInterface
    fun stop() {
        activity.runOnUiThread { RekordMediaService.stop(activity, forget = true) }
    }
}

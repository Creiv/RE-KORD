package app.rekord.client

import android.content.Intent
import android.os.Build
import android.view.ViewGroup
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView

/**
 * The page runs in a process of its own, which Android may kill to get memory back
 * while the app is in the background. If nobody handles it, Android closes the whole
 * app: the media service dies with it, the car loses the title, and its PLAY has
 * nobody to reach. Handled here instead: the service and its session stay, and the
 * app starts over the next time it is in front (at once if it already is).
 *
 * Called by wry's WebViewClient: see `WRY_RUSTWEBVIEWCLIENT_CLASS_EXTENSION` in
 * `.cargo/config.toml` (the client itself is generated at every build).
 */
object RekordRenderer {
    /** The page is gone and the app has not started over yet. */
    @Volatile
    var lost = false
        private set

    @JvmStatic
    fun onGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
        val why = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && detail.didCrash()) "crashed" else "killed by the system"
        RekordLog.w("page process $why, app ${if (MainActivity.inFront) "in front" else "in the background"}")
        lost = true
        if (RekordMediaBridge.webView === view) RekordMediaBridge.webView = null
        RekordMediaService.onPageGone()
        // The view can no longer be used: Android asks to remove and destroy it.
        (view.parent as? ViewGroup)?.removeView(view)
        view.destroy()
        MainActivity.current?.let { if (MainActivity.inFront) startOver(it) }
        return true
    }

    /**
     * A new process with a new page: wry keeps the WebView for the life of the
     * activity, so the page cannot simply be created again. Only from the front:
     * Android does not let an app in the background open an activity.
     */
    fun startOver(activity: MainActivity) {
        val resume = RekordMediaService.shouldResumeOnOpen()
        RekordLog.i("app: starting over with a new page${if (resume) ", resuming" else ""}")
        RekordLog.flushNow()
        activity.startActivity(
            Intent(activity, MainActivity::class.java)
                .setAction(if (resume) MainActivity.ACTION_RESUME else Intent.ACTION_MAIN)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        )
        Runtime.getRuntime().exit(0)
    }
}

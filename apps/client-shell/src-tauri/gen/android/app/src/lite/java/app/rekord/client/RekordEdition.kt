package app.rekord.client

import android.webkit.WebView

/**
 * What the activity does only in this app of the two (see REKORD_ANDROID_APP in
 * build.gradle.kts). RE-KORD LITE: the music on the phone, for its page.
 */
class RekordEdition(activity: MainActivity) {
    private val storage = RekordLite(activity)

    fun onWebViewCreate(webView: WebView) = storage.attach(webView)

    fun onResume() = storage.onResume()
}

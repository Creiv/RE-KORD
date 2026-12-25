package app.rekord.client

import android.webkit.WebView

/**
 * What the activity does only in this app of the two (see REKORD_ANDROID_APP in
 * build.gradle.kts). RE-KORD LITE: the music on the phone, for its page.
 */
class RekordEdition(@Suppress("UNUSED_PARAMETER") activity: MainActivity) {
    fun onWebViewCreate(@Suppress("UNUSED_PARAMETER") webView: WebView) = Unit

    fun onResume() = Unit
}

package app.rekord.client

import android.webkit.WebView

/**
 * What the activity does only in this app of the two (see REKORD_ANDROID_APP in
 * build.gradle.kts). The Client: Google Cast for the page.
 */
class RekordEdition(@Suppress("UNUSED_PARAMETER") activity: MainActivity) {
    fun onWebViewCreate(webView: WebView) {
        // `src/lib/cast/androidCast.ts`.
        webView.addJavascriptInterface(RekordCastJs(), "RekordCastNative")
    }

    fun onResume() = Unit
}

package app.rekord.client

import android.app.Activity
import android.content.Context

/**
 * RE-KORD LITE has no Google Cast: its hub only listens inside the phone, where a
 * Chromecast cannot reach it. This stands in for the Client's `RekordCast`, so that the
 * code they share reads the same, and keeps Play Services out of the app. The page
 * finds no `RekordCastNative` and shows no Cast button.
 */
object RekordCast {
    val isConnected: Boolean get() = false

    fun init(@Suppress("UNUSED_PARAMETER") context: Context) = Unit

    fun bindActivity(@Suppress("UNUSED_PARAMETER") activity: Activity?) = Unit

    fun volume(): Double = 1.0

    fun setVolume(@Suppress("UNUSED_PARAMETER") level: Double) = Unit

    fun adjustVolume(@Suppress("UNUSED_PARAMETER") direction: Int) = Unit
}

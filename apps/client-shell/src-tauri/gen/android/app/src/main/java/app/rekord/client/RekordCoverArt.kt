package app.rekord.client

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.net.HttpURLConnection
import java.net.URL

/**
 * The cover for the notification, the lock screen and the car, from the hub or from
 * a file on this device (RE-KORD LITE, where there may be no hub to ask). Off the
 * main thread.
 */
object CoverArt {
    /** Enough for a lock screen; next to the music there are also scans of 4000 px. */
    private const val SIDE_PX = 512

    fun isFile(source: String): Boolean = source.startsWith("/")

    /**
     * Whether a [source] means anything to a later process. The hub inside RE-KORD LITE
     * has another port and another key every time, and that key is written nowhere.
     */
    fun lasts(source: String): Boolean = !source.startsWith("http://127.0.0.1")

    /** One pixel in how many: the shorter side stays at least [SIDE_PX]. */
    fun sampleSize(width: Int, height: Int): Int {
        var size = 1
        while (minOf(width, height) / (size * 2) >= SIDE_PX) size *= 2
        return size
    }

    fun load(source: String): Bitmap? = if (isFile(source)) read(source) else download(source)

    private fun read(path: String): Bitmap? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, options)
        options.inSampleSize = sampleSize(options.outWidth, options.outHeight)
        options.inJustDecodeBounds = false
        return BitmapFactory.decodeFile(path, options)
    }

    private fun download(url: String): Bitmap? {
        var connection: HttpURLConnection? = null
        return try {
            connection = (URL(url).openConnection() as HttpURLConnection).apply {
                connectTimeout = 5_000
                readTimeout = 5_000
                instanceFollowRedirects = true
            }
            if (connection.responseCode !in 200..299) return null
            connection.inputStream.use { BitmapFactory.decodeStream(it) }
        } catch (e: Exception) {
            // Without the message: it may name the address, and the address the key.
            RekordLog.w("cover art not downloaded: ${e.javaClass.simpleName}")
            null
        } finally {
            connection?.disconnect()
        }
    }
}

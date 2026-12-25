package app.rekord.client

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.SystemClock
import android.os.storage.StorageManager
import android.os.storage.StorageVolume
import android.provider.DocumentsContract
import android.provider.Settings
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import java.io.File

/**
 * `window.RekordLiteNative`: the music on this phone, for the page of RE-KORD LITE.
 * That it is there at all is how the page knows it is LITE.
 *
 * - `state()` → `{ access: "all" | "listen" | "none", sdk, roots: [{ path, label, removable,
 *   readOnly? }] }`;
 * - `requestAllFiles()`: the switch in the system settings (Android 11 and later) or
 *   the storage permission; `requestListen()`: the permission to read music only;
 * - `pickFolder()`: the system's folder picker.
 *
 * None of these waits: the answer is the event `rekord:lite-storage`, with the same
 * object plus `picked: { path } | { error }` after a choice ([Picked]). Every request
 * has one, also when nothing changed; it also comes by itself when the app is back in
 * front and the access or the storage changed meanwhile.
 *
 * The folder of the music is the hub's business: here there is no copy of it.
 */
class RekordLite(private val activity: MainActivity) {
    private var webView: WebView? = null

    /** What the page knows. */
    private var told = ""

    /** The system settings are open because of us: answer when we are back. */
    private var awaiting = false

    /**
     * The page of this activity asked for the state, so it listens. Android may have
     * destroyed the one that opened the picker: its answer waits for the next page.
     */
    private var listening = false
    private var unheard: Picked? = null

    // Registered with the activity, as ComponentActivity requires.
    private val pick =
        activity.registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
            tell(if (uri == null) Picked.Failed(Picked.CANCELLED) else folderOf(uri))
        }

    private var asked: List<String> = emptyList()
    private var askedAt = 0L
    private var refusedBefore = false
    private val ask =
        activity.registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { answers ->
            onAnswer(answers.isNotEmpty() && answers.values.all { it })
        }

    fun attach(webView: WebView) {
        this.webView = webView
        listening = false
        webView.addJavascriptInterface(Js(), "RekordLiteNative")
    }

    fun onResume() {
        if (awaiting) {
            awaiting = false
            tell(null)
        } else if (listening && json(null) != told) {
            tell(null)
        }
    }

    /** Called by the page, on a thread of the WebView. */
    inner class Js {
        @JavascriptInterface
        fun state(): String = synchronized(this@RekordLite) {
            listening = true
            val picked = unheard
            unheard = null
            json(null).also { told = it }.let { if (picked == null) it else json(picked) }
        }

        @JavascriptInterface
        fun requestAllFiles() = activity.runOnUiThread {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                openSettings(
                    Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, ourPackage()),
                    // Not every maker has the page of the single app.
                    Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION),
                    appDetails(),
                )
            } else {
                request(Manifest.permission.READ_EXTERNAL_STORAGE, Manifest.permission.WRITE_EXTERNAL_STORAGE)
            }
        }

        @JavascriptInterface
        fun requestListen() = activity.runOnUiThread {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                request(Manifest.permission.READ_MEDIA_AUDIO)
            } else {
                request(Manifest.permission.READ_EXTERNAL_STORAGE)
            }
        }

        @JavascriptInterface
        fun pickFolder() = activity.runOnUiThread {
            // It opens on Music, where most have it.
            val music = DocumentsContract.buildDocumentUri(
                "com.android.externalstorage.documents",
                "primary:${Environment.DIRECTORY_MUSIC}",
            )
            try {
                pick.launch(music)
            } catch (e: ActivityNotFoundException) {
                RekordLog.w("lite: no folder picker on this device")
                tell(Picked.Failed(Picked.NO_PICKER))
            }
        }
    }

    private fun request(vararg permissions: String) {
        asked = permissions.toList()
        askedAt = SystemClock.elapsedRealtime()
        refusedBefore = asked.any { ActivityCompat.shouldShowRequestPermissionRationale(activity, it) }
        try {
            ask.launch(arrayOf(*permissions))
        } catch (e: Exception) {
            RekordLog.w("lite: permission not asked for: ${e.message}")
            tell(null)
        }
    }

    /**
     * After two refusals Android says no by itself, without showing anything: then the
     * only place where it can still be given is the page of the app in the settings.
     */
    private fun onAnswer(granted: Boolean) {
        val shown = SystemClock.elapsedRealtime() - askedAt > NOBODY_IS_THAT_FAST_MS
        val mayAskAgain = asked.any { ActivityCompat.shouldShowRequestPermissionRationale(activity, it) }
        if (!granted && !shown && !refusedBefore && !mayAskAgain && asked.isNotEmpty()) {
            openSettings(appDetails())
        } else {
            tell(null)
        }
    }

    private fun openSettings(vararg pages: Intent) {
        for (page in pages) {
            try {
                activity.startActivity(page)
                awaiting = true
                return
            } catch (e: Exception) {
                RekordLog.w("lite: ${page.action} not available: ${e.message}")
            }
        }
        tell(null)
    }

    private fun ourPackage(): Uri = Uri.fromParts("package", activity.packageName, null)

    private fun appDetails() = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, ourPackage())

    private fun folderOf(uri: Uri): Picked {
        val document = try {
            DocumentsContract.getTreeDocumentId(uri)
        } catch (e: IllegalArgumentException) {
            return Picked.Failed(Picked.NOT_LOCAL)
        }
        val picked = LiteStorage.folderOf(uri.authority, document, roots())
        val there = picked !is Picked.Folder || File(picked.path).isDirectory
        return if (there) picked else Picked.Failed(Picked.NOT_THERE)
    }

    private fun tell(picked: Picked?) {
        if (picked is Picked.Failed) RekordLog.i("lite: folder picker: ${picked.error}")
        val view = webView
        synchronized(this) {
            if (view == null || !listening) {
                unheard = picked ?: unheard
                return
            }
            told = json(null)
        }
        val json = json(picked)
        view?.post { view.evaluateJavascript(LiteStorage.script(json), null) }
    }

    private fun json(picked: Picked?) =
        LiteStorage.json(access(), Build.VERSION.SDK_INT, roots(), picked)

    private fun access() = LiteStorage.access(
        sdk = Build.VERSION.SDK_INT,
        allFiles = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && Environment.isExternalStorageManager(),
        readAudio = granted(Manifest.permission.READ_MEDIA_AUDIO),
        readStorage = granted(Manifest.permission.READ_EXTERNAL_STORAGE),
        writeStorage = granted(Manifest.permission.WRITE_EXTERNAL_STORAGE),
    )

    private fun granted(permission: String) =
        ContextCompat.checkSelfPermission(activity, permission) == PackageManager.PERMISSION_GRANTED

    /** Internal storage first, then the cards and sticks that are in. */
    private fun roots(): List<StorageRoot> {
        val storage = activity.getSystemService(Context.STORAGE_SERVICE) as StorageManager
        return storage.storageVolumes
            .filter { it.state in MOUNTED }
            .mapNotNull { volume ->
                val path = pathOf(volume) ?: return@mapNotNull null
                StorageRoot(
                    path = path,
                    label = volume.getDescription(activity) ?: path.substringAfterLast('/'),
                    removable = volume.isRemovable,
                    uuid = if (volume.isPrimary) null else volume.uuid,
                    readOnly = LiteStorage.isReadOnly(
                        Build.VERSION.SDK_INT,
                        primary = volume.isPrimary,
                        mountedReadOnly = volume.state == Environment.MEDIA_MOUNTED_READ_ONLY,
                    ),
                )
            }
            .sortedBy { it.uuid != null }
    }

    private fun pathOf(volume: StorageVolume): String? = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.R -> volume.directory?.path
        volume.isPrimary -> @Suppress("DEPRECATION") Environment.getExternalStorageDirectory().path
        // Where Android 8 to 10 put every card; the path itself is not for apps to ask.
        else -> volume.uuid?.let { "/storage/$it" }
    }

    private companion object {
        val MOUNTED = listOf(Environment.MEDIA_MOUNTED, Environment.MEDIA_MOUNTED_READ_ONLY)

        /** Quicker than this, no dialog was shown. */
        const val NOBODY_IS_THAT_FAST_MS = 400L
    }
}

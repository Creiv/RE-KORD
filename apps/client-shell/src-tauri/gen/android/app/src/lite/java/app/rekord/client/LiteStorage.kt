package app.rekord.client

/** Internal storage, or a card or a stick: what the music folder can be on. */
data class StorageRoot(
    val path: String,
    val label: String,
    val removable: Boolean,
    /** Name of the volume in the folder picker (`1A2B-3C4D`); null for the internal storage. */
    val uuid: String?,
    /** Whatever access was given, no app can write there: see [LiteStorage.isReadOnly]. */
    val readOnly: Boolean = false,
)

/** What came out of the folder picker: a real path, or a code the page explains. */
sealed class Picked {
    data class Folder(val path: String) : Picked()

    data class Failed(val error: String) : Picked()

    companion object {
        /** Closed without choosing. */
        const val CANCELLED = "cancelled"

        /** Something without a path on this device: a cloud drive, a search result. */
        const val NOT_LOCAL = "not_local"

        /** On a path this app cannot see: not there, or on a card taken out. */
        const val NOT_THERE = "not_there"

        /** This device has no folder picker (some TVs). */
        const val NO_PICKER = "no_picker"
    }
}

/**
 * The part of [RekordLite] that needs no Android: which access the permissions add up
 * to, where a chosen folder really is, what the page is told. Tested in `src/testLite`.
 */
object LiteStorage {
    /** Read and write, any file. */
    const val ALL = "all"

    /** Audio files only, and no writing. */
    const val LISTEN = "listen"
    const val NONE = "none"

    const val EVENT = "rekord:lite-storage"

    private const val STORAGE_PROVIDER = "com.android.externalstorage.documents"
    private const val DOWNLOADS_PROVIDER = "com.android.providers.downloads.documents"

    /**
     * [allFiles] is the switch of Android 11 and later, the others are permissions;
     * each version looks at its own and ignores the rest.
     */
    fun access(
        sdk: Int,
        allFiles: Boolean,
        readAudio: Boolean,
        readStorage: Boolean,
        writeStorage: Boolean,
    ): String {
        val listen = if (sdk >= 33) readAudio else readStorage
        val all = if (sdk >= 30) allFiles else readStorage && writeStorage
        return if (all) ALL else if (listen) LISTEN else NONE
    }

    /**
     * Up to Android 10 the storage permissions are for the internal storage: on a card,
     * or a stick, an app writes in its own folder only. From Android 11 on the access to
     * all files is good for both. [mountedReadOnly]: the card says no by itself.
     */
    fun isReadOnly(sdk: Int, primary: Boolean, mountedReadOnly: Boolean): Boolean =
        mountedReadOnly || (sdk < 30 && !primary)

    /**
     * The real path of a folder chosen in the system picker. The hub needs paths, the
     * picker gives documents: `primary:Music/Rock` for the internal storage,
     * `1A2B-3C4D:Music` for a card.
     */
    fun folderOf(authority: String?, documentId: String, roots: List<StorageRoot>): Picked {
        val path = when (authority) {
            STORAGE_PROVIDER -> onStorage(documentId, roots)
            DOWNLOADS_PROVIDER -> inDownloads(documentId, roots)
            else -> null
        }
        if (path == null || path.split('/').any { it == ".." }) return Picked.Failed(Picked.NOT_LOCAL)
        return Picked.Folder(path)
    }

    private fun onStorage(documentId: String, roots: List<StorageRoot>): String? {
        val volume = documentId.substringBefore(':', "")
        val folder = documentId.substringAfter(':')
        val internal = roots.firstOrNull { it.uuid == null }?.path
        return when (volume) {
            "" -> null
            "primary" -> internal?.let { join(it, folder) }
            // "Documents", which some phones list by itself.
            "home" -> internal?.let { join(it, join("Documents", folder)) }
            // A card that was just taken out is still a path, and the caller sees that
            // nothing is there.
            else -> join(
                roots.firstOrNull { it.uuid.equals(volume, ignoreCase = true) }?.path ?: "/storage/$volume",
                folder,
            )
        }
    }

    private fun inDownloads(documentId: String, roots: List<StorageRoot>): String? = when {
        documentId.startsWith("raw:/") -> documentId.removePrefix("raw:").trimEnd('/')
        documentId == "downloads" -> roots.firstOrNull { it.uuid == null }?.let { join(it.path, "Download") }
        else -> null
    }

    private fun join(base: String, folder: String): String {
        val tail = folder.trim('/')
        return if (tail.isEmpty()) base.trimEnd('/') else "${base.trimEnd('/')}/$tail"
    }

    /** What `state()` returns and the event carries. */
    fun json(access: String, sdk: Int, roots: List<StorageRoot>, picked: Picked? = null): String {
        val list = roots.joinToString(",") {
            "{\"path\":${quote(it.path)},\"label\":${quote(it.label)},\"removable\":${it.removable}" +
                (if (it.readOnly) ",\"readOnly\":true}" else "}")
        }
        val answer = when (picked) {
            null -> ""
            is Picked.Folder -> ",\"picked\":{\"path\":${quote(picked.path)}}"
            is Picked.Failed -> ",\"picked\":{\"error\":${quote(picked.error)}}"
        }
        return "{\"access\":${quote(access)},\"sdk\":$sdk,\"roots\":[$list]$answer}"
    }

    fun script(json: String): String =
        "window.dispatchEvent(new CustomEvent('$EVENT',{detail:$json}))"

    /** A string for JSON that is also safe inside a script. */
    private fun quote(text: String): String {
        val out = StringBuilder("\"")
        for (c in text) {
            when {
                c == '"' || c == '\\' -> out.append('\\').append(c)
                c < ' ' || c == '\u2028' || c == '\u2029' -> out.append("\\u%04x".format(c.code))
                else -> out.append(c)
            }
        }
        return out.append('"').toString()
    }
}

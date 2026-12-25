package app.rekord.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** What RE-KORD LITE makes of permissions and of the folder picker. */
class LiteStorageTest {
    private val internal = StorageRoot("/storage/emulated/0", "Internal storage", false, null)
    private val card = StorageRoot("/storage/1A2B-3C4D", "SD card", true, "1A2B-3C4D")
    private val roots = listOf(internal, card)

    private val storage = "com.android.externalstorage.documents"
    private val downloads = "com.android.providers.downloads.documents"

    private fun folder(authority: String?, document: String, on: List<StorageRoot> = roots): String =
        when (val picked = LiteStorage.folderOf(authority, document, on)) {
            is Picked.Folder -> picked.path
            is Picked.Failed -> picked.error
        }

    @Test
    fun eachAndroidHasItsOwnPermissions() {
        fun access(sdk: Int, vararg given: String) = LiteStorage.access(
            sdk,
            allFiles = "all" in given,
            readAudio = "audio" in given,
            readStorage = "read" in given,
            writeStorage = "write" in given,
        )
        for (sdk in 26..36) assertEquals("none", access(sdk))
        assertEquals("all", access(26, "read", "write"))
        assertEquals("all", access(29, "read", "write"))
        assertEquals("listen", access(29, "read"))
        assertEquals("the switch is not there yet", "none", access(29, "all"))
        assertEquals("all", access(30, "all"))
        assertEquals("listen", access(30, "read"))
        assertEquals("writing means nothing any more", "listen", access(32, "read", "write"))
        assertEquals("listen", access(33, "audio"))
        assertEquals("nor does reading", "none", access(33, "read"))
        assertEquals("all", access(36, "all", "audio"))
    }

    @Test
    fun aCardCanBeWrittenFromAndroid11On() {
        fun readOnly(sdk: Int, primary: Boolean, locked: Boolean = false) =
            LiteStorage.isReadOnly(sdk, primary, mountedReadOnly = locked)
        for (sdk in 26..29) {
            assertEquals(true, readOnly(sdk, primary = false))
            assertEquals(false, readOnly(sdk, primary = true))
        }
        assertEquals(false, readOnly(30, primary = false))
        assertEquals("its switch is on lock", true, readOnly(34, primary = false, locked = true))
        assertEquals(
            "{\"access\":\"all\",\"sdk\":29,\"roots\":[" +
                "{\"path\":\"/storage/1A2B-3C4D\",\"label\":\"SD card\",\"removable\":true,\"readOnly\":true}]}",
            LiteStorage.json("all", 29, listOf(card.copy(readOnly = true))),
        )
    }

    @Test
    fun aChosenFolderHasARealPath() {
        assertEquals("/storage/emulated/0/Music", folder(storage, "primary:Music"))
        assertEquals("/storage/emulated/0/Music/Rock & Roll/70s", folder(storage, "primary:Music/Rock & Roll/70s"))
        assertEquals("/storage/emulated/0", folder(storage, "primary:"))
        assertEquals("/storage/1A2B-3C4D/Musica", folder(storage, "1A2B-3C4D:Musica"))
        assertEquals("/storage/1A2B-3C4D", folder(storage, "1a2b-3c4d:"))
        assertEquals("a name with a colon", "/storage/emulated/0/Live: 1999", folder(storage, "primary:Live: 1999"))
        assertEquals("/storage/emulated/0/Documents/Songs", folder(storage, "home:Songs"))
        assertEquals("/storage/emulated/0/Documents", folder(storage, "home:"))
        assertEquals("taken out meanwhile", "/storage/9999-0000/Music", folder(storage, "9999-0000:Music", listOf(internal)))
        assertEquals("/storage/emulated/0/Download", folder(downloads, "downloads"))
        assertEquals("/storage/emulated/0/Download/New", folder(downloads, "raw:/storage/emulated/0/Download/New"))
    }

    @Test
    fun whatIsNotOnThePhoneIsSaidToBe() {
        assertEquals("not_local", folder("com.example.cloud.documents", "root/12"))
        assertEquals("not_local", folder(null, "primary:Music"))
        assertEquals("not_local", folder(downloads, "msd:1234"))
        assertEquals("not_local", folder(storage, "Music"))
        assertEquals("not_local", folder(storage, "primary:../../data"))
        assertEquals("not_local", folder(storage, "primary:Music", listOf(card)))
    }

    @Test
    fun thePageGetsOneShapeWithOrWithoutAChoice() {
        val state = LiteStorage.json("all", 34, roots)
        assertEquals(
            "{\"access\":\"all\",\"sdk\":34,\"roots\":[" +
                "{\"path\":\"/storage/emulated/0\",\"label\":\"Internal storage\",\"removable\":false}," +
                "{\"path\":\"/storage/1A2B-3C4D\",\"label\":\"SD card\",\"removable\":true}]}",
            state,
        )
        assertEquals(
            "{\"access\":\"none\",\"sdk\":28,\"roots\":[],\"picked\":{\"path\":\"/storage/emulated/0/It\\\"s \\\\ mine\"}}",
            LiteStorage.json("none", 28, emptyList(), Picked.Folder("/storage/emulated/0/It\"s \\ mine")),
        )
        assertEquals(
            "{\"access\":\"listen\",\"sdk\":33,\"roots\":[],\"picked\":{\"error\":\"cancelled\"}}",
            LiteStorage.json("listen", 33, emptyList(), Picked.Failed(Picked.CANCELLED)),
        )
    }

    /** A folder can have any name: none may end the script it travels in. */
    @Test
    fun theEventIsAScriptThatHolds() {
        val odd = "/storage/emulated/0/a'b\nc\u2028d"
        val json = LiteStorage.json("all", 34, emptyList(), Picked.Folder(odd))
        val script = LiteStorage.script(json)
        assertEquals("window.dispatchEvent(new CustomEvent('rekord:lite-storage',{detail:$json}))", script)
        assertTrue('\n' !in script && '\u2028' !in script)
        assertTrue(script, "a'b\\u000ac\\u2028d" in script)
    }
}

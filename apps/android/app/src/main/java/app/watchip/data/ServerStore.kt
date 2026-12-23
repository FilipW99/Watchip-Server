package app.watchip.data

import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer

/** A server the user has connected to, keyed by its id. */
@Serializable
data class SavedServer(
    val id: String,
    val name: String,
    val version: String? = null,
    /** Base URLs that worked, the last good one first. */
    val addresses: List<String>,
    /** Who is signed in, when someone is. */
    val username: String? = null,
) {
    val address: String get() = addresses.first()
}

/** The saved servers and their merging rules, without storage (so it can be tested). */
object ServerList {
    /**
     * Adds a server found at [address], or updates the saved one with the
     * same id: a known server at a new address isn't saved twice.
     */
    fun remember(list: List<SavedServer>, info: ServerInfo, address: String): List<SavedServer> {
        val id = info.id ?: return list
        val existing = list.find { it.id == id }
        val updated = SavedServer(
            id = id,
            name = info.name,
            version = info.version,
            addresses = (listOf(address) + (existing?.addresses ?: emptyList())).distinct().take(MAX_ADDRESSES),
            username = existing?.username,
        )
        return listOf(updated) + list.filter { it.id != id }
    }

    fun update(list: List<SavedServer>, id: String, change: (SavedServer) -> SavedServer): List<SavedServer> =
        list.map { if (it.id == id) change(it) else it }

    private const val MAX_ADDRESSES = 5
}

/**
 * Saved servers in app storage. Tokens are kept apart, in a file that
 * backups leave out (see res/xml/data_extraction_rules.xml).
 */
class ServerStore(context: Context) {
    private val prefs: SharedPreferences = context.getSharedPreferences("servers", Context.MODE_PRIVATE)
    private val tokens: SharedPreferences = context.getSharedPreferences("tokens", Context.MODE_PRIVATE)
    private val serializer = ListSerializer(SavedServer.serializer())

    var servers: List<SavedServer>
        get() = prefs.getString("list", null)
            ?.let { runCatching { ApiJson.decodeFromString(serializer, it) }.getOrNull() }
            ?: emptyList()
        set(value) {
            prefs.edit { putString("list", ApiJson.encodeToString(serializer, value)) }
        }

    /** The server the app opens with. */
    var currentId: String?
        get() = prefs.getString("current", null)
        set(value) {
            prefs.edit { putString("current", value) }
        }

    fun token(id: String): String? = tokens.getString(id, null)

    fun setToken(id: String, token: String?) {
        tokens.edit { if (token == null) remove(id) else putString(id, token) }
    }

    fun forget(id: String) {
        servers = servers.filter { it.id != id }
        setToken(id, null)
        if (currentId == id) currentId = null
    }
}

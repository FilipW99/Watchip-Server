package app.watchip

import android.app.UiModeManager
import android.content.Context
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.watchip.data.Addresses
import app.watchip.data.Connector
import app.watchip.data.LoginResponse
import app.watchip.data.Probe
import app.watchip.data.SavedServer
import app.watchip.data.ServerList
import app.watchip.data.ServerStore
import app.watchip.data.WatchipApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

/** The server the app is signed in to. */
data class Session(val server: SavedServer, val api: WatchipApi)

/** App-wide state: the HTTP client, saved servers, and the signed-in session. */
class AppState(context: Context) {
    val http: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(60, TimeUnit.SECONDS)
        .build()
    val connector = Connector(http)

    /** For work that outlives a page, such as the last progress report when leaving the player. */
    val background = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val store = ServerStore(context)
    private val main = Handler(Looper.getMainLooper())

    /** A TV (Android TV, Google TV, Fire TV): no touch, a remote, overscan-safe margins. */
    val isTv: Boolean = run {
        val uiMode = context.getSystemService(UiModeManager::class.java)?.currentModeType
        uiMode == Configuration.UI_MODE_TYPE_TELEVISION ||
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
    }

    /** Shown to the user in the server's list of signed-in devices. */
    val deviceName: String = when {
        context.packageManager.hasSystemFeature("amazon.hardware.fire_tv") -> "Fire TV"
        isTv -> "Google TV"
        context.resources.configuration.smallestScreenWidthDp >= 600 -> "Android tablet"
        else -> "Android phone"
    }

    var servers by mutableStateOf(store.servers)
        private set

    var session by mutableStateOf<Session?>(null)
        private set

    /** A server that signed the app out: the server list opens its sign-in. */
    var needsSignIn by mutableStateOf<SavedServer?>(null)

    init {
        val server = servers.find { it.id == store.currentId }
        val token = server?.let { store.token(it.id) }
        if (server != null && token != null) session = Session(server, api(server.address, token, server.id))
    }

    fun api(address: String, token: String?, serverId: String? = null) =
        WatchipApi(http, address.toHttpUrl(), token) {
            if (serverId != null) main.post { tokenRevoked(serverId) }
        }

    fun hasToken(server: SavedServer) = store.token(server.id) != null

    /** Saves a server that answered, or updates the saved one with its id. */
    fun remember(found: Probe.Found): SavedServer? {
        val address = Addresses.display(found.base)
        servers = ServerList.remember(servers, found.info, address)
        store.servers = servers
        return servers.find { it.id == found.info.id }
    }

    /** Opens a saved server that is signed in, at the address that answered. */
    fun open(server: SavedServer) {
        val token = store.token(server.id) ?: return
        store.currentId = server.id
        session = Session(server, api(server.address, token, server.id))
    }

    fun signedIn(server: SavedServer, login: LoginResponse) {
        store.setToken(server.id, login.token)
        servers = ServerList.update(servers, server.id) { it.copy(username = login.user.username) }
        store.servers = servers
        open(servers.first { it.id == server.id })
    }

    /** Goes back to the server list, staying signed in. */
    fun leaveServer() {
        store.currentId = null
        session = null
    }

    /** Signs out of the current server (telling it, when it can be reached). */
    suspend fun signOut() {
        val current = session ?: return
        runCatching { current.api.logout() }
        forgetToken(current.server.id)
        leaveServer()
    }

    fun forget(server: SavedServer) {
        store.forget(server.id)
        servers = store.servers
        if (session?.server?.id == server.id) session = null
    }

    /**
     * When the server can't be reached at its last good address, tries the
     * others it was reached at (a home address, a public one). True when
     * the session moved to one that answered.
     */
    suspend fun failover(): Boolean {
        val current = session ?: return false
        for (address in current.server.addresses.drop(1)) {
            val probe = connector.probe(address.toHttpUrl())
            if (probe is Probe.Found && probe.info.id == current.server.id) {
                val server = remember(probe) ?: return false
                open(server)
                return true
            }
        }
        return false
    }

    private fun forgetToken(id: String) {
        store.setToken(id, null)
        servers = ServerList.update(servers, id) { it.copy(username = null) }
        store.servers = servers
    }

    /** The server no longer accepts the token: sign in again. */
    private fun tokenRevoked(id: String) {
        forgetToken(id)
        if (session?.server?.id == id) {
            session = null
            needsSignIn = servers.find { it.id == id }
        }
    }
}

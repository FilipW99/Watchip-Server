package app.watchip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.watchip.AppState
import app.watchip.data.Addresses
import app.watchip.data.Connection
import app.watchip.data.Discovery
import app.watchip.data.Probe
import app.watchip.data.SavedServer
import kotlinx.coroutines.launch
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/**
 * Picking a server: saved ones, ones found on the home network, or any
 * address typed in (docs/connecting.md).
 */
@Composable
fun ServersScreen(state: AppState, navigator: Navigator) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val layout = LocalLayout.current
    var address by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val found = remember { mutableStateMapOf<String, Probe.Found>() }

    /** Checks the server and goes on to sign in, or straight in with a saved token. */
    fun proceed(found: Probe.Found) {
        if (found.tooNew) {
            error = "This server runs a newer Watchip (${found.info.version}). Update the app."
            return
        }
        val server = state.remember(found) ?: return
        if (state.hasToken(server)) state.open(server) else navigator.go(Screen.SignIn(server, found))
    }

    fun connect(typed: String, key: String) {
        if (busy != null) return
        busy = key
        error = null
        scope.launch {
            when (val result = state.connector.connect(typed)) {
                is Connection.Ok -> proceed(result.found)
                is Connection.Failed -> error = result.message
            }
            busy = null
        }
    }

    /** A saved server: its last good address first, then the others. */
    fun open(server: SavedServer) {
        if (busy != null) return
        busy = server.id
        error = null
        scope.launch {
            var reached: Probe.Found? = null
            for (candidate in server.addresses) {
                val url = candidate.toHttpUrlOrNull() ?: continue
                val probe = state.connector.probe(url)
                if (probe is Probe.Found && probe.info.id == server.id) {
                    reached = probe
                    break
                }
            }
            busy = null
            if (reached != null) proceed(reached) else error = "Couldn't reach ${server.name}. Check that Watchip is running."
        }
    }

    // A server that signed the app out asks for a password again.
    LaunchedEffect(state.needsSignIn) {
        val server = state.needsSignIn ?: return@LaunchedEffect
        state.needsSignIn = null
        open(server)
    }

    // Look for servers on the home network while this page is open.
    LaunchedEffect(Unit) {
        Discovery(context, state.connector).run { probe ->
            val id = probe.info.id ?: return@run
            found[id] = probe
        }
    }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = layout.page,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        item {
            Column(Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
                Text("Watchip", style = MaterialTheme.typography.headlineMedium, color = Palette.Accent)
                Spacer(Modifier.height(4.dp))
                Text("Choose a server", style = MaterialTheme.typography.titleLarge)
                Spacer(Modifier.height(20.dp))
            }
        }
        if (state.servers.isNotEmpty()) {
            item { ListHeading("Your servers") }
            items(state.servers, key = { "saved-" + it.id }) { server ->
                ServerRow(
                    name = server.name,
                    detail = listOfNotNull(server.address, server.username?.let { "signed in as $it" }).joinToString(" · "),
                    busy = busy == server.id,
                    onClick = { open(server) },
                    onRemove = { state.forget(server) },
                )
            }
        }
        val nearby = found.values.filter { probe -> state.servers.none { it.id == probe.info.id } }
        item { ListHeading("On this network") }
        if (nearby.isEmpty()) {
            item {
                Row(Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Palette.Muted)
                    Spacer(Modifier.size(12.dp))
                    Text("Looking for Watchip servers…", style = MutedText)
                }
            }
        }
        items(nearby, key = { "found-" + it.info.id }) { probe ->
            ServerRow(
                name = probe.info.name,
                detail = listOfNotNull(Addresses.display(probe.base), probe.info.version?.let { "Watchip $it" }).joinToString(" · "),
                busy = busy == probe.info.id,
                onClick = { proceed(probe) },
                onRemove = null,
            )
        }
        item {
            Column(Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
                ListHeading("Add a server by address")
                OutlinedTextField(
                    value = address,
                    onValueChange = { address = it },
                    singleLine = true,
                    label = { Text("Address") },
                    placeholder = { Text("192.168.1.20 or watchip.example.com") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go, autoCorrectEnabled = false),
                    keyboardActions = KeyboardActions(onGo = { connect(address, "typed") }),
                    modifier = Modifier.fillMaxWidth().focusRing(RoundedCornerShape(4.dp)),
                )
                Spacer(Modifier.height(12.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    PrimaryButton(if (busy == "typed") "Connecting…" else "Connect", { connect(address, "typed") }, enabled = address.isNotBlank() && busy == null)
                }
                error?.let {
                    Spacer(Modifier.height(12.dp))
                    Text(it, color = Palette.Danger, style = MaterialTheme.typography.bodyMedium)
                }
                Spacer(Modifier.height(16.dp))
                Text(
                    "Watchip uses port 8460 unless it was changed. An address without http:// or https:// is tried with both.",
                    style = SmallLabel,
                )
            }
        }
    }
}

@Composable
private fun ListHeading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = Palette.Muted,
        modifier = Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(top = 16.dp, bottom = 8.dp),
    )
}

@Composable
private fun ServerRow(name: String, detail: String, busy: Boolean, onClick: () -> Unit, onRemove: (() -> Unit)?) {
    Row(
        Modifier.widthIn(max = 560.dp).fillMaxWidth().padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(
            Modifier
                .weight(1f)
                .focusRing(RoundedCornerShape(10.dp))
                .clip(RoundedCornerShape(10.dp))
                .background(Palette.Raised)
                .clickable(onClick = onClick)
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(name, style = MaterialTheme.typography.titleMedium)
                    Text(detail, style = SmallLabel)
                }
                if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = Palette.Accent)
            }
        }
        if (onRemove != null) RoundIconButton(Icons.Delete, "Forget $name", onRemove)
    }
}

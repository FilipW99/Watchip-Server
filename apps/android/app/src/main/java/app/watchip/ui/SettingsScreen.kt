package app.watchip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import app.watchip.AppState
import app.watchip.BuildConfig
import app.watchip.data.ApiException
import app.watchip.data.Preferences
import app.watchip.data.ServerInfo
import app.watchip.data.WatchipApi
import kotlinx.coroutines.launch

@Composable
fun SettingsScreen(state: AppState, api: WatchipApi, navigator: Navigator) {
    val layout = LocalLayout.current
    val scope = rememberCoroutineScope()
    val server = state.session?.server
    var info by remember { mutableStateOf<ServerInfo?>(null) }
    var preferences by remember { mutableStateOf<Preferences?>(null) }

    LaunchedEffect(api) {
        info = runCatching { api.server() }.getOrNull()
        preferences = runCatching { api.preferences() }.getOrNull()
    }

    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
        TopBar("Settings", onBack = { navigator.back() })
        Column(
            Modifier.padding(horizontal = layout.pageX).padding(bottom = layout.pageY + 24.dp).widthIn(max = 640.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Heading("Server")
            Text(info?.name ?: server?.name ?: "", style = MaterialTheme.typography.titleMedium)
            Text(
                listOfNotNull(api.base.toString().trimEnd('/'), (info?.version ?: server?.version)?.let { "Watchip $it" })
                    .joinToString(" · "),
                style = MutedText,
            )
            server?.username?.let { Text("Signed in as $it", style = MutedText) }
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                SecondaryButton("Switch server", { state.leaveServer() })
                SecondaryButton("Sign out", { scope.launch { state.signOut() } })
            }

            Heading("Playback")
            preferences?.let { current ->
                ToggleRow(
                    title = "Play the next episode automatically",
                    detail = "Saved for your account on this server, so it applies everywhere you watch.",
                    checked = current.autoplayNext,
                ) { on ->
                    preferences = current.copy(autoplayNext = on)
                    scope.launch {
                        preferences = runCatching { api.setAutoplay(on) }.getOrDefault(current)
                    }
                }
            }

            Heading("Sign in a TV")
            ApproveCode(api)

            Heading("About")
            Text("Watchip for Android ${BuildConfig.VERSION_NAME}", style = MaterialTheme.typography.titleSmall)
            Text(
                "Watchip is free software under the GNU Affero General Public License, version 3 or later. " +
                    "Source code: https://github.com/FilipW99/Watchip-Server",
                style = MutedText,
            )
            Text("Open-source software in this app", style = MaterialTheme.typography.titleSmall)
            Text(
                LICENCES.joinToString("\n") { (name, licence) -> "$name — $licence" },
                style = MutedText,
            )
        }
    }
}

/** Libraries bundled in the app (see app/build.gradle.kts). */
private val LICENCES = listOf(
    "AndroidX (Activity, Compose, Core, Lifecycle, Media3)" to "Apache License 2.0",
    "Kotlin standard library, kotlinx.coroutines, kotlinx.serialization" to "Apache License 2.0",
    "OkHttp and Okio" to "Apache License 2.0",
    "Coil" to "Apache License 2.0",
    "Material Design icons" to "Apache License 2.0",
)

@Composable
private fun Heading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = Palette.Accent,
        modifier = Modifier.padding(top = 16.dp),
    )
}

@Composable
private fun ToggleRow(title: String, detail: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .focusRing(RoundedCornerShape(10.dp))
            .clip(RoundedCornerShape(10.dp))
            .background(Palette.Raised)
            .clickable { onChange(!checked) }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(detail, style = SmallLabel)
        }
        Switch(
            checked = checked,
            onCheckedChange = null,
            colors = SwitchDefaults.colors(checkedTrackColor = Palette.Accent, checkedThumbColor = Palette.AccentInk),
        )
    }
}

/** Approving a code another device shows, so it signs in as this user. */
@Composable
private fun ApproveCode(api: WatchipApi) {
    val scope = rememberCoroutineScope()
    var code by remember { mutableStateOf("") }
    var message by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    fun approve() {
        if (busy || code.isBlank()) return
        busy = true
        scope.launch {
            message = try {
                val approved = api.approveCode(code.trim())
                code = ""
                "Signed in ${approved.deviceName ?: "the device"}."
            } catch (e: ApiException) {
                if (e.notFound) "This server doesn't support signing in with a code yet. Update Watchip." else e.message
            } finally {
                busy = false
            }
        }
    }

    Text("Enter the code a TV shows to sign it in as you.", style = MutedText)
    OutlinedTextField(
        value = code,
        onValueChange = { code = it.uppercase() },
        singleLine = true,
        label = { Text("Code") },
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { approve() }),
        modifier = Modifier.fillMaxWidth().focusRing(RoundedCornerShape(4.dp)),
    )
    Row { PrimaryButton(if (busy) "Signing in…" else "Sign in the TV", ::approve, enabled = !busy && code.isNotBlank()) }
    message?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
    Spacer(Modifier.height(4.dp))
}

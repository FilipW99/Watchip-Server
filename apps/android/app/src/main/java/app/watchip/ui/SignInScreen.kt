package app.watchip.ui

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
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.watchip.AppState
import app.watchip.data.Addresses
import app.watchip.data.ApiException
import app.watchip.data.Probe
import app.watchip.data.SavedServer
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Signing in to a server: with a password, or (easier with a TV remote)
 * with a code approved on another device (docs/connecting.md, section 5).
 */
@Composable
fun SignInScreen(state: AppState, navigator: Navigator, server: SavedServer, found: Probe.Found) {
    val layout = LocalLayout.current
    val api = remember(found.base) { state.api(Addresses.display(found.base), null) }
    // TVs start with a code; phones with the password form.
    var useCode by remember { mutableStateOf(layout.tv) }
    var codeUnsupported by remember { mutableStateOf(false) }

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(layout.page),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
            Text(server.name, style = MaterialTheme.typography.headlineMedium)
            Text(Addresses.display(found.base), style = MutedText)
            Spacer(Modifier.height(20.dp))
            if (found.info.setupRequired == true) {
                Text(
                    "Finish setting up this server in a browser at ${Addresses.display(found.base)}, then come back.",
                    style = MaterialTheme.typography.bodyLarge,
                )
                Spacer(Modifier.height(16.dp))
                SecondaryButton("Back", { navigator.back() })
                return@Column
            }
            if (useCode && !codeUnsupported) {
                CodeSignIn(
                    state = state,
                    api = api,
                    server = server,
                    unsupported = {
                        codeUnsupported = true
                        useCode = false
                    },
                )
                Spacer(Modifier.height(24.dp))
                SecondaryButton("Use a password instead", { useCode = false })
            } else {
                PasswordSignIn(state, api, server, Addresses.isInsecurePublic(found.base))
                if (!codeUnsupported) {
                    Spacer(Modifier.height(24.dp))
                    SecondaryButton("Sign in with a code instead", { useCode = true })
                }
            }
        }
    }
}

@Composable
private fun PasswordSignIn(state: AppState, api: app.watchip.data.WatchipApi, server: SavedServer, insecure: Boolean) {
    val scope = rememberCoroutineScope()
    var username by remember { mutableStateOf(server.username.orEmpty()) }
    var password by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val passwordFocus = remember { FocusRequester() }

    fun submit() {
        if (busy || username.isBlank() || password.isEmpty()) return
        busy = true
        error = null
        scope.launch {
            try {
                state.signedIn(server, api.login(username.trim(), password, state.deviceName))
            } catch (e: ApiException) {
                error = e.message
            } finally {
                busy = false
            }
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (insecure) {
            Text(
                "This address isn't encrypted (http), so your password travels over the internet as plain text. " +
                    "Use an https address when you're away from home.",
                color = Palette.Danger,
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        OutlinedTextField(
            value = username,
            onValueChange = { username = it },
            label = { Text("Username") },
            singleLine = true,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next, autoCorrectEnabled = false),
            keyboardActions = KeyboardActions(onNext = { passwordFocus.requestFocus() }),
            modifier = Modifier.fillMaxWidth().focusRing(RoundedCornerShape(4.dp)),
        )
        OutlinedTextField(
            value = password,
            onValueChange = { password = it },
            label = { Text("Password") },
            singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { submit() }),
            modifier = Modifier.fillMaxWidth().focusRequester(passwordFocus).focusRing(RoundedCornerShape(4.dp)),
        )
        Row {
            PrimaryButton(if (busy) "Signing in…" else "Sign in", ::submit, enabled = !busy && username.isNotBlank() && password.isNotEmpty())
        }
        error?.let { Text(it, color = Palette.Danger) }
    }
}

@Composable
private fun CodeSignIn(state: AppState, api: app.watchip.data.WatchipApi, server: SavedServer, unsupported: () -> Unit) {
    var code by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var attempt by remember { mutableIntStateOf(0) }

    // Ask for a code, then wait for someone to approve it; a new code when it expires.
    LaunchedEffect(attempt) {
        error = null
        val started = try {
            api.startCodeSignIn(state.deviceName)
        } catch (e: ApiException) {
            if (e.notFound) unsupported() else error = e.message
            return@LaunchedEffect
        }
        code = started.code
        while (true) {
            delay(started.interval.coerceIn(1, 10) * 1000L)
            val poll = try {
                api.pollCodeSignIn(started.secret)
            } catch (e: ApiException) {
                if (e.status == 0) continue
                error = e.message
                return@LaunchedEffect
            }
            when (poll.status) {
                "approved" -> {
                    val token = poll.token
                    val user = poll.user
                    if (token != null && user != null) {
                        state.signedIn(server, app.watchip.data.LoginResponse(token, user))
                        return@LaunchedEffect
                    }
                }
                "expired" -> {
                    attempt++
                    return@LaunchedEffect
                }
            }
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Sign in with a code", style = MaterialTheme.typography.titleLarge)
        Text(
            "On your phone or computer, open ${Addresses.display(api.base)}/link and enter this code:",
            style = MaterialTheme.typography.bodyLarge,
        )
        Text(
            code?.chunked(3)?.joinToString(" ") ?: "…",
            fontSize = 44.sp,
            fontWeight = FontWeight.Bold,
            fontFamily = FontFamily.Monospace,
            color = Palette.Accent,
            letterSpacing = 4.sp,
        )
        Text("Signed-in users can also approve it in the Watchip app under Settings.", style = MutedText)
        error?.let {
            Text(it, color = Palette.Danger)
            PrimaryButton("Try again", { attempt++ })
        }
    }
}

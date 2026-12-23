package app.watchip.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import app.watchip.AppState
import app.watchip.data.Probe
import app.watchip.data.SavedServer

/** The app's pages. */
sealed interface Screen {
    data object Servers : Screen
    data class SignIn(val server: SavedServer, val found: Probe.Found) : Screen
    data object Home : Screen
    data class Library(val id: Long, val name: String) : Screen
    data class Detail(val id: Long) : Screen
    data object Search : Screen
    data object Settings : Screen

    /** [start] in seconds; null resumes where the user left off. */
    data class Player(val itemId: Long, val start: Double?) : Screen
}

/** A stack of pages; Back pops it. */
class Navigator(first: Screen) {
    val stack = mutableStateListOf(first)
    val current: Screen get() = stack.last()

    fun go(screen: Screen) {
        stack.add(screen)
    }

    /** Replaces the current page (the player moving on to the next episode). */
    fun replace(screen: Screen) {
        stack[stack.lastIndex] = screen
    }

    fun back(): Boolean {
        if (stack.size <= 1) return false
        stack.removeAt(stack.lastIndex)
        return true
    }

    fun reset(screen: Screen) {
        stack.clear()
        stack.add(screen)
    }
}

@Composable
fun WatchipRoot(state: AppState) {
    val session = state.session
    val navigator = remember { Navigator(if (session != null) Screen.Home else Screen.Servers) }

    // Signing in, out or switching servers starts over.
    LaunchedEffect(session?.server?.id, session?.api) {
        when {
            session != null -> if (navigator.stack.none { it == Screen.Home }) navigator.reset(Screen.Home)
            navigator.current !is Screen.Servers && navigator.current !is Screen.SignIn -> navigator.reset(Screen.Servers)
        }
    }

    BackHandler(enabled = navigator.stack.size > 1) { navigator.back() }

    // Keeps each page's scroll position while it's under another one.
    val saveable = rememberSaveableStateHolder()
    Box(Modifier.fillMaxSize().background(Palette.Background)) {
        val screen = navigator.current
        saveable.SaveableStateProvider(screen.toString()) {
            val api = session?.api
            when {
                screen is Screen.Servers -> ServersScreen(state, navigator)
                screen is Screen.SignIn -> SignInScreen(state, navigator, screen.server, screen.found)
                api == null -> ServersScreen(state, navigator)
                screen is Screen.Home -> HomeScreen(state, api, navigator)
                screen is Screen.Library -> LibraryScreen(api, navigator, screen)
                screen is Screen.Detail -> DetailScreen(api, navigator, screen.id)
                screen is Screen.Search -> SearchScreen(api, navigator)
                screen is Screen.Settings -> SettingsScreen(state, api, navigator)
                screen is Screen.Player -> PlayerScreen(state, api, navigator, screen)
            }
        }
    }
}

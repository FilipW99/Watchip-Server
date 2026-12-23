package app.watchip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import app.watchip.AppState
import app.watchip.data.ApiException
import app.watchip.data.Home
import app.watchip.data.Item
import app.watchip.data.Library
import app.watchip.data.WatchipApi

/** Opening an item: its detail page (the Play button is there). */
fun Navigator.open(item: Item) = go(Screen.Detail(item.id))

@Composable
fun HomeScreen(state: AppState, api: WatchipApi, navigator: Navigator) {
    val layout = LocalLayout.current
    var home by remember { mutableStateOf<Home?>(null) }
    var libraries by remember { mutableStateOf<List<Library>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    val firstCard = remember { FocusRequester() }

    LaunchedEffect(api, reload) {
        error = null
        try {
            home = api.home()
            libraries = api.libraries()
        } catch (e: ApiException) {
            // Away from home: try the server's other addresses before giving up.
            if (e.status == 0 && state.failover()) return@LaunchedEffect
            if (home == null) error = e.message
        }
    }

    LaunchedEffect(home != null) {
        if (home != null && layout.tv) runCatching { firstCard.requestFocus() }
    }

    val current = home
    LazyColumn(
        Modifier.fillMaxSize(),
        contentPadding = PaddingValues(bottom = layout.pageY + 24.dp),
    ) {
        item {
            TopBar(
                title = state.session?.server?.name ?: "Watchip",
                onSearch = { navigator.go(Screen.Search) },
                onSettings = { navigator.go(Screen.Settings) },
            )
        }
        if (libraries.isNotEmpty()) {
            item {
                LazyRow(
                    contentPadding = PaddingValues(horizontal = layout.pageX),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    items(libraries, key = { it.id }) { library ->
                        Chip(library.name) { navigator.go(Screen.Library(library.id, library.name)) }
                    }
                }
            }
        }
        when {
            error != null -> item { ErrorMessage(error!!, retry = { reload++ }, modifier = Modifier.padding(top = 48.dp)) }
            current == null -> item { Loading(Modifier.padding(top = 96.dp)) }
            else -> {
                var focusGiven = false
                fun focusFor(): FocusRequester? = if (!focusGiven) firstCard.also { focusGiven = true } else null
                if (current.continueWatching.isNotEmpty()) {
                    item(key = "continue") {
                        CardRow("Continue watching", current.continueWatching, focusFor()) { item, modifier ->
                            WideCard(item, api, { navigator.open(item) }, modifier)
                        }
                    }
                }
                current.libraries.filter { it.recentlyAdded.isNotEmpty() }.forEach { row ->
                    val focus = focusFor()
                    item(key = "recent-${row.library.id}") {
                        CardRow("Recently added in ${row.library.name}", row.recentlyAdded, focus) { item, modifier ->
                            PosterCard(item, api, { navigator.open(item) }, modifier)
                        }
                    }
                }
                if (current.continueWatching.isEmpty() && current.libraries.all { it.recentlyAdded.isEmpty() }) {
                    item {
                        Text(
                            "Nothing here yet. Add a library in the server's settings (in a browser), and it shows up here once it's scanned.",
                            style = MutedText,
                            modifier = Modifier.padding(horizontal = layout.pageX, vertical = 32.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun TopBar(title: String, onSearch: (() -> Unit)? = null, onSettings: (() -> Unit)? = null, onBack: (() -> Unit)? = null) {
    val layout = LocalLayout.current
    Row(
        Modifier
            .fillMaxWidth()
            .statusBarsPadding()
            .padding(horizontal = layout.pageX - if (onBack != null) 8.dp else 0.dp, vertical = 12.dp)
            .padding(top = if (layout.tv) layout.pageY - 12.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // TVs have a Back button on the remote.
        if (onBack != null && !layout.tv) {
            RoundIconButton(Icons.Back, "Back", onBack)
            Spacer(Modifier.padding(4.dp))
        }
        Text(title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f), maxLines = 1)
        if (onSearch != null) RoundIconButton(Icons.Search, "Search", onSearch)
        if (onSettings != null) RoundIconButton(Icons.Settings, "Settings", onSettings)
    }
}

@Composable
fun Chip(text: String, modifier: Modifier = Modifier, selected: Boolean = false, onClick: () -> Unit) {
    Box(
        modifier
            .focusRing(RoundedCornerShape(50))
            .clip(RoundedCornerShape(50))
            .background(if (selected) Palette.Accent else Palette.Raised)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Text(text, color = if (selected) Palette.AccentInk else Palette.Text, style = MaterialTheme.typography.labelLarge)
    }
}

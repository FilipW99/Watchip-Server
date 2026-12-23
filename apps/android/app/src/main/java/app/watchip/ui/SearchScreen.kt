package app.watchip.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import app.watchip.data.ApiException
import app.watchip.data.Item
import app.watchip.data.WatchipApi
import kotlinx.coroutines.delay

@Composable
fun SearchScreen(api: WatchipApi, navigator: Navigator) {
    val layout = LocalLayout.current
    var query by rememberSaveable { mutableStateOf("") }
    var results by remember { mutableStateOf<List<Item>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val field = remember { FocusRequester() }

    LaunchedEffect(Unit) { runCatching { field.requestFocus() } }
    LaunchedEffect(query) {
        if (query.isBlank()) {
            results = null
            return@LaunchedEffect
        }
        delay(350)
        try {
            results = api.search(query.trim())
            error = null
        } catch (e: ApiException) {
            error = e.message
        }
    }

    LazyVerticalGrid(
        columns = GridCells.Adaptive(layout.posterWidth + 4.dp),
        contentPadding = PaddingValues(start = layout.pageX, end = layout.pageX, bottom = layout.pageY + 24.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalArrangement = Arrangement.spacedBy(18.dp),
        modifier = Modifier.fillMaxSize(),
    ) {
        item(span = { GridItemSpan(maxLineSpan) }) { TopBar("Search", onBack = { navigator.back() }) }
        item(span = { GridItemSpan(maxLineSpan) }) {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                placeholder = { Text("Movies, shows and episodes") },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                modifier = Modifier.fillMaxWidth().focusRequester(field).focusRing(RoundedCornerShape(4.dp)),
            )
        }
        error?.let { message -> item(span = { GridItemSpan(maxLineSpan) }) { Text(message, color = Palette.Danger) } }
        val found = results
        if (found != null && found.isEmpty()) {
            item(span = { GridItemSpan(maxLineSpan) }) {
                Text("Nothing found for “$query”.", style = MutedText, modifier = Modifier.padding(top = 16.dp))
            }
        }
        items(found ?: emptyList(), key = { it.id }) { item ->
            if (item.kind == "episode") {
                WideCard(item, api, { navigator.open(item) }, width = null)
            } else {
                PosterCard(item, api, { navigator.open(item) }, width = null)
            }
        }
    }
}

package app.watchip.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import app.watchip.data.ApiException
import app.watchip.data.Item
import app.watchip.data.WatchipApi

private val SORTS = listOf("title" to "A–Z", "added" to "Recently added", "year" to "Year", "rating" to "Rating")
private const val PAGE = 100

@Composable
fun LibraryScreen(api: WatchipApi, navigator: Navigator, screen: Screen.Library) {
    val layout = LocalLayout.current
    var sort by rememberSaveable { mutableStateOf("title") }
    val items = remember(sort) { mutableStateListOf<Item>() }
    var total by remember(sort) { mutableStateOf<Int?>(null) }
    var loading by remember(sort) { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    val grid = rememberLazyGridState()
    val firstCard = remember { FocusRequester() }

    suspend fun loadMore() {
        if (loading || (total != null && items.size >= total!!)) return
        loading = true
        try {
            val page = api.libraryItems(screen.id, sort, items.size, PAGE)
            items.addAll(page.items)
            total = page.total
            error = null
        } catch (e: ApiException) {
            error = e.message
        } finally {
            loading = false
        }
    }

    LaunchedEffect(sort, attempt) { loadMore() }
    val nearEnd by remember {
        derivedStateOf {
            val last = grid.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
            last >= grid.layoutInfo.totalItemsCount - 12
        }
    }
    LaunchedEffect(nearEnd, items.size) { if (nearEnd && items.isNotEmpty()) loadMore() }
    LaunchedEffect(items.isNotEmpty()) {
        if (items.isNotEmpty() && layout.tv) runCatching { firstCard.requestFocus() }
    }

    LazyVerticalGrid(
        state = grid,
        columns = GridCells.Adaptive(layout.posterWidth + if (layout.tv) 8.dp else 4.dp),
        contentPadding = PaddingValues(start = layout.pageX, end = layout.pageX, bottom = layout.pageY + 24.dp),
        horizontalArrangement = Arrangement.spacedBy(if (layout.tv) 18.dp else 12.dp),
        verticalArrangement = Arrangement.spacedBy(18.dp),
        modifier = Modifier.fillMaxSize(),
    ) {
        item(span = { GridItemSpan(maxLineSpan) }) {
            TopBar(screen.name, onSearch = { navigator.go(Screen.Search) }, onBack = { navigator.back() })
        }
        item(span = { GridItemSpan(maxLineSpan) }) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.padding(bottom = 8.dp)) {
                SORTS.forEach { (key, label) -> Chip(label, selected = sort == key) { sort = key } }
            }
        }
        itemsIndexed(items, key = { _, item -> item.id }) { index, item ->
            PosterCard(
                item,
                api,
                { navigator.open(item) },
                modifier = if (index == 0) Modifier.initialFocus(firstCard) else Modifier,
                width = null,
            )
        }
        when {
            error != null -> item(span = { GridItemSpan(maxLineSpan) }) {
                ErrorMessage(
                    error!!,
                    retry = {
                        error = null
                        attempt++
                    },
                )
            }
            total == 0 -> item(span = { GridItemSpan(maxLineSpan) }) {
                ErrorMessage("This library is empty.", retry = null)
            }
            total == null -> item(span = { GridItemSpan(maxLineSpan) }) { Loading(Modifier.padding(48.dp)) }
        }
    }
}

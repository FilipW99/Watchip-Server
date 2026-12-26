package app.watchip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.watchip.data.ApiException
import app.watchip.data.Item
import app.watchip.data.ItemDetail
import app.watchip.data.MediaFile
import app.watchip.data.WatchipApi
import coil3.compose.AsyncImage
import kotlinx.coroutines.launch
import java.io.IOException
import java.util.Locale

@Composable
fun DetailScreen(api: WatchipApi, navigator: Navigator, id: Long) {
    var detail by remember(id) { mutableStateOf<ItemDetail?>(null) }
    var error by remember(id) { mutableStateOf<String?>(null) }
    var reload by remember { mutableIntStateOf(0) }

    // Runs again on coming back from the player, so progress is current.
    LaunchedEffect(id, reload) {
        try {
            detail = api.item(id)
            error = null
        } catch (e: ApiException) {
            error = e.message
        }
    }

    val current = detail
    when {
        current != null -> Detail(api, navigator, current, changed = { reload++ })
        error != null -> ErrorMessage(error!!, retry = { reload++ })
        else -> Loading()
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Detail(api: WatchipApi, navigator: Navigator, detail: ItemDetail, changed: () -> Unit) {
    val layout = LocalLayout.current
    val item = detail.item
    val scope = rememberCoroutineScope()
    val primary = remember { FocusRequester() }

    val listState = rememberLazyListState()

    LaunchedEffect(item.id) {
        if (layout.tv) runCatching { primary.requestFocus() }
    }

    // An episode's page lists the show's episodes too, from its own season,
    // to switch to another one.
    var seasons by remember(item.id) { mutableStateOf<List<Item>>(emptyList()) }
    var shownSeason by remember(item.id) { mutableStateOf(item.parentId) }
    var seasonEpisodes by remember(item.id) { mutableStateOf<List<Item>?>(null) }
    if (item.kind == "episode") {
        LaunchedEffect(item.showId) {
            val showId = item.showId ?: return@LaunchedEffect
            try {
                val list = api.children(showId)
                // Specials go last, as on the show's page.
                seasons = list.filter { it.seasonNumber != 0 } + list.filter { it.seasonNumber == 0 }
            } catch (_: IOException) {
                // The page works without the list.
            }
        }
        LaunchedEffect(shownSeason) {
            val id = shownSeason ?: return@LaunchedEffect
            seasonEpisodes = null
            seasonEpisodes = try {
                api.children(id)
            } catch (_: IOException) {
                emptyList()
            }
        }
    }

    LazyColumn(Modifier.fillMaxSize(), state = listState, contentPadding = PaddingValues(bottom = layout.pageY + 24.dp)) {
        item {
            Box(Modifier.fillMaxWidth()) {
                val backdrop = api.imageUrl(item.backdropPath, "w1280") ?: api.imageUrl(item.stillPath, "w780")
                if (backdrop != null) {
                    AsyncImage(
                        model = backdrop,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxWidth().aspectRatio(if (layout.tv) 3.2f else 16f / 9f),
                    )
                    Box(
                        Modifier.matchParentSize().background(
                            Brush.verticalGradient(0.3f to Color.Transparent, 1f to Palette.Background),
                        ),
                    )
                } else {
                    Spacer(Modifier.height(72.dp))
                }
                Box(Modifier.align(Alignment.TopStart)) { TopBar("", onBack = { navigator.back() }) }
            }
        }
        item {
            Column(Modifier.padding(horizontal = layout.pageX).widthIn(max = 900.dp)) {
                val parentTitle = item.showTitle
                if (parentTitle != null && item.kind != "show") {
                    Text(
                        parentTitle,
                        style = MaterialTheme.typography.titleMedium,
                        color = Palette.Muted,
                        modifier = Modifier.clip(RoundedCornerShape(4.dp)).clickable { item.showId?.let { navigator.go(Screen.Detail(it)) } },
                    )
                }
                Text(
                    if (item.kind == "episode") listOfNotNull(episodeCode(item), item.title).joinToString(" · ") else cardTitle(item),
                    style = MaterialTheme.typography.headlineMedium,
                )
                Spacer(Modifier.height(6.dp))
                Text(metaLine(item), style = MutedText)
                item.tagline?.takeIf { it.isNotBlank() }?.let {
                    Spacer(Modifier.height(8.dp))
                    Text(it, style = MaterialTheme.typography.titleSmall)
                }
                Spacer(Modifier.height(16.dp))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    PlayButtons(item, detail.onDeck, navigator, Modifier.focusRequester(primary))
                    val watched = item.watch?.watched == true ||
                        (item.episodes?.let { it.total > 0 && it.watched >= it.total } == true)
                    SecondaryButton(
                        if (watched) "Mark as unwatched" else "Mark as watched",
                        {
                            scope.launch {
                                runCatching { api.setWatched(item.id, !watched) }
                                changed()
                            }
                        },
                        icon = if (watched) null else Icons.Check,
                    )
                }
                item.overview?.takeIf { it.isNotBlank() }?.let {
                    Spacer(Modifier.height(16.dp))
                    Text(it, style = MaterialTheme.typography.bodyLarge)
                }
                detail.files.firstOrNull()?.let {
                    Spacer(Modifier.height(12.dp))
                    Text(fileLine(it), style = SmallLabel)
                }
            }
        }
        when (item.kind) {
            "show" -> if (detail.children.isNotEmpty()) {
                item {
                    CardRow("Seasons", detail.children) { season, modifier ->
                        PosterCard(season, api, { navigator.open(season) }, modifier)
                    }
                }
            }
            "season" -> {
                item { SectionTitle("Episodes") }
                items(detail.children, key = { it.id }) { episode ->
                    EpisodeRow(episode, api) { navigator.open(episode) }
                }
            }
            "episode" -> if (seasons.isNotEmpty()) {
                item(key = "episodes-title") { SectionTitle("Episodes") }
                if (seasons.size > 1) {
                    item(key = "seasons") {
                        LazyRow(
                            Modifier.padding(bottom = 8.dp),
                            contentPadding = PaddingValues(horizontal = layout.pageX),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            items(seasons, key = { it.id }) { s ->
                                Chip(s.title, selected = s.id == shownSeason) { shownSeason = s.id }
                            }
                        }
                    }
                }
                val list = seasonEpisodes
                if (list == null) {
                    item(key = "episodes-loading") { Loading(Modifier.padding(vertical = 24.dp)) }
                } else {
                    items(list, key = { it.id }) { episode ->
                        EpisodeRow(episode, api, current = episode.id == item.id) {
                            if (episode.id != item.id) {
                                // Takes this page's place, so Back still goes
                                // where the first episode was opened from.
                                navigator.replace(Screen.Detail(episode.id))
                            } else {
                                scope.launch {
                                    listState.animateScrollToItem(0)
                                    runCatching { primary.requestFocus() }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** Play, or Resume and Play from start; for shows and seasons, the episode to go on with. */
@Composable
private fun PlayButtons(item: Item, onDeck: Item?, navigator: Navigator, modifier: Modifier) {
    val target = if (item.playable) item else onDeck ?: return
    val prefix = if (target.id != item.id) episodeCode(target)?.let { "$it  " } ?: "" else ""
    val watch = target.watch
    if (watch != null && watch.inProgress) {
        PrimaryButton(
            "${prefix}Resume from ${formatTime(watch.positionSecs)}",
            { navigator.go(Screen.Player(target.id, watch.positionSecs)) },
            modifier = modifier,
            icon = Icons.Play,
        )
        SecondaryButton("Play from start", { navigator.go(Screen.Player(target.id, 0.0)) })
    } else {
        PrimaryButton("${prefix}Play", { navigator.go(Screen.Player(target.id, 0.0)) }, modifier = modifier, icon = Icons.Play)
    }
}

/** An episode in a list; [current] marks the one whose page it's on. */
@Composable
private fun EpisodeRow(episode: Item, api: WatchipApi, current: Boolean = false, onClick: () -> Unit) {
    val layout = LocalLayout.current
    Row(
        Modifier
            .padding(horizontal = layout.pageX - 8.dp, vertical = 4.dp)
            .fillMaxWidth()
            .focusRing(RoundedCornerShape(10.dp))
            .clip(RoundedCornerShape(10.dp))
            .background(if (current) Palette.Raised else Color.Transparent)
            .clickable(onClick = onClick)
            .padding(8.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Box(Modifier.width(if (layout.tv) 220.dp else 150.dp)) {
            WideCardImage(episode, api)
        }
        Column(Modifier.weight(1f)) {
            Text(
                listOfNotNull(episode.episodeNumber?.let { "$it." }, episode.title).joinToString(" "),
                style = MaterialTheme.typography.titleMedium,
                color = if (current) Palette.Accent else Color.Unspecified,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            val meta = listOfNotNull(
                episode.runtimeMinutes?.let(::formatRuntime),
                episode.watch?.takeIf { it.inProgress }?.let { "${formatTime(it.positionSecs)} watched" },
            )
            if (meta.isNotEmpty()) Text(meta.joinToString(" · "), style = SmallLabel)
            episode.overview?.let {
                Text(it, style = MutedText, maxLines = if (layout.tv) 2 else 3, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun WideCardImage(item: Item, api: WatchipApi) {
    Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(RoundedCornerShape(8.dp)).background(Palette.Raised)) {
        val image = api.imageUrl(item.stillPath, "w300") ?: api.imageUrl(item.backdropPath, "w300")
        if (image != null) {
            AsyncImage(model = image, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        }
        item.progressFraction()?.let { ProgressBar(it, Modifier.align(Alignment.BottomCenter)) }
    }
}

private fun metaLine(item: Item): String = listOfNotNull(
    item.year?.toString(),
    item.runtimeMinutes?.takeIf { it > 0 }?.let(::formatRuntime),
    item.rating?.takeIf { it > 0 }?.let { String.format(Locale.US, "★ %.1f", it) },
    item.genres.take(3).takeIf { it.isNotEmpty() }?.joinToString(", "),
    item.episodes?.takeIf { item.kind != "episode" && it.total > 0 }?.let { "${it.watched} of ${it.total} episodes watched" },
).joinToString(" · ")

/** "MKV · HEVC 3840×2160 · EAC3 5.1". */
private fun fileLine(file: MediaFile): String = listOfNotNull(
    file.container?.uppercase(),
    file.videoCodec?.let { codec ->
        listOfNotNull(codec.uppercase(), if (file.width != null && file.height != null) "${file.width}×${file.height}" else null)
            .joinToString(" ")
    },
    file.audioCodec?.let { codec ->
        listOfNotNull(codec.uppercase(), file.audioChannels?.let(::channelLayout)).joinToString(" ")
    },
).joinToString(" · ")

fun channelLayout(channels: Int): String = when (channels) {
    1 -> "mono"
    2 -> "stereo"
    6 -> "5.1"
    8 -> "7.1"
    else -> "$channels ch"
}

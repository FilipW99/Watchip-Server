package app.watchip.ui

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.watchip.data.Item
import app.watchip.data.WatchipApi
import coil3.compose.AsyncImage

/**
 * Shows which element has the remote's focus: an accent ring, and on a TV a
 * slight zoom. Put it before `clickable`, whose focus it follows.
 */
fun Modifier.focusRing(shape: Shape = RoundedCornerShape(8.dp), zoom: Boolean = false): Modifier = composed {
    var focused by remember { mutableStateOf(false) }
    val scale by animateFloatAsState(if (focused && zoom) 1.06f else 1f, label = "focus zoom")
    this
        .graphicsLayer {
            scaleX = scale
            scaleY = scale
        }
        .border(3.dp, if (focused) Palette.Accent else Color.Transparent, shape)
        .onFocusChanged { focused = it.isFocused }
}

/** Requests focus once composed when [request] is set (the first card on a TV page). */
fun Modifier.initialFocus(requester: FocusRequester?): Modifier =
    if (requester == null) this else focusRequester(requester)

@Composable
fun PrimaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, icon: ImageVector? = null, enabled: Boolean = true) {
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier.focusRing(RoundedCornerShape(50)),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(8.dp))
        }
        Text(text, maxLines = 1)
    }
}

@Composable
fun SecondaryButton(text: String, onClick: () -> Unit, modifier: Modifier = Modifier, icon: ImageVector? = null, enabled: Boolean = true) {
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier.focusRing(RoundedCornerShape(50)),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp),
        colors = ButtonDefaults.outlinedButtonColors(contentColor = Palette.Text),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(8.dp))
        }
        Text(text, maxLines = 1)
    }
}

/** A round icon button that shows the remote's focus. */
@Composable
fun RoundIconButton(icon: ImageVector, description: String, onClick: () -> Unit, modifier: Modifier = Modifier, size: Dp = 44.dp) {
    Box(
        modifier = modifier
            .size(size)
            .focusRing(CircleShape)
            .clip(CircleShape)
            .clickable(onClick = onClick)
            .padding(10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = description, tint = Palette.Text)
    }
}

@Composable
fun Loading(modifier: Modifier = Modifier) {
    Box(modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(color = Palette.Accent)
    }
}

@Composable
fun ErrorMessage(message: String, retry: (() -> Unit)?, modifier: Modifier = Modifier) {
    Column(
        modifier.fillMaxSize().padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Text(message, style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center)
        if (retry != null) {
            Spacer(Modifier.height(16.dp))
            PrimaryButton("Try again", retry)
        }
    }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    val layout = LocalLayout.current
    Text(
        text,
        style = MaterialTheme.typography.titleMedium,
        modifier = modifier.padding(start = layout.pageX, end = layout.pageX, top = 20.dp, bottom = 10.dp),
    )
}

/** A horizontal row of cards with a title. */
@Composable
fun <T> CardRow(
    title: String,
    items: List<T>,
    focusFirst: FocusRequester? = null,
    card: @Composable (item: T, modifier: Modifier) -> Unit,
) {
    val layout = LocalLayout.current
    Column {
        SectionTitle(title)
        LazyRow(
            contentPadding = PaddingValues(horizontal = layout.pageX),
            horizontalArrangement = Arrangement.spacedBy(if (layout.tv) 18.dp else 12.dp),
        ) {
            itemsIndexed(items) { index, item ->
                card(item, if (index == 0) Modifier.initialFocus(focusFirst) else Modifier)
            }
        }
    }
}

/** A thin bar showing how far into an item the user is. */
@Composable
fun ProgressBar(fraction: Float, modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().height(4.dp).background(Color.Black.copy(alpha = 0.6f))) {
        Box(Modifier.fillMaxWidth(fraction.coerceIn(0f, 1f)).height(4.dp).background(Palette.Accent))
    }
}

fun Item.progressFraction(): Float? {
    val watch = watch ?: return null
    if (!watch.inProgress) return null
    val duration = watch.durationSecs ?: runtimeMinutes?.let { it * 60.0 } ?: return null
    return (watch.positionSecs / duration).toFloat()
}

/** A poster (2:3) with the title below: movies, shows and seasons. */
@Composable
fun PosterCard(item: Item, api: WatchipApi, onClick: () -> Unit, modifier: Modifier = Modifier, width: Dp? = LocalLayout.current.posterWidth) {
    val tv = LocalLayout.current.tv
    Column(modifier.then(if (width != null) Modifier.width(width) else Modifier.fillMaxWidth())) {
        Box(
            Modifier
                .fillMaxWidth()
                .aspectRatio(2f / 3f)
                .focusRing(RoundedCornerShape(8.dp), zoom = tv)
                .clip(RoundedCornerShape(8.dp))
                .background(Palette.Raised)
                .clickable(onClick = onClick),
        ) {
            val image = api.imageUrl(item.posterPath, "w342")
            if (image != null) {
                AsyncImage(model = image, contentDescription = item.title, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
            } else {
                Text(
                    item.title,
                    style = MaterialTheme.typography.titleSmall,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.align(Alignment.Center).padding(8.dp),
                )
            }
            WatchedBadge(item, Modifier.align(Alignment.TopEnd).padding(6.dp))
            item.progressFraction()?.let { ProgressBar(it, Modifier.align(Alignment.BottomCenter)) }
        }
        Text(
            cardTitle(item),
            style = MaterialTheme.typography.bodyMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp),
        )
        cardSubtitle(item)?.let {
            Text(it, style = SmallLabel, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** A 16:9 picture with titles below: episodes and "Continue watching". */
@Composable
fun WideCard(item: Item, api: WatchipApi, onClick: () -> Unit, modifier: Modifier = Modifier, width: Dp? = LocalLayout.current.wideWidth) {
    val tv = LocalLayout.current.tv
    Column(modifier.then(if (width != null) Modifier.width(width) else Modifier.fillMaxWidth())) {
        Box(
            Modifier
                .fillMaxWidth()
                .aspectRatio(16f / 9f)
                .focusRing(RoundedCornerShape(8.dp), zoom = tv)
                .clip(RoundedCornerShape(8.dp))
                .background(Palette.Raised)
                .clickable(onClick = onClick),
        ) {
            val image = api.imageUrl(item.stillPath, "w500") ?: api.imageUrl(item.backdropPath, "w780")
            if (image != null) {
                AsyncImage(model = image, contentDescription = item.title, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
            }
            WatchedBadge(item, Modifier.align(Alignment.TopEnd).padding(6.dp))
            item.progressFraction()?.let { ProgressBar(it, Modifier.align(Alignment.BottomCenter)) }
        }
        Text(
            if (item.kind == "episode") item.showTitle ?: item.title else item.title,
            style = MaterialTheme.typography.bodyMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp),
        )
        if (item.kind == "episode") {
            Text(
                listOfNotNull(episodeCode(item), item.title).joinToString(" · "),
                style = SmallLabel,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun WatchedBadge(item: Item, modifier: Modifier) {
    val watched = item.watch?.watched == true ||
        (item.episodes?.let { it.total > 0 && it.watched >= it.total } == true)
    if (!watched) return
    Box(
        modifier.size(22.dp).clip(CircleShape).background(Palette.Accent),
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Check, contentDescription = "Watched", tint = Palette.AccentInk, modifier = Modifier.size(16.dp))
    }
}

/** A dark fade over artwork so text on it stays readable. */
val Scrim = Brush.verticalGradient(listOf(Color.Transparent, Palette.Background))

fun cardTitle(item: Item): String = when (item.kind) {
    "season" -> item.title.ifBlank { "Season ${item.seasonNumber}" }
    else -> item.title
}

fun cardSubtitle(item: Item): String? = when (item.kind) {
    "show" -> item.episodes?.let { counts ->
        val left = counts.total - counts.watched
        if (counts.watched in 1 until counts.total) "$left unwatched" else item.year?.toString()
    } ?: item.year?.toString()
    "season" -> item.episodes?.let { "${it.total} episodes" }
    else -> item.year?.toString()
}

/** "S1 · E2", or "Special 3". */
fun episodeCode(item: Item): String? {
    val season = item.seasonNumber
    val episode = item.episodeNumber ?: return null
    return when (season) {
        null -> "E$episode"
        0 -> "Special $episode"
        else -> "S$season · E$episode"
    }
}

/** 1:23:45 or 23:45. */
fun formatTime(totalSeconds: Double): String {
    val seconds = totalSeconds.coerceAtLeast(0.0).toLong()
    val h = seconds / 3600
    val m = (seconds % 3600) / 60
    val s = seconds % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}

/** "1 h 52 min". */
fun formatRuntime(minutes: Int): String = if (minutes >= 60) "${minutes / 60} h ${minutes % 60} min" else "$minutes min"

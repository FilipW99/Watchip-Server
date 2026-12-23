// The player's subtitle tools, as in the web client's player: moving the
// shown subtitles earlier or later (or syncing them to the speech), and
// finding subtitles online.

package app.watchip.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.watchip.data.ApiException
import app.watchip.data.OnlineSubtitle
import app.watchip.data.OnlineSubtitleSearch
import app.watchip.data.WatchipApi
import app.watchip.player.Playback
import app.watchip.player.SUBTITLE_LANGUAGES
import app.watchip.player.describeTiming
import app.watchip.player.details
import app.watchip.player.isUnchanged
import app.watchip.player.languageName
import kotlinx.coroutines.launch
import kotlin.math.abs

/** Steps in seconds: the small ones first, so OK on the remote fine-tunes. */
private val TIMING_STEPS = listOf(-1.0, -0.1, 0.1, 1.0)

/**
 * Moving the shown subtitles earlier or later, or syncing them to the
 * speech. A panel at the top rather than a dialog, so the video and its
 * subtitles keep playing underneath while the timing changes.
 */
@Composable
fun SubtitleTimingPanel(playback: Playback, onClose: () -> Unit, modifier: Modifier = Modifier) {
    val layout = LocalLayout.current
    val track = playback.timedTrack
    val timing = track?.let { playback.timings[it.id] }
    val small = remember { FocusRequester() }
    Column(
        modifier
            .padding(horizontal = layout.pageX, vertical = layout.pageY)
            .widthIn(max = 600.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(Palette.Raised.copy(alpha = 0.92f))
            .padding(20.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text("Subtitle timing", style = MaterialTheme.typography.titleMedium)
        Spacer(Modifier.height(4.dp))
        Text(describeTiming(timing), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        Spacer(Modifier.height(12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (delta in TIMING_STEPS) {
                val label = (if (delta > 0) "+" else "\u2212") + (if (abs(delta) < 1) "0.1" else "1") + " s"
                SecondaryButton(
                    label,
                    { playback.shiftSubtitles(delta) },
                    modifier = if (delta == 0.1) Modifier.focusRequester(small) else Modifier,
                )
            }
        }
        Spacer(Modifier.height(6.dp))
        Text("\u2212 shows them earlier, + later.", style = MutedText)
        playback.syncMessage?.let { message ->
            Spacer(Modifier.height(8.dp))
            Text(message, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        }
        Spacer(Modifier.height(12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            // Stays enabled while syncing, so the remote's focus doesn't fall off it.
            SecondaryButton(if (playback.syncing) "Syncing\u2026" else "Sync with the speech", playback::syncSubtitles)
            if (!timing.isUnchanged) SecondaryButton("As in the file", playback::resetSubtitleTiming)
            PrimaryButton("Done", onClose)
        }
    }
    LaunchedEffect(Unit) { runCatching { small.requestFocus() } }
    DisposableEffect(Unit) { onDispose { playback.clearSyncMessage() } }
}

/** Searching the server's subtitle sites for the video playing, and downloading one. */
@Composable
fun OnlineSubtitlesDialog(api: WatchipApi, playback: Playback, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    val source = playback.source
    var language by remember { mutableStateOf<String?>(null) }
    var allLanguages by remember { mutableStateOf(false) }
    var search by remember { mutableStateOf<OnlineSubtitleSearch?>(null) }
    var searchError by remember { mutableStateOf<String?>(null) }
    var searching by remember { mutableStateOf(true) }
    var downloading by remember { mutableStateOf(false) }
    var downloadError by remember { mutableStateOf<String?>(null) }
    val currentChip = remember { FocusRequester() }

    LaunchedEffect(language) {
        searching = true
        searchError = null
        try {
            search = api.searchSubtitles(playback.itemId, language, source?.file?.id)
        } catch (e: ApiException) {
            search = null
            searchError = e.message
        }
        searching = false
    }

    fun download(candidate: OnlineSubtitle) {
        if (downloading) return
        downloading = true
        downloadError = null
        scope.launch {
            try {
                val result = api.downloadSubtitle(playback.itemId, candidate, source?.file?.id, source?.sessionId)
                playback.addDownloaded(result)
                onClose()
            } catch (e: ApiException) {
                downloadError = e.message
                downloading = false
            }
        }
    }

    val data = search
    val current = language ?: data?.language
    val suggested = data?.languages.orEmpty()
    val shown = if (allLanguages) {
        SUBTITLE_LANGUAGES.sortedBy(::languageName)
    } else {
        suggested + listOfNotNull(current?.takeIf { it !in suggested })
    }
    val maxHeight = with(LocalDensity.current) { LocalWindowInfo.current.containerSize.height.toDp() } * 0.9f

    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier
                .padding(24.dp)
                .widthIn(max = 640.dp)
                .heightIn(max = maxHeight)
                .clip(RoundedCornerShape(16.dp))
                .background(Palette.Raised)
                .padding(vertical = 16.dp),
        ) {
            Text(
                "Find subtitles online",
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
            )
            LazyRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                contentPadding = PaddingValues(horizontal = 24.dp, vertical = 8.dp),
            ) {
                items(shown, key = { it }) { code ->
                    Chip(
                        languageName(code),
                        modifier = if (code == current) Modifier.focusRequester(currentChip) else Modifier,
                        selected = code == current,
                    ) {
                        allLanguages = false
                        downloadError = null
                        language = code
                    }
                }
                if (!allLanguages) {
                    item(key = "more") { Chip("More languages") { allLanguages = true } }
                }
            }
            val messages = listOfNotNull(searchError, downloadError) + data?.errors.orEmpty()
            for (message in messages) {
                Text(message, style = MutedText, modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp))
            }
            when {
                searching || downloading -> Row(
                    Modifier.padding(horizontal = 24.dp, vertical = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    CircularProgressIndicator(Modifier.size(24.dp), color = Palette.Accent, strokeWidth = 3.dp)
                    Spacer(Modifier.width(12.dp))
                    Text(if (downloading) "Downloading\u2026" else "Searching\u2026", style = MaterialTheme.typography.bodyLarge)
                }
                data != null && data.results.isEmpty() && searchError == null -> Text(
                    if (current != null) "No ${languageName(current)} subtitles found." else "No subtitles found.",
                    style = MutedText,
                    modifier = Modifier.padding(horizontal = 24.dp, vertical = 16.dp),
                )
                data != null -> LazyColumn(Modifier.weight(1f, fill = false)) {
                    items(data.candidates, key = { "${it.provider}:${it.id}" }) { candidate ->
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 8.dp, vertical = 2.dp)
                                .focusRing(RoundedCornerShape(8.dp))
                                .clip(RoundedCornerShape(8.dp))
                                .clickable { download(candidate) }
                                .padding(horizontal = 16.dp, vertical = 10.dp),
                        ) {
                            Text(candidate.release ?: "Untitled", style = MaterialTheme.typography.bodyLarge, maxLines = 2)
                            Text(candidate.details(), style = SmallLabel)
                        }
                    }
                }
            }
            // OpenSubtitles' terms ask for this wherever their subtitles are searched.
            if (data?.providers?.any { it.key == "opensubtitles" } == true) {
                Text(
                    "Subtitles provided by OpenSubtitles.com",
                    style = SmallLabel,
                    modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
                )
            }
        }
    }
    // The remote starts on the language searched, once the list has it.
    LaunchedEffect(current, allLanguages) { runCatching { currentChip.requestFocus() } }
}

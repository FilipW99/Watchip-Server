// The full-screen player.
//
// Remote / keyboard, like the web client's player:
//   OK               play / pause (and show the controls)
//   Left / Right     seek 10 s back / forward (when the controls are hidden
//                    or the progress bar is focused)
//   Up / Down        show the controls
//   Back             close a menu, hide the controls, then leave the player
//   Media keys       play, pause, stop, rewind and fast-forward (30 s),
//                    previous / next (back to the beginning / skip to the end)
//   Captions key     choose subtitles
// Touch: tap shows or hides the controls, double-tap a side seeks 10 s.
//
// Skip to the end counts the video as watched and plays the next episode,
// or leaves the player when there's none, as at the end.

package app.watchip.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ActivityInfo
import android.graphics.Color as AndroidColor
import android.view.KeyEvent as AndroidKeyEvent
import androidx.activity.compose.BackHandler
import androidx.annotation.OptIn
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableDoubleStateOf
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
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.graphics.toAndroidRectF
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.core.graphics.toRect
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.media3.common.util.UnstableApi
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import app.watchip.AppState
import app.watchip.data.Item
import app.watchip.data.Marker
import app.watchip.data.StreamInfo
import app.watchip.data.SubtitleTrack
import app.watchip.data.WatchipApi
import app.watchip.player.Cue
import app.watchip.player.Playback
import app.watchip.player.label
import app.watchip.player.languageName
import kotlinx.coroutines.delay

private const val HIDE_CONTROLS_MS = 4000L
private const val MEDIA_SKIP_SECS = 30.0
private const val SEEK_SECS = 10.0

/** The up-next card appears this many seconds before the end, or in the last 5% of short videos. */
private const val UP_NEXT_SECS = 30.0
private const val UP_NEXT_SHARE = 0.05

/** With the end credits found, the next episode starts this long after the card appears. */
private const val CREDITS_COUNTDOWN_SECS = 10.0

/** The Skip intro button goes once this little of the intro is left. */
private const val SKIP_HIDE_BEFORE_END_SECS = 1.0

/** Episodes started by autoplay in a row before asking "Still watching?". */
private const val UNATTENDED_LIMIT = 3

/** Kept across players: autoplay starts a new one for each episode. */
private object Unattended {
    var count = 0
}

private enum class Menu { Audio, Subtitles, Timing, Online }

@OptIn(UnstableApi::class)
@Composable
fun PlayerScreen(state: AppState, api: WatchipApi, navigator: Navigator, screen: Screen.Player) {
    val context = LocalContext.current
    val layout = LocalLayout.current
    val scope = rememberCoroutineScope()
    val playback = remember(screen) { Playback(context, api, state.http, scope, state.background) }
    DisposableEffect(playback) {
        playback.load(screen.itemId, screen.start)
        onDispose { playback.release() }
    }
    FullScreen(layout.tv)
    // Closing the picture-in-picture window stops the activity too.
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { playback.player.pause() }
    val pip = rememberPictureInPicture(playback)
    val inPip = pip?.active == true

    var controls by remember { mutableStateOf(true) }
    var menu by remember { mutableStateOf<Menu?>(null) }
    var touched by remember { mutableIntStateOf(0) }
    var position by remember { mutableDoubleStateOf(0.0) }
    var autoplay by remember { mutableStateOf(true) }
    var upNextCancelled by remember { mutableStateOf(false) }
    // "Watch credits": the card stays hidden until the episode ends.
    var watchingCredits by remember { mutableStateOf(false) }
    // Where the countdown at the credits started: where the card appeared,
    // which is later than the start of the credits after a jump into them.
    var countdownFrom by remember { mutableStateOf<Double?>(null) }
    var stillWatching by remember { mutableStateOf(false) }
    // A marker skipped stays hidden while the seek takes effect.
    var skipped by remember { mutableStateOf<Marker?>(null) }
    val rootFocus = remember { FocusRequester() }
    val playFocus = remember { FocusRequester() }
    val cardFocus = remember { FocusRequester() }
    val skipFocus = remember { FocusRequester() }

    LaunchedEffect(api) { autoplay = runCatching { api.preferences().autoplayNext }.getOrDefault(true) }
    LaunchedEffect(playback) {
        while (true) {
            position = playback.position()
            delay(if (playback.cues != null) 50 else 250)
        }
    }

    fun show() {
        controls = true
        touched++
        Unattended.count = 0
    }

    val duration = playback.duration()
    val next: Item? = playback.detail?.nextEpisode
    val markers = playback.source?.markers.orEmpty()
    // With the end credits found, the card appears when they start and the
    // next episode starts a few seconds after it does; otherwise in the last
    // half minute, and the next episode starts at the end.
    val credits = markers.firstOrNull { it.leadsToNext }?.takeIf { duration != null && it.startSecs < duration - 1 }
    val upNextWindow = duration?.let { minOf(UP_NEXT_SECS, it * UP_NEXT_SHARE) } ?: 0.0
    val nearEnd = duration != null &&
        (if (credits != null) position >= credits.startSecs else duration - position <= upNextWindow)
    val upNextShown = next != null && duration != null && playback.error == null && !upNextCancelled &&
        (playback.ended || (nearEnd && !watchingCredits))
    val playAt = if (credits != null && duration != null) {
        minOf(duration, maxOf(credits.startSecs, countdownFrom ?: position) + CREDITS_COUNTDOWN_SECS)
    } else {
        null
    }
    val countingDown = credits != null && autoplay && !stillWatching && !playback.ended
    val skippable = markers.firstOrNull {
        !it.leadsToNext && position >= it.startSecs && position < it.endSecs - SKIP_HIDE_BEFORE_END_SECS
    }
    val skipShown = skippable != null && skippable != skipped && playback.error == null && !inPip && menu == null &&
        !upNextShown && !stillWatching

    fun playNext(automatic: Boolean) {
        val episode = next ?: return
        if (automatic) Unattended.count++ else Unattended.count = 0
        val resume = episode.watch?.takeIf { it.inProgress }?.positionSecs ?: 0.0
        upNextCancelled = false
        watchingCredits = false
        countdownFrom = null
        stillWatching = false
        playback.load(episode.id, resume)
    }

    fun toStart() {
        playback.seekTo(0.0)
        show()
    }

    fun toEnd() {
        playback.skipToEnd()
        if (next != null) playNext(automatic = false) else navigator.back()
    }

    // Once the episode has ended (Up next waits for an answer), Play starts
    // the next one: playing the ended episode would start it over.
    fun playPause() {
        if (playback.ended && next != null) playNext(automatic = false) else playback.togglePlay()
    }

    // Seeking back out of the last seconds (or the credits) undoes Cancel.
    LaunchedEffect(nearEnd) {
        if (!nearEnd && !playback.ended) {
            upNextCancelled = false
            watchingCredits = false
            countdownFrom = null
        }
    }
    LaunchedEffect(skippable) { if (skippable == null) skipped = null }

    // The countdown at the credits: the next episode starts before this one
    // ends (at the very end, the end of the video starts it).
    val cardOnScreen = upNextShown && !controls && !inPip && menu == null
    LaunchedEffect(cardOnScreen) {
        if (cardOnScreen && credits != null && countdownFrom == null) countdownFrom = position
    }
    LaunchedEffect(cardOnScreen, countingDown, playAt != null && position >= playAt) {
        if (!cardOnScreen || !countingDown || playAt == null || position < playAt || playAt >= (duration ?: 0.0)) {
            return@LaunchedEffect
        }
        if (Unattended.count >= UNATTENDED_LIMIT - 1) {
            stillWatching = true
        } else {
            playNext(automatic = true)
        }
    }

    // The end: the next episode, the card asking, or back to where the user came from.
    LaunchedEffect(playback.ended) {
        if (!playback.ended) return@LaunchedEffect
        when {
            next == null || upNextCancelled -> navigator.back()
            !autoplay -> controls = false
            Unattended.count >= UNATTENDED_LIMIT - 1 -> {
                stillWatching = true
                controls = false
            }
            else -> playNext(automatic = true)
        }
    }

    LaunchedEffect(controls, playback.isPlaying, touched, menu) {
        if (controls && playback.isPlaying && menu == null) {
            delay(HIDE_CONTROLS_MS)
            controls = false
        }
    }
    LaunchedEffect(inPip) {
        if (inPip) {
            controls = false
            menu = null
        }
    }
    LaunchedEffect(controls, upNextShown, stillWatching, menu, skipShown) {
        runCatching {
            when {
                // Menus and the timing panel focus their own first button.
                menu != null || inPip -> Unit
                controls -> playFocus.requestFocus()
                upNextShown || stillWatching -> cardFocus.requestFocus()
                skipShown -> skipFocus.requestFocus()
                else -> rootFocus.requestFocus()
            }
        }
    }

    BackHandler {
        when {
            menu != null -> menu = null
            upNextShown && !playback.ended && credits != null -> watchingCredits = true
            upNextShown && !playback.ended -> upNextCancelled = true
            controls && layout.tv -> controls = false
            else -> navigator.back()
        }
    }

    fun onKey(event: KeyEvent): Boolean {
        if (event.type != KeyEventType.KeyDown) return false
        val player = playback.player
        when (event.nativeKeyEvent.keyCode) {
            AndroidKeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> playPause().also { show() }
            AndroidKeyEvent.KEYCODE_MEDIA_PLAY -> (if (playback.ended) playPause() else player.play()).also { show() }
            AndroidKeyEvent.KEYCODE_MEDIA_PAUSE -> player.pause().also { show() }
            AndroidKeyEvent.KEYCODE_MEDIA_STOP -> navigator.back()
            AndroidKeyEvent.KEYCODE_MEDIA_FAST_FORWARD -> playback.seekBy(MEDIA_SKIP_SECS).also { show() }
            AndroidKeyEvent.KEYCODE_MEDIA_REWIND -> playback.seekBy(-MEDIA_SKIP_SECS).also { show() }
            AndroidKeyEvent.KEYCODE_MEDIA_PREVIOUS -> toStart()
            AndroidKeyEvent.KEYCODE_MEDIA_NEXT -> toEnd()
            AndroidKeyEvent.KEYCODE_CAPTIONS -> menu = Menu.Subtitles
            else -> {
                Unattended.count = 0
                if (menu != null || controls) {
                    touched++
                    return false
                }
                // The up-next card has the remote while the controls are hidden.
                if ((upNextShown || stillWatching) && event.nativeKeyEvent.keyCode != AndroidKeyEvent.KEYCODE_DPAD_UP &&
                    event.nativeKeyEvent.keyCode != AndroidKeyEvent.KEYCODE_DPAD_DOWN
                ) {
                    return false
                }
                val ok = event.nativeKeyEvent.keyCode in setOf(
                    AndroidKeyEvent.KEYCODE_DPAD_CENTER,
                    AndroidKeyEvent.KEYCODE_ENTER,
                    AndroidKeyEvent.KEYCODE_NUMPAD_ENTER,
                )
                // OK presses the Skip intro button, which has the focus.
                if (skipShown && ok) return false
                when (event.nativeKeyEvent.keyCode) {
                    AndroidKeyEvent.KEYCODE_DPAD_CENTER, AndroidKeyEvent.KEYCODE_ENTER, AndroidKeyEvent.KEYCODE_NUMPAD_ENTER,
                    AndroidKeyEvent.KEYCODE_SPACE,
                    -> playPause()
                    AndroidKeyEvent.KEYCODE_DPAD_LEFT -> playback.seekBy(-SEEK_SECS)
                    AndroidKeyEvent.KEYCODE_DPAD_RIGHT -> playback.seekBy(SEEK_SECS)
                    AndroidKeyEvent.KEYCODE_DPAD_UP, AndroidKeyEvent.KEYCODE_DPAD_DOWN -> Unit
                    else -> return false
                }
                show()
            }
        }
        return true
    }

    Box(
        Modifier
            .fillMaxSize()
            .background(Color.Black)
            .onPreviewKeyEvent(::onKey)
            .focusRequester(rootFocus)
            .focusable()
            .pointerInput(Unit) {
                detectTapGestures(
                    onTap = { if (controls) controls = false else show() },
                    onDoubleTap = { offset ->
                        playback.seekBy(if (offset.x < size.width / 2) -SEEK_SECS else SEEK_SECS)
                        show()
                    },
                )
            },
    ) {
        AndroidView(
            factory = { viewContext ->
                PlayerView(viewContext).apply {
                    useController = false
                    keepScreenOn = true
                    resizeMode = AspectRatioFrameLayout.RESIZE_MODE_FIT
                    setShutterBackgroundColor(AndroidColor.BLACK)
                    isFocusable = false
                    player = playback.player
                }
            },
            update = { view -> view.player = playback.player },
            onRelease = { view -> view.player = null },
            modifier = Modifier
                .fillMaxSize()
                .onGloballyPositioned { coordinates ->
                    pip?.videoBounds = coordinates.boundsInWindow().toAndroidRectF().toRect()
                },
        )

        val cues = playback.cues?.at(playback.cueTime(position)).orEmpty()
        SubtitleOverlay(cues, raised = controls, notice = playback.notice.takeIf { !inPip }, small = inPip)

        if (playback.buffering && playback.error == null) {
            CircularProgressIndicator(
                Modifier.align(Alignment.Center).size(if (inPip) 24.dp else 56.dp),
                color = Palette.Accent,
            )
        }

        AnimatedVisibility(controls && !inPip && playback.error == null, enter = fadeIn(), exit = fadeOut()) {
            Controls(
                playback = playback,
                position = position,
                duration = duration,
                next = next,
                playFocus = playFocus,
                onBack = { navigator.back() },
                onMenu = { menu = it },
                onPlayPause = { playPause() },
                onStart = { toStart() },
                onEnd = { toEnd() },
                onPip = pip?.let { { it.enter(playback) } },
                onTouch = { touched++ },
            )
        }

        if (playback.error == null && !controls && !inPip && menu == null && next != null && (upNextShown || stillWatching)) {
            val secondsLeft = playAt?.let { kotlin.math.ceil(it - position).toInt().coerceAtLeast(0) }
            UpNextCard(
                next = next,
                api = api,
                label = when {
                    stillWatching -> "Are you still watching?"
                    countingDown && secondsLeft != null -> "Next episode in $secondsLeft ${if (secondsLeft == 1) "second" else "seconds"}"
                    else -> "Up next"
                },
                playLabel = if (stillWatching) "Keep watching" else "Play now",
                cancelLabel = when {
                    playback.ended || stillWatching -> "Stop"
                    credits != null -> "Watch credits"
                    else -> "Cancel"
                },
                focus = cardFocus,
                onPlay = { playNext(automatic = false) },
                onCancel = {
                    when {
                        playback.ended || stillWatching -> navigator.back()
                        credits != null -> watchingCredits = true
                        else -> upNextCancelled = true
                    }
                },
                modifier = Modifier.align(Alignment.BottomEnd),
            )
        }

        if (skipShown) {
            SecondaryButton(
                if (skippable.isIntro) "Skip intro" else "Skip credits",
                {
                    skipped = skippable
                    playback.seekTo(skippable.endSecs)
                },
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(horizontal = layout.pageX, vertical = layout.pageY + if (controls) 140.dp else 24.dp)
                    .focusRequester(skipFocus),
                icon = Icons.Forward,
            )
        }

        playback.error?.let { message ->
            Column(
                Modifier.align(Alignment.Center).padding(32.dp).widthIn(max = 560.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(message, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
                if (!inPip) {
                    Spacer(Modifier.height(16.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        PrimaryButton("Try again", { playback.retry() }, modifier = Modifier.focusRequester(playFocus))
                        SecondaryButton("Back", { navigator.back() })
                    }
                }
            }
            LaunchedEffect(message, inPip) { runCatching { playFocus.requestFocus() } }
        }

        when (menu) {
            Menu.Audio -> TrackMenu(
                title = "Audio",
                options = playback.audioStreams.map { stream -> stream.index.toString() to audioLabel(stream) },
                selected = playback.audioIndex?.toString(),
                onChoose = { key ->
                    menu = null
                    playback.audioStreams.find { it.index.toString() == key }?.let(playback::chooseAudio)
                },
                onDismiss = { menu = null },
            )
            Menu.Subtitles -> {
                val none = playback.subtitles.isEmpty()
                TrackMenu(
                    title = "Subtitles",
                    options = if (none) emptyList() else listOf("none" to "Off") + playback.subtitles.map { it.id to subtitleLabel(it) },
                    selected = playback.subtitleId ?: "none",
                    onChoose = { key ->
                        menu = null
                        playback.chooseSubtitle(playback.subtitles.find { it.id == key })
                    },
                    onDismiss = { menu = null },
                    actions = listOfNotNull(
                        ("timing" to "Timing\u2026").takeIf { playback.timedTrack != null },
                        ("online" to "Search online\u2026").takeIf { playback.canSearchOnline },
                    ),
                    onAction = { key -> menu = if (key == "timing") Menu.Timing else Menu.Online },
                    note = listOfNotNull(
                        "This video has no subtitles.".takeIf { none },
                        "To find subtitles online, an admin can add a SubDL key under Settings, Subtitles."
                            .takeIf { !playback.canSearchOnline },
                    ).joinToString(" ").ifEmpty { null },
                )
            }
            Menu.Timing -> {
                if (playback.timedTrack == null) {
                    LaunchedEffect(Unit) { menu = null }
                } else {
                    SubtitleTimingPanel(playback, onClose = { menu = null }, modifier = Modifier.align(Alignment.TopCenter))
                }
            }
            Menu.Online -> OnlineSubtitlesDialog(api, playback, onClose = { menu = null })
            null -> Unit
        }
    }
}

@Composable
private fun Controls(
    playback: Playback,
    position: Double,
    duration: Double?,
    next: Item?,
    playFocus: FocusRequester,
    onBack: () -> Unit,
    onMenu: (Menu) -> Unit,
    onPlayPause: () -> Unit,
    onStart: () -> Unit,
    onEnd: () -> Unit,
    /** Null where the device has no picture in picture. */
    onPip: (() -> Unit)?,
    onTouch: () -> Unit,
) {
    val layout = LocalLayout.current
    val item = playback.detail?.item
    Box(Modifier.fillMaxSize()) {
        // Shade the top and bottom so the controls stay readable.
        Box(
            Modifier.fillMaxWidth().height(140.dp).align(Alignment.TopCenter)
                .background(Brush.verticalGradient(listOf(Color.Black.copy(alpha = 0.7f), Color.Transparent))),
        )
        Box(
            Modifier.fillMaxWidth().height(200.dp).align(Alignment.BottomCenter)
                .background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.8f)))),
        )
        Row(
            Modifier.align(Alignment.TopStart).padding(horizontal = layout.pageX - 8.dp, vertical = layout.pageY),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            RoundIconButton(Icons.Back, "Back", onBack)
            Spacer(Modifier.width(12.dp))
            Column {
                if (item != null) {
                    if (item.kind == "episode") {
                        Text(item.showTitle ?: "", style = MaterialTheme.typography.titleMedium)
                        Text(listOfNotNull(episodeCode(item), item.title).joinToString(" · "), style = MutedText)
                    } else {
                        Text(item.title, style = MaterialTheme.typography.titleMedium)
                    }
                }
            }
        }
        Column(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(horizontal = layout.pageX, vertical = layout.pageY),
        ) {
            SeekBar(position, duration, onSeek = { playback.seekTo(it); onTouch() })
            Spacer(Modifier.height(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "${formatTime(position)} / ${duration?.let(::formatTime) ?: "–"}",
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.weight(1f),
                )
                RoundIconButton(Icons.Previous, "Back to the beginning", onStart)
                Spacer(Modifier.width(8.dp))
                RoundIconButton(Icons.Rewind, "Back 10 seconds", { playback.seekBy(-SEEK_SECS); onTouch() })
                Spacer(Modifier.width(8.dp))
                RoundIconButton(
                    if (playback.isPlaying) Icons.Pause else Icons.Play,
                    if (playback.isPlaying) "Pause" else "Play",
                    { onPlayPause(); onTouch() },
                    modifier = Modifier.focusRequester(playFocus),
                    size = 56.dp,
                )
                Spacer(Modifier.width(8.dp))
                RoundIconButton(Icons.Forward, "Forward 10 seconds", { playback.seekBy(SEEK_SECS); onTouch() })
                Spacer(Modifier.width(8.dp))
                RoundIconButton(Icons.Next, if (next != null) "Next episode" else "Skip to the end", onEnd)
                Row(Modifier.weight(1f), horizontalArrangement = Arrangement.End) {
                    if (playback.audioStreams.size > 1) RoundIconButton(Icons.Audio, "Audio", { onMenu(Menu.Audio) })
                    RoundIconButton(Icons.Subtitles, "Subtitles", { onMenu(Menu.Subtitles) })
                    if (onPip != null) RoundIconButton(Icons.PictureInPicture, "Picture in picture", onPip)
                }
            }
        }
    }
}

/** The progress bar: drag or tap on a touchscreen; Left and Right when focused with a remote. */
@Composable
private fun SeekBar(position: Double, duration: Double?, onSeek: (Double) -> Unit) {
    var focused by remember { mutableStateOf(false) }
    var dragging by remember { mutableStateOf<Double?>(null) }
    val total = duration ?: 0.0
    val shown = dragging ?: position
    val fraction = if (total > 0) (shown / total).toFloat().coerceIn(0f, 1f) else 0f
    BoxWithConstraints(
        Modifier
            .fillMaxWidth()
            .height(28.dp)
            .onFocusChanged { focused = it.isFocused }
            .onKeyEvent { event ->
                if (event.type != KeyEventType.KeyDown || total <= 0) return@onKeyEvent false
                when (event.nativeKeyEvent.keyCode) {
                    AndroidKeyEvent.KEYCODE_DPAD_LEFT -> onSeek(position - SEEK_SECS).let { true }
                    AndroidKeyEvent.KEYCODE_DPAD_RIGHT -> onSeek(position + SEEK_SECS).let { true }
                    else -> false
                }
            }
            .focusable()
            .pointerInput(total) {
                detectTapGestures { offset -> if (total > 0) onSeek(total * offset.x / size.width) }
            }
            .pointerInput(total) {
                detectHorizontalDragGestures(
                    onDragStart = { offset -> if (total > 0) dragging = total * offset.x / size.width },
                    onDragEnd = {
                        dragging?.let(onSeek)
                        dragging = null
                    },
                    onDragCancel = { dragging = null },
                ) { change, _ ->
                    if (total > 0) dragging = (total * change.position.x / size.width).coerceIn(0.0, total)
                }
            },
        contentAlignment = Alignment.CenterStart,
    ) {
        val height = if (focused || dragging != null) 8.dp else 4.dp
        Box(Modifier.fillMaxWidth().height(height).clip(RoundedCornerShape(50)).background(Color.White.copy(alpha = 0.3f)))
        Box(Modifier.fillMaxWidth(fraction).height(height).clip(RoundedCornerShape(50)).background(Palette.Accent))
        val knob = if (focused || dragging != null) 18.dp else 12.dp
        Box(
            Modifier
                .padding(start = (maxWidth - knob) * fraction)
                .size(knob)
                .clip(RoundedCornerShape(50))
                .background(if (focused) Color.White else Palette.Accent),
        )
    }
}

/** Text subtitles, drawn over the video in white with a dark outline. */
@Composable
private fun SubtitleOverlay(cues: List<Cue>, raised: Boolean, notice: String?, small: Boolean) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // The picture-in-picture window is only a couple of hundred dp tall.
        val size = (maxHeight.value * 0.048f).coerceIn(if (small) 9f else 16f, 40f).sp
        Column(
            Modifier
                .align(Alignment.BottomCenter)
                .padding(bottom = if (raised) 150.dp else maxHeight * 0.07f)
                .padding(horizontal = maxWidth * 0.08f),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (notice != null) {
                Text(
                    notice,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(Color.Black.copy(alpha = 0.7f)).padding(horizontal = 12.dp, vertical = 6.dp),
                )
                Spacer(Modifier.height(8.dp))
            }
            for (cue in cues) {
                for (line in cue.lines) {
                    val text = buildAnnotatedString {
                        for (run in line.runs) {
                            withStyle(
                                SpanStyle(
                                    fontStyle = if (run.italic) FontStyle.Italic else FontStyle.Normal,
                                    fontWeight = if (run.bold) FontWeight.Bold else FontWeight.Medium,
                                ),
                            ) { append(run.text) }
                        }
                    }
                    Box {
                        val style = TextStyle(fontSize = size, textAlign = TextAlign.Center, lineHeight = size * 1.2f)
                        Text(text, style = style.copy(color = Color.Black, drawStyle = Stroke(width = size.value * 0.35f)))
                        Text(text, style = style.copy(color = Color.White))
                    }
                }
            }
        }
    }
}

@Composable
private fun UpNextCard(
    next: Item,
    api: WatchipApi,
    label: String,
    playLabel: String,
    cancelLabel: String,
    focus: FocusRequester,
    onPlay: () -> Unit,
    onCancel: () -> Unit,
    modifier: Modifier,
) {
    val layout = LocalLayout.current
    Column(
        modifier
            .padding(horizontal = layout.pageX, vertical = layout.pageY + 24.dp)
            .width(320.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(Palette.Raised.copy(alpha = 0.95f))
            .padding(16.dp),
    ) {
        Text(label, style = MaterialTheme.typography.titleSmall, color = Palette.Accent)
        Spacer(Modifier.height(8.dp))
        WideCard(next, api, onPlay, width = null)
        Spacer(Modifier.height(12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PrimaryButton(playLabel, onPlay, modifier = Modifier.focusRequester(focus))
            SecondaryButton(cancelLabel, onCancel)
        }
    }
}

@Composable
private fun TrackMenu(
    title: String,
    options: List<Pair<String, String>>,
    selected: String?,
    onChoose: (String) -> Unit,
    onDismiss: () -> Unit,
    /** Rows after the tracks that open something, such as "Timing…". */
    actions: List<Pair<String, String>> = emptyList(),
    onAction: (String) -> Unit = {},
    note: String? = null,
) {
    val first = remember { FocusRequester() }
    // The remote starts on the chosen track, or the first action when there are none.
    val focusAction = options.none { it.first == selected }
    Dialog(onDismissRequest = onDismiss) {
        Column(
            Modifier
                .widthIn(max = 520.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(Palette.Raised)
                .padding(vertical = 16.dp),
        ) {
            Text(title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp))
            LazyColumn {
                items(options, key = { it.first }) { (key, label) ->
                    val isSelected = key == selected
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 8.dp, vertical = 2.dp)
                            .then(if (isSelected) Modifier.focusRequester(first) else Modifier)
                            .focusRing(RoundedCornerShape(8.dp))
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { onChoose(key) }
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.size(24.dp)) {
                            if (isSelected) Icon(Icons.Check, contentDescription = "Selected", tint = Palette.Accent)
                        }
                        Spacer(Modifier.width(12.dp))
                        Text(label, style = MaterialTheme.typography.bodyLarge)
                    }
                }
                items(actions, key = { "action:" + it.first }) { (key, label) ->
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 8.dp, vertical = 2.dp)
                            .then(if (focusAction && key == actions.first().first) Modifier.focusRequester(first) else Modifier)
                            .focusRing(RoundedCornerShape(8.dp))
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { onAction(key) }
                            .padding(start = 52.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
                    ) {
                        Text(label, style = MaterialTheme.typography.bodyLarge, color = Palette.Accent)
                    }
                }
            }
            if (note != null) {
                Text(note, style = MutedText, modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp))
            }
        }
    }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
}

private fun audioLabel(stream: StreamInfo): String {
    val name = stream.title?.takeIf { it.isNotBlank() } ?: stream.language?.let(::languageName) ?: "Track ${stream.index}"
    val details = listOfNotNull(stream.codec?.uppercase(), stream.channels?.let(::channelLayout)).joinToString(" ")
    return if (details.isEmpty()) name else "$name · $details"
}

private fun subtitleLabel(track: SubtitleTrack): String =
    if (track.isText) track.label() else "${track.label()} (the server adds it to the picture)"

/** Full screen while playing: no system bars, and landscape on phones. */
@Composable
private fun FullScreen(tv: Boolean) {
    val activity = LocalContext.current.findActivity() ?: return
    DisposableEffect(activity) {
        val window = activity.window
        val insets = WindowCompat.getInsetsController(window, window.decorView)
        insets.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        insets.hide(WindowInsetsCompat.Type.systemBars())
        val orientation = activity.requestedOrientation
        if (!tv) activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        onDispose {
            insets.show(WindowInsetsCompat.Type.systemBars())
            activity.requestedOrientation = orientation
        }
    }
}

internal tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

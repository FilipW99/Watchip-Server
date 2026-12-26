package app.watchip.player

import android.content.Context
import androidx.annotation.OptIn
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.session.MediaSession
import app.watchip.data.ApiException
import app.watchip.data.ItemDetail
import app.watchip.data.PlayRequest
import app.watchip.data.PlayResponse
import app.watchip.data.StreamInfo
import app.watchip.data.SubtitleDownload
import app.watchip.data.SubtitleSyncRequest
import app.watchip.data.SubtitleTiming
import app.watchip.data.SubtitleTimingUpdate
import app.watchip.data.SubtitleTrack
import app.watchip.data.WatchipApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import okhttp3.HttpUrl
import okhttp3.OkHttpClient

/**
 * One item playing: the server session, ExoPlayer, the subtitles the app
 * draws, and progress reports. Mirrors what the web client's player does
 * (web/src/pages/Player.tsx), with ExoPlayer instead of a video element.
 *
 * The server decides how the file reaches the device: the file itself
 * (direct play, which ExoPlayer seeks in with range requests) or HLS with
 * the video copied or converted. Text subtitles are always drawn by the
 * app; image ones (PGS, DVD) are burned into the video by the server.
 */
@OptIn(UnstableApi::class)
class Playback(
    private val context: Context,
    private val api: WatchipApi,
    http: OkHttpClient,
    /** The player page's scope. */
    private val scope: CoroutineScope,
    /** Outlives the page, for the last report and stopping the session. */
    private val background: CoroutineScope,
) : Player.Listener {
    val player: ExoPlayer = ExoPlayer.Builder(context)
        .setMediaSourceFactory(DefaultMediaSourceFactory(OkHttpDataSource.Factory(http)))
        .setAudioAttributes(
            AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build(),
            true,
        )
        .setHandleAudioBecomingNoisy(true)
        .setSeekBackIncrementMs(SEEK_MS)
        .setSeekForwardIncrementMs(SEEK_MS)
        .build()
        .also { player ->
            // Subtitles are drawn by the app from the server's list, not by ExoPlayer.
            player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
                .build()
        }

    /**
     * Lets the system control playback: the play and pause buttons of the
     * picture-in-picture window, headphones, Bluetooth and Google Assistant.
     */
    private val session: MediaSession = MediaSession.Builder(context, player)
        .setId("watchip-${sessionCount++}")
        .build()

    var itemId: Long = 0
        private set
    var detail by mutableStateOf<ItemDetail?>(null)
        private set
    var source by mutableStateOf<PlayResponse?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var isPlaying by mutableStateOf(false)
        private set
    var buffering by mutableStateOf(true)
        private set
    var ended by mutableStateOf(false)
        private set

    /** The ffprobe index of the audio track playing. */
    var audioIndex by mutableStateOf<Int?>(null)
        private set

    /** The subtitle track shown: drawn by the app (text) or burned in (image). */
    var subtitleId by mutableStateOf<String?>(null)
        private set
    var cues by mutableStateOf<CueIndex?>(null)
        private set
    var notice by mutableStateOf<String?>(null)
        private set

    /** How each text track's cues are moved to match the video. */
    val timings = mutableStateMapOf<String, SubtitleTiming>()

    /** Syncing the shown track to the speech, on request. */
    var syncing by mutableStateOf(false)
        private set
    /** What the last sync found, or why it failed. */
    var syncMessage by mutableStateOf<String?>(null)
        private set

    /** Width / height of the picture, once known. */
    var aspectRatio by mutableStateOf<Float?>(null)
        private set

    private var triedTranscode = false
    private var audioAligned = false
    private var sessionJob: Job? = null
    private var subtitleJob: Job? = null
    private var noticeJob: Job? = null
    private var timingSaveJob: Job? = null
    private var lastReported = -1.0
    /** Set by [skipToEnd]: the progress saved from then on is the end, wherever the player is. */
    private var skippedToEnd = false
    private val autoSynced = mutableSetOf<String>()

    init {
        player.addListener(this)
        scope.launch {
            while (true) {
                delay(PROGRESS_EVERY_MS)
                if (player.isPlaying) report()
            }
        }
    }

    /** Starts [id] at [start] seconds, or where the user left off when null. */
    fun load(id: Long, start: Double?) {
        itemId = id
        detail = null
        ended = false
        skippedToEnd = false
        triedTranscode = false
        timings.clear()
        autoSynced.clear()
        lastReported = -1.0
        scope.launch { detail = runCatching { api.item(id) }.getOrNull() }
        startSession(start, audio = null, subtitle = null)
    }

    fun position(): Double = player.currentPosition.coerceAtLeast(0) / 1000.0

    fun duration(): Double? =
        source?.durationSecs ?: player.duration.takeIf { it != C.TIME_UNSET && it > 0 }?.let { it / 1000.0 }

    fun seekTo(seconds: Double) {
        val max = duration() ?: Double.MAX_VALUE
        player.seekTo((seconds.coerceIn(0.0, max) * 1000).toLong())
    }

    fun seekBy(seconds: Double) = seekTo(position() + seconds)

    /** "Skip to the end": stops here and saves the video as watched to its end. */
    fun skipToEnd() {
        skippedToEnd = true
        report(force = true)
        player.pause()
    }

    fun togglePlay() {
        if (player.playbackState == Player.STATE_ENDED) {
            seekTo(0.0)
            player.play()
        } else if (player.isPlaying) {
            player.pause()
        } else {
            player.play()
        }
    }

    private fun startSession(at: Double?, audio: Int?, subtitle: String?) {
        sessionJob?.cancel()
        sessionJob = scope.launch {
            error = null
            buffering = true
            val previous = source
            val response = try {
                api.play(
                    itemId,
                    PlayRequest(
                        capabilities = DeviceCapabilities.get(context),
                        audioStream = audio,
                        subtitle = subtitle,
                        forceTranscode = triedTranscode,
                    ),
                )
            } catch (e: ApiException) {
                error = e.message
                buffering = false
                return@launch
            }
            previous?.let { stopSession(it.sessionId) }
            source = response
            audioIndex = response.selectedAudio
            audioAligned = false
            response.subtitles.forEach { track -> track.timing?.let { keepTiming(track.id, it) } }
            val startAt = at ?: response.resumeSecs ?: 0.0
            val media = MediaItem.Builder()
                .setUri(api.url(response.url).toString())
                .apply { if (response.isHls) setMimeType(MimeTypes.APPLICATION_M3U8) }
                .build()
            player.setMediaItem(media, (startAt * 1000).toLong())
            player.prepare()
            player.playWhenReady = true
            showSubtitle(response.subtitle)
        }
    }

    /** Starts a new server session where the video is now, keeping the other choices. */
    private fun restart(audio: Int? = audioIndex, subtitle: String? = subtitleId ?: "none") {
        startSession(position(), audio, subtitle)
    }

    // ----- audio -----

    val audioStreams: List<StreamInfo> get() = source?.audioStreams ?: emptyList()

    /** ExoPlayer's audio tracks, when they line up with the server's list (direct play). */
    private fun audioGroups(): List<Tracks.Group>? {
        val current = source ?: return null
        if (current.isHls) return null
        val groups = player.currentTracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }
        return groups.takeIf { it.size == current.audioStreams.size }
    }

    fun chooseAudio(stream: StreamInfo) {
        val ordinal = audioStreams.indexOfFirst { it.index == stream.index }
        val group = audioGroups()?.getOrNull(ordinal)
        if (group != null && group.isSupported) {
            // A file played directly: ExoPlayer switches tracks itself.
            selectAudioGroup(group)
            audioIndex = stream.index
        } else {
            // HLS has one audio track, and the device may not decode this one: the server converts it.
            restart(audio = stream.index)
        }
    }

    private fun selectAudioGroup(group: Tracks.Group) {
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .setOverrideForType(TrackSelectionOverride(group.mediaTrackGroup, 0))
            .build()
    }

    // ----- subtitles -----

    val subtitles: List<SubtitleTrack> get() = source?.subtitles ?: emptyList()

    fun chooseSubtitle(track: SubtitleTrack?) {
        // Remembered for the user: forced subtitles show anyway, so picking one means off.
        val preference = if (track == null || track.forced) null else track.language ?: "und"
        background.launch { runCatching { api.setSubtitleLanguage(preference) } }
        val current = subtitles.find { it.id == subtitleId }
        if (current?.isText == false || track?.isText == false) {
            // Burned-in subtitles need a new transcode.
            restart(subtitle = track?.id ?: "none")
        } else {
            showSubtitle(track?.id)
        }
    }

    private fun showSubtitle(id: String?) {
        subtitleJob?.cancel()
        cues = null
        subtitleId = id
        val track = subtitles.find { it.id == id } ?: return
        val url = track.url
        if (!track.isText || url == null) return
        val at = position()
        subtitleJob = scope.launch {
            loadCues(api.url(vttPath(url)), at)
        }
        autoSync(track)
    }

    /** Embedded tracks of large files are read a while; the cues found so far show meanwhile. */
    private suspend fun loadCues(url: HttpUrl, at: Double) {
        val target = url.newBuilder().addQueryParameter("at", at.toLong().coerceAtLeast(0).toString()).build()
        var polls = 0
        var failures = 0
        val loadingNotice = scope.launch {
            delay(1500)
            if (cues == null) notice = "Loading subtitles…"
        }
        try {
            while (true) {
                val (text, partial) = try {
                    api.subtitleText(target)
                } catch (e: ApiException) {
                    if (++failures < 3) {
                        delay(2000L * failures)
                        continue
                    }
                    showNotice("Subtitles couldn't be loaded")
                    return
                }
                failures = 0
                val index = CueIndex(WebVtt.parse(text))
                if (index.size > 0 || !partial) {
                    loadingNotice.cancel()
                    if (notice == "Loading subtitles…") notice = null
                }
                cues = index
                if (!partial) return
                delay(PARTIAL_POLL_MS[minOf(polls++, PARTIAL_POLL_MS.lastIndex)])
            }
        } finally {
            loadingNotice.cancel()
        }
    }

    /** A subtitle file shown the first time is synced to the speech by the server. */
    private fun autoSync(track: SubtitleTrack) {
        val session = source ?: return
        if (!track.isText || !track.external || timings.containsKey(track.id) || !autoSynced.add(track.id)) return
        scope.launch {
            val result = runCatching {
                api.syncSubtitles(itemId, SubtitleSyncRequest(session.sessionId, track.id, automatic = true, audioStream = audioIndex))
            }.getOrNull() ?: return@launch
            val timing = result.timing ?: return@launch
            // A change made meanwhile wins.
            keepTiming(track.id, timing)
            if (subtitleId != track.id) return@launch
            when {
                result.result == "synced" -> showNotice("Subtitles synced to the speech")
                result.result == "unsure" && !track.forced ->
                    showNotice("These subtitles don't match the speech. They may be for another episode or version.", 8000)
            }
        }
    }

    private fun showNotice(text: String, ms: Long = 4000) {
        noticeJob?.cancel()
        notice = text
        noticeJob = scope.launch {
            delay(ms)
            notice = null
        }
    }

    private fun keepTiming(id: String, timing: SubtitleTiming) {
        if (!timings.containsKey(id)) timings[id] = timing
    }

    // ----- timing set by hand, and syncing on request -----

    /** The shown track, when it is one the app draws (only those can be moved). */
    val timedTrack: SubtitleTrack? get() = subtitles.find { it.id == subtitleId }?.takeIf { it.isText }

    /** Moves the shown subtitles [delta] seconds later (negative: earlier). */
    fun shiftSubtitles(delta: Double) {
        val id = timedTrack?.id ?: return
        val current = timings[id] ?: SubtitleTiming()
        val offset = Math.round((current.offset + delta) * 1000) / 1000.0
        syncMessage = null
        setTiming(id, current.copy(offset = offset, manual = true))
    }

    /** Back to the times in the subtitle file. */
    fun resetSubtitleTiming() {
        val id = timedTrack?.id ?: return
        syncMessage = null
        setTiming(id, SubtitleTiming(offset = 0.0, speed = 1.0, manual = true, sync = timings[id]?.sync))
    }

    private fun setTiming(id: String, timing: SubtitleTiming) {
        timings[id] = timing
        val sessionId = source?.sessionId ?: return
        val item = itemId
        // Saved for everyone once the presses stop, even if the player closes meanwhile.
        timingSaveJob?.cancel()
        timingSaveJob = background.launch {
            delay(TIMING_SAVE_MS)
            runCatching { api.setSubtitleTiming(item, SubtitleTimingUpdate(sessionId, id, timing.offset, timing.speed)) }
        }
    }

    /** Has the server find where people speak and move the shown subtitles to match. */
    fun syncSubtitles() {
        if (syncing) return
        val track = timedTrack ?: return
        val session = source ?: return
        timingSaveJob?.cancel()
        syncing = true
        syncMessage = "Listening to the audio. This can take a minute."
        scope.launch {
            val result = try {
                api.syncSubtitles(itemId, SubtitleSyncRequest(session.sessionId, track.id, automatic = false, audioStream = audioIndex))
            } catch (e: ApiException) {
                syncing = false
                syncMessage = e.message
                return@launch
            }
            result.timing?.let { timings[track.id] = it }
            syncing = false
            syncMessage = when (result.result) {
                "synced" -> "Synced to the speech: ${describeTiming(result.timing).lowercase()}."
                "in_sync" -> "These subtitles already match the speech."
                else -> "These subtitles don't clearly match the speech, so the timing wasn't changed. " +
                    "They may be for another version of the video."
            }
        }
    }

    fun clearSyncMessage() {
        if (!syncing) syncMessage = null
    }

    // ----- subtitles found online -----

    /** Whether the server can search subtitle sites. */
    val canSearchOnline: Boolean get() = source?.onlineSubtitles == true

    /** A downloaded subtitle joins the list and is shown straight away. */
    fun addDownloaded(result: SubtitleDownload) {
        val tracks = result.subtitles ?: return
        val id = result.trackId ?: return
        source = source?.copy(subtitles = tracks)
        // A new download replaces an earlier one with the same name.
        timings.remove(id)
        autoSynced.remove(id)
        tracks.forEach { track -> track.timing?.takeIf { track.id != id }?.let { keepTiming(track.id, it) } }
        tracks.find { it.id == id }?.let(::chooseSubtitle)
    }

    /** Where to look up cues at video time [at], with the shown track's timing. */
    fun cueTime(at: Double): Double = subtitleId?.let { timings[it] }.cueTime(at)

    // ----- progress -----

    fun report(force: Boolean = false) {
        if (source == null) return
        val duration = duration()
        val at = if (skippedToEnd && duration != null) duration else position()
        if (!force && kotlin.math.abs(at - lastReported) < 1) return
        if (at <= 0 && !ended) return
        lastReported = at
        val id = itemId
        background.launch { runCatching { api.progress(id, at, duration) } }
    }

    private fun stopSession(sessionId: String) {
        background.launch { runCatching { api.stopPlayback(sessionId) } }
    }

    /** Leaving the player: saves where the user is and ends the server session. */
    fun release() {
        report(force = true)
        source?.let { stopSession(it.sessionId) }
        player.removeListener(this)
        session.release()
        player.release()
    }

    // ----- ExoPlayer events -----

    override fun onIsPlayingChanged(playing: Boolean) {
        isPlaying = playing
        if (!playing) report(force = true)
    }

    override fun onPlaybackStateChanged(state: Int) {
        buffering = state == Player.STATE_BUFFERING || state == Player.STATE_IDLE
        if (state == Player.STATE_ENDED) {
            ended = true
            // The whole way through: the server marks it watched.
            duration()?.let { total ->
                lastReported = total
                val id = itemId
                background.launch { runCatching { api.progress(id, total, total) } }
            }
        } else if (state == Player.STATE_READY) {
            ended = false
        }
    }

    override fun onTracksChanged(tracks: Tracks) {
        val current = source ?: return
        // A video track the device can't decode (10-bit H.264, a codec its
        // decoders lack): ask the server to convert it instead.
        val video = tracks.groups.filter { it.type == C.TRACK_TYPE_VIDEO }
        if (video.isNotEmpty() && video.none { it.isSupported } && !triedTranscode) {
            fallBackToTranscode()
            return
        }
        // Play the audio track the server chose; ExoPlayer would pick by the device's language.
        if (!audioAligned && !current.isHls) {
            audioAligned = true
            val ordinal = current.audioStreams.indexOfFirst { it.index == current.selectedAudio }
            val group = audioGroups()?.getOrNull(ordinal)
            if (group != null && !group.isSelected) {
                if (group.isSupported) selectAudioGroup(group) else restart(audio = current.selectedAudio)
            }
        }
    }

    override fun onVideoSizeChanged(videoSize: VideoSize) {
        if (videoSize.width > 0 && videoSize.height > 0) {
            aspectRatio = videoSize.width * videoSize.pixelWidthHeightRatio / videoSize.height
        }
    }

    override fun onPlayerError(error: PlaybackException) {
        val current = source
        if (current != null && !triedTranscode && (!current.isHls || current.copyVideo || current.copyAudio)) {
            // Direct play or a copied stream failed on this device: convert everything.
            fallBackToTranscode()
            return
        }
        buffering = false
        this.error = "This video couldn't be played (${error.errorCodeName})."
    }

    private fun fallBackToTranscode() {
        triedTranscode = true
        restart()
    }

    /** Tries again after an error, from where it stopped. */
    fun retry() {
        restart()
    }

    companion object {
        const val SEEK_MS = 10_000L
        private const val PROGRESS_EVERY_MS = 10_000L
        private const val TIMING_SAVE_MS = 800L
        /** Media session ids must differ while an old player is still being released. */
        private var sessionCount = 0
        private val PARTIAL_POLL_MS = longArrayOf(1000, 2000, 3000, 5000)

        /** The WebVTT version of a text track (ASS tracks are offered as .ass). */
        fun vttPath(url: String): String {
            val query = url.substringAfter('?', "")
            val path = url.substringBefore('?')
            val dot = path.lastIndexOf('.')
            val slash = path.lastIndexOf('/')
            val vtt = if (dot > slash) path.substring(0, dot) + ".vtt" else "$path.vtt"
            return if (query.isEmpty()) vtt else "$vtt?$query"
        }
    }
}

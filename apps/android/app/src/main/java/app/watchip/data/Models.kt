// The Watchip API's JSON, as the server sends it (see web/src/api.ts for the
// web client's copy). Unknown fields are ignored, so newer servers that add
// fields keep working.

package app.watchip.data

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

val ApiJson = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    coerceInputValues = true
}

/** `GET /api/server`. Servers 0.3.0 and older leave out product, id and api_version. */
@Serializable
data class ServerInfo(
    val product: String? = null,
    val id: String? = null,
    val name: String = "Watchip",
    val version: String? = null,
    @SerialName("api_version") val apiVersion: Int? = null,
    @SerialName("setup_required") val setupRequired: Boolean? = null,
)

@Serializable
data class User(
    val id: Long,
    val username: String,
    @SerialName("is_admin") val isAdmin: Boolean = false,
)

@Serializable
data class LoginRequest(
    val username: String,
    val password: String,
    @SerialName("device_name") val deviceName: String,
)

@Serializable
data class LoginResponse(val token: String, val user: User)

@Serializable
data class CodeRequest(@SerialName("device_name") val deviceName: String)

@Serializable
data class CodeResponse(
    val code: String,
    val secret: String,
    @SerialName("expires_in") val expiresIn: Int = 600,
    val interval: Int = 2,
)

@Serializable
data class CodePoll(val secret: String)

@Serializable
data class CodePollResponse(
    val status: String,
    val token: String? = null,
    val user: User? = null,
)

@Serializable
data class CodeApprove(val code: String)

@Serializable
data class CodeApproved(@SerialName("device_name") val deviceName: String? = null)

@Serializable
data class WatchState(
    @SerialName("position_secs") val positionSecs: Double = 0.0,
    @SerialName("duration_secs") val durationSecs: Double? = null,
    val watched: Boolean = false,
    @SerialName("play_count") val playCount: Int = 0,
    @SerialName("last_watched_at") val lastWatchedAt: Long = 0,
) {
    /** Started but not finished. */
    val inProgress: Boolean get() = !watched && positionSecs > 0
}

@Serializable
data class EpisodeCounts(val total: Int = 0, val watched: Int = 0)

@Serializable
data class Item(
    val id: Long,
    @SerialName("library_id") val libraryId: Long = 0,
    /** movie, show, season or episode. */
    val kind: String,
    @SerialName("parent_id") val parentId: Long? = null,
    val title: String = "",
    @SerialName("original_title") val originalTitle: String? = null,
    val year: Int? = null,
    @SerialName("season_number") val seasonNumber: Int? = null,
    @SerialName("episode_number") val episodeNumber: Int? = null,
    val overview: String? = null,
    val tagline: String? = null,
    val genres: List<String> = emptyList(),
    val rating: Double? = null,
    @SerialName("runtime_minutes") val runtimeMinutes: Int? = null,
    @SerialName("release_date") val releaseDate: String? = null,
    @SerialName("poster_path") val posterPath: String? = null,
    @SerialName("backdrop_path") val backdropPath: String? = null,
    @SerialName("still_path") val stillPath: String? = null,
    val watch: WatchState? = null,
    @SerialName("show_id") val showId: Long? = null,
    @SerialName("show_title") val showTitle: String? = null,
    val episodes: EpisodeCounts? = null,
) {
    val playable: Boolean get() = kind == "movie" || kind == "episode"
}

@Serializable
data class StreamInfo(
    val index: Int,
    val kind: String,
    val codec: String? = null,
    val profile: String? = null,
    val language: String? = null,
    val title: String? = null,
    val default: Boolean = false,
    val forced: Boolean = false,
    val channels: Int? = null,
    val width: Int? = null,
    val height: Int? = null,
)

@Serializable
data class MediaFile(
    val id: Long,
    @SerialName("file_name") val fileName: String = "",
    val size: Long = 0,
    val container: String? = null,
    @SerialName("duration_secs") val durationSecs: Double? = null,
    @SerialName("video_codec") val videoCodec: String? = null,
    val width: Int? = null,
    val height: Int? = null,
    @SerialName("audio_codec") val audioCodec: String? = null,
    @SerialName("audio_channels") val audioChannels: Int? = null,
    val streams: List<StreamInfo> = emptyList(),
)

/** What `GET /api/items/{id}` adds to the item's own fields. */
@Serializable
data class ItemExtras(
    val files: List<MediaFile> = emptyList(),
    val children: List<Item> = emptyList(),
    @SerialName("on_deck") val onDeck: Item? = null,
    @SerialName("next_episode") val nextEpisode: Item? = null,
)

data class ItemDetail(val item: Item, val extras: ItemExtras) {
    val files get() = extras.files
    val children get() = extras.children
    val onDeck get() = extras.onDeck
    val nextEpisode get() = extras.nextEpisode
}

@Serializable
data class Library(
    val id: Long,
    val name: String,
    /** movies or shows. */
    val kind: String,
)

@Serializable
data class LibraryRow(
    val library: Library,
    @SerialName("recently_added") val recentlyAdded: List<Item> = emptyList(),
)

@Serializable
data class Home(
    @SerialName("continue_watching") val continueWatching: List<Item> = emptyList(),
    val libraries: List<LibraryRow> = emptyList(),
)

@Serializable
data class ItemsPage(val items: List<Item>, val total: Int, val offset: Int)

/** What this device plays without the server converting it. Codec names are ffprobe's. */
@Serializable
data class Capabilities(
    val containers: List<String>,
    @SerialName("video_codecs") val videoCodecs: List<String>,
    @SerialName("audio_codecs") val audioCodecs: List<String>,
    @SerialName("h264_10bit") val h264TenBit: Boolean = false,
    @SerialName("max_width") val maxWidth: Int? = null,
    @SerialName("max_height") val maxHeight: Int? = null,
    @SerialName("hls_video_codecs") val hlsVideoCodecs: List<String>,
    @SerialName("hls_audio_codecs") val hlsAudioCodecs: List<String>,
)

@Serializable
data class PlayRequest(
    val capabilities: Capabilities,
    @SerialName("file_id") val fileId: Long? = null,
    @SerialName("audio_stream") val audioStream: Int? = null,
    /** A subtitle track id or "none"; left out, the user's language decides. */
    val subtitle: String? = null,
    @SerialName("force_transcode") val forceTranscode: Boolean = false,
)

@Serializable
data class SubtitleTiming(
    val offset: Double = 0.0,
    val speed: Double = 1.0,
    val manual: Boolean = false,
    val sync: String? = null,
)

@Serializable
data class SubtitleTrack(
    val id: String,
    val codec: String,
    /** text (drawn by the app) or image (burned into the video by the server). */
    val format: String,
    val language: String? = null,
    val title: String? = null,
    val default: Boolean = false,
    val forced: Boolean = false,
    @SerialName("hearing_impaired") val hearingImpaired: Boolean = false,
    val external: Boolean = false,
    val url: String? = null,
    val timing: SubtitleTiming? = null,
) {
    val isText: Boolean get() = format == "text"
}

@Serializable
data class PlayResponse(
    @SerialName("session_id") val sessionId: String,
    /** direct or hls. */
    val method: String,
    val url: String,
    @SerialName("duration_secs") val durationSecs: Double? = null,
    @SerialName("resume_secs") val resumeSecs: Double? = null,
    val reasons: List<String> = emptyList(),
    @SerialName("copy_video") val copyVideo: Boolean = false,
    @SerialName("copy_audio") val copyAudio: Boolean = false,
    val file: MediaFile,
    @SerialName("audio_streams") val audioStreams: List<StreamInfo> = emptyList(),
    @SerialName("selected_audio") val selectedAudio: Int? = null,
    val subtitles: List<SubtitleTrack> = emptyList(),
    val subtitle: String? = null,
    @SerialName("online_subtitles") val onlineSubtitles: Boolean = false,
    /** The intro and end credits, where the server has found them. */
    val markers: List<Marker> = emptyList(),
) {
    val isHls: Boolean get() = method == "hls"
}

/** An intro or the end credits, in seconds from the start of the video. */
@Serializable
data class Marker(
    /** intro or credits. */
    val kind: String,
    @SerialName("start_secs") val startSecs: Double,
    @SerialName("end_secs") val endSecs: Double,
    /**
     * Credits that run to the end of the video (give or take a logo): the
     * next episode is offered from their start. Other credits get a Skip button.
     */
    @SerialName("at_end") val atEnd: Boolean = false,
) {
    val isIntro: Boolean get() = kind == "intro"
    val leadsToNext: Boolean get() = kind == "credits" && atEnd
}

@Serializable
data class SubtitleSyncRequest(
    @SerialName("session_id") val sessionId: String,
    val track: String,
    val automatic: Boolean,
    @SerialName("audio_stream") val audioStream: Int? = null,
)

@Serializable
data class SubtitleSyncResult(
    val timing: SubtitleTiming? = null,
    val result: String,
)

/** Timing set by hand in the player: a cue for time t is shown at speed * t + offset. */
@Serializable
data class SubtitleTimingUpdate(
    @SerialName("session_id") val sessionId: String,
    val track: String,
    val offset: Double,
    val speed: Double? = null,
)

/** Subtitles found online for a file (`GET /api/items/{id}/subtitles/online`). */
@Serializable
data class OnlineSubtitleSearch(
    /** The language searched, ISO 639-2/B. */
    val language: String,
    /** Languages to offer first. */
    val languages: List<String> = emptyList(),
    val providers: List<SubtitleProvider> = emptyList(),
    /** Best first; kept as sent, since a download sends one back unchanged. */
    val results: List<JsonObject> = emptyList(),
    /** Subtitle sites that failed, with why. */
    val errors: List<String> = emptyList(),
) {
    val candidates: List<OnlineSubtitle> get() = results.map(::OnlineSubtitle)
}

@Serializable
data class SubtitleProvider(val key: String, val name: String = key)

/** One search result. */
class OnlineSubtitle(val json: JsonObject) {
    private fun text(key: String) = json[key]?.let { runCatching { it.jsonPrimitive.contentOrNull }.getOrNull() }
    private fun flag(key: String) = json[key]?.let { runCatching { it.jsonPrimitive.booleanOrNull }.getOrNull() } == true

    val provider: String get() = text("provider").orEmpty()
    val id: String get() = text("id").orEmpty()
    val release: String? get() = text("release")
    /** Made for this exact file, so it should be in sync. */
    val hashMatch: Boolean get() = flag("hash_match")
    val hearingImpaired: Boolean get() = flag("hearing_impaired")
    /** Only translates the parts in another language. */
    val forced: Boolean get() = flag("forced")
    val machineTranslated: Boolean get() = flag("machine_translated")
    val downloads: Long? get() = json["downloads"]?.let { runCatching { it.jsonPrimitive.longOrNull }.getOrNull() }
}

/** What a download added to the playback session. */
@Serializable
data class SubtitleDownload(
    @SerialName("track_id") val trackId: String? = null,
    val subtitles: List<SubtitleTrack>? = null,
)

@Serializable
data class ProgressReport(
    @SerialName("position_secs") val positionSecs: Double,
    @SerialName("duration_secs") val durationSecs: Double?,
)

@Serializable
data class WatchedUpdate(val watched: Boolean)

@Serializable
data class Preferences(
    @SerialName("subtitle_language") val subtitleLanguage: String? = null,
    @SerialName("autoplay_next") val autoplayNext: Boolean = true,
)

@Serializable
data class AutoplayUpdate(@SerialName("autoplay_next") val autoplayNext: Boolean)

@Serializable
data class ErrorBody(val error: String? = null)

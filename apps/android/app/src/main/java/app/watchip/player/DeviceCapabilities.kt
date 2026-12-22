package app.watchip.player

import android.content.Context
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.os.Build
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.audio.AudioCapabilities
import app.watchip.data.Capabilities

/**
 * What this device plays without the server converting it, in the
 * server's (ffprobe's) codec names. ExoPlayer reads the containers itself
 * and hands the streams to the device's decoders, or passes Dolby and DTS
 * sound on to a TV or receiver over HDMI.
 */
object DeviceCapabilities {
    /** Containers ExoPlayer reads well enough to play directly. */
    private val CONTAINERS = listOf("mp4", "mov", "mkv", "webm", "ts")

    private val VIDEO_MIME = mapOf(
        "video/avc" to "h264",
        "video/hevc" to "hevc",
        "video/x-vnd.on2.vp9" to "vp9",
        "video/x-vnd.on2.vp8" to "vp8",
        "video/av01" to "av1",
        "video/mpeg2" to "mpeg2video",
        "video/mp4v-es" to "mpeg4",
    )

    private val AUDIO_MIME = mapOf(
        "audio/mp4a-latm" to "aac",
        "audio/mpeg" to "mp3",
        "audio/opus" to "opus",
        "audio/vorbis" to "vorbis",
        "audio/flac" to "flac",
        "audio/ac3" to "ac3",
        "audio/eac3" to "eac3",
        "audio/eac3-joc" to "eac3",
        "audio/vnd.dts" to "dts",
        "audio/vnd.dts.hd" to "dts",
        "audio/true-hd" to "truehd",
        "audio/alac" to "alac",
    )

    /** Sound ExoPlayer can send undecoded to an HDMI or optical receiver. */
    private val PASSTHROUGH = mapOf(
        C.ENCODING_AC3 to "ac3",
        C.ENCODING_E_AC3 to "eac3",
        C.ENCODING_E_AC3_JOC to "eac3",
        C.ENCODING_DTS to "dts",
        C.ENCODING_DTS_HD to "dts",
        C.ENCODING_DOLBY_TRUEHD to "truehd",
    )

    /** Codecs the server may copy into HLS for this app. */
    private val HLS_VIDEO = listOf("h264", "hevc")
    private val HLS_AUDIO = listOf("aac", "mp3", "ac3", "eac3")

    @Volatile private var cached: Capabilities? = null

    fun get(context: Context): Capabilities = cached ?: detect(context).also { cached = it }

    /** Forget what was found, e.g. when a receiver is plugged in. */
    fun refresh() {
        cached = null
    }

    @OptIn(UnstableApi::class)
    private fun detect(context: Context): Capabilities {
        val decoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder }
        val video = decoders.flatMap { it.supportedTypes.toList() }
            .mapNotNull { VIDEO_MIME[it.lowercase()] }
            .distinct()
        val decodedAudio = decoders.flatMap { it.supportedTypes.toList() }
            .mapNotNull { AUDIO_MIME[it.lowercase()] }
        val passthrough = runCatching {
            val capabilities = AudioCapabilities.getCapabilities(context, AudioAttributes.DEFAULT, null)
            PASSTHROUGH.filterKeys { capabilities.supportsEncoding(it) }.values
        }.getOrDefault(emptyList())
        val audio = (decodedAudio + passthrough).distinct()
        val (maxWidth, maxHeight) = largestVideo(decoders)
        return capabilities(video, audio, maxWidth, maxHeight)
    }

    /** The capabilities for the decoders found, in the order the server expects. */
    fun capabilities(video: List<String>, audio: List<String>, maxWidth: Int?, maxHeight: Int?) = Capabilities(
        containers = CONTAINERS,
        videoCodecs = video,
        audioCodecs = audio,
        // Android's decoders rarely play 10-bit H.264.
        h264TenBit = false,
        maxWidth = maxWidth,
        maxHeight = maxHeight,
        hlsVideoCodecs = HLS_VIDEO.filter { it in video },
        hlsAudioCodecs = HLS_AUDIO.filter { it in audio },
    )

    /**
     * The largest picture the hardware H.264 or HEVC decoders play at 24
     * frames a second: 4K or 1080p. Unknown leaves it to the server.
     */
    private fun largestVideo(decoders: List<MediaCodecInfo>): Pair<Int?, Int?> {
        val hardware = decoders.filter { info ->
            val software = if (Build.VERSION.SDK_INT >= 29) {
                info.isSoftwareOnly
            } else {
                info.name.startsWith("OMX.google.") || info.name.startsWith("c2.android.")
            }
            !software
        }
        fun plays(width: Int, height: Int) = hardware.any { info ->
            info.supportedTypes.filter { it == "video/avc" || it == "video/hevc" }.any { type ->
                runCatching {
                    info.getCapabilitiesForType(type).videoCapabilities
                        ?.areSizeAndRateSupported(width, height, 24.0) == true
                }.getOrDefault(false)
            }
        }
        return when {
            hardware.isEmpty() -> null to null
            plays(3840, 2160) -> 3840 to 2160
            plays(1920, 1080) -> 1920 to 1080
            else -> 1280 to 720
        }
    }
}

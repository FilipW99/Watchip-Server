// Text subtitles come from the server as WebVTT and are drawn by the app,
// like the web client does (web/src/subtitles.ts), so they never force a
// transcode and their timing can be moved while playing.

package app.watchip.player

import app.watchip.data.OnlineSubtitle
import app.watchip.data.SubtitleTiming
import app.watchip.data.SubtitleTrack
import java.util.Locale
import kotlin.math.abs

/** One subtitle: shown from [start] to [end] seconds. */
data class Cue(val start: Double, val end: Double, val lines: List<StyledLine>)

/** A line of a cue, in runs of plain or italic or bold text. */
data class StyledLine(val runs: List<Run>)

data class Run(val text: String, val italic: Boolean = false, val bold: Boolean = false)

object WebVtt {
    fun parse(source: String): List<Cue> {
        val cues = mutableListOf<Cue>()
        val blocks = source.replace("\r\n", "\n").replace('\r', '\n').split(Regex("\n[ \t]*\n"))
        for (block in blocks) {
            val lines = block.split('\n')
            val timing = lines.indexOfFirst { "-->" in it }
            if (timing < 0) continue
            val (startText, rest) = lines[timing].split("-->", limit = 2).let { it[0] to it.getOrElse(1) { "" } }
            val start = time(startText) ?: continue
            val end = time(rest.trim().split(Regex("\\s+")).firstOrNull().orEmpty()) ?: continue
            if (end <= start) continue
            val text = lines.drop(timing + 1).map(::styled).filter { line -> line.runs.any { it.text.isNotBlank() } }
            if (text.isNotEmpty()) cues += Cue(start, end, text)
        }
        return cues
    }

    /** `hh:mm:ss.ttt` or `mm:ss.ttt` in seconds. */
    fun time(text: String): Double? {
        val parts = text.trim().split(':')
        if (parts.size !in 2..3) return null
        val seconds = parts.last().replace(',', '.').toDoubleOrNull() ?: return null
        val minutes = parts[parts.size - 2].toIntOrNull() ?: return null
        val hours = if (parts.size == 3) parts[0].toIntOrNull() ?: return null else 0
        return hours * 3600.0 + minutes * 60.0 + seconds
    }

    private val TAG = Regex("<(/?)([a-zA-Z0-9.]*)[^>]*>")

    /** Keeps italic and bold; drops other tags (voices, classes, ruby, timestamps). */
    fun styled(line: String): StyledLine {
        val runs = mutableListOf<Run>()
        var italic = 0
        var bold = 0
        var at = 0
        for (match in TAG.findAll(line)) {
            if (match.range.first > at) runs += Run(entities(line.substring(at, match.range.first)), italic > 0, bold > 0)
            val closing = match.groupValues[1] == "/"
            when (match.groupValues[2].substringBefore('.').lowercase()) {
                "i" -> italic = (italic + if (closing) -1 else 1).coerceAtLeast(0)
                "b" -> bold = (bold + if (closing) -1 else 1).coerceAtLeast(0)
            }
            at = match.range.last + 1
        }
        if (at < line.length) runs += Run(entities(line.substring(at)), italic > 0, bold > 0)
        return StyledLine(runs.filter { it.text.isNotEmpty() })
    }

    private fun entities(text: String) = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", "\u00a0")
        .replace("&lrm;", "\u200e")
        .replace("&rlm;", "\u200f")
        .replace("&amp;", "&")
}

/** Finds the cues showing at a given time. */
class CueIndex(cues: List<Cue>) {
    private val cues = cues.sortedBy { it.start }

    /** Latest end time among cues[0..=i], to stop looking back early. */
    private val maxEnd = DoubleArray(this.cues.size).also { ends ->
        var max = Double.NEGATIVE_INFINITY
        this.cues.forEachIndexed { i, cue ->
            max = maxOf(max, cue.end)
            ends[i] = max
        }
    }

    val size: Int get() = cues.size

    fun at(time: Double): List<Cue> {
        var lo = 0
        var hi = cues.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (cues[mid].start <= time) lo = mid + 1 else hi = mid
        }
        val showing = mutableListOf<Cue>()
        var i = lo - 1
        while (i >= 0 && maxEnd[i] > time) {
            if (cues[i].end > time) showing += cues[i]
            i--
        }
        return showing.asReversed()
    }
}

/** A cue written for time t is shown at speed * t + offset: where to look up cues at video time [at]. */
fun SubtitleTiming?.cueTime(at: Double): Double = if (this == null) at else (at - offset) / speed

/** Whether a timing leaves the subtitles as they are in the file. */
val SubtitleTiming?.isUnchanged: Boolean
    get() = this == null || (abs(offset) < 0.0005 && abs(speed - 1) < 1e-6)

/** How a timing moves the subtitles, in words, as the web client says it. */
fun describeTiming(timing: SubtitleTiming?): String {
    if (timing.isUnchanged) return "As in the subtitle file"
    val parts = buildList {
        if (abs(timing!!.speed - 1) >= 1e-6) add("matched to the video's frame rate")
        if (abs(timing.offset) >= 0.05) add("${seconds(timing.offset)} ${if (timing.offset > 0) "later" else "earlier"}")
    }
    return if (parts.isEmpty()) "As in the subtitle file" else "Shown ${parts.joinToString(" and ")}"
}

private fun seconds(value: Double): String {
    val rounded = Math.round(abs(value) * 10) / 10.0
    val number = if (rounded == Math.floor(rounded)) rounded.toLong().toString() else rounded.toString()
    return "$number ${if (rounded == 1.0) "second" else "seconds"}"
}

/** Languages offered under "More languages" when searching online (the web client's list, ISO 639-2/B). */
val SUBTITLE_LANGUAGES: List<String> = listOf(
    "eng", "swe", "nor", "dan", "fin", "ice", "ger", "fre", "spa", "ita", "por", "dut", "pol", "cze",
    "slo", "slv", "hrv", "srp", "bos", "hun", "rum", "bul", "gre", "tur", "rus", "ukr", "est", "lav",
    "lit", "ara", "heb", "per", "hin", "tha", "vie", "ind", "may", "chi", "jpn", "kor", "cat", "baq",
    "glg", "gle", "wel", "alb", "mac", "tam", "tel", "ben", "urd", "tgl", "lat",
)

private val PROVIDER_NAMES = mapOf("opensubtitles" to "OpenSubtitles", "subdl" to "SubDL")

/** "Made for this file · SDH · 12,345 downloads · OpenSubtitles", for a search result. */
fun OnlineSubtitle.details(): String = listOfNotNull(
    "Made for this file".takeIf { hashMatch },
    "SDH".takeIf { hearingImpaired },
    "Foreign parts only".takeIf { forced },
    "Machine translated".takeIf { machineTranslated },
    downloads?.takeIf { it > 0 }?.let { "%,d downloads".format(Locale.getDefault(), it) },
    PROVIDER_NAMES[provider] ?: provider,
).joinToString(" · ")

private val CODEC_LABELS = mapOf(
    "subrip" to "SRT",
    "ass" to "ASS",
    "ssa" to "SSA",
    "webvtt" to "WebVTT",
    "mov_text" to "MP4 text",
    "hdmv_pgs_subtitle" to "PGS",
    "dvd_subtitle" to "VobSub",
    "dvb_subtitle" to "DVB",
    "xsub" to "XSUB",
)

/** "English (Forced, SDH) · SRT", for the subtitle menu. */
fun SubtitleTrack.label(): String {
    val name = title?.takeIf { it.isNotBlank() } ?: language?.let(::languageName) ?: "Unknown"
    val notes = buildList {
        if (forced && !name.contains("forced", ignoreCase = true)) add("Forced")
        if (hearingImpaired && !name.contains("SDH", ignoreCase = true)) add("SDH")
        if (external) add("File")
    }
    val codec = CODEC_LABELS[codec] ?: codec.uppercase()
    return buildString {
        append(name)
        if (notes.isNotEmpty()) append(" (${notes.joinToString(", ")})")
        append(" · ").append(codec)
    }
}

/** ISO 639-2/B codes (the server's) whose 639-2/T code, which Java knows, differs. */
private val BIBLIOGRAPHIC = mapOf(
    "alb" to "sqi", "arm" to "hye", "baq" to "eus", "bur" to "mya", "chi" to "zho",
    "cze" to "ces", "dut" to "nld", "fre" to "fra", "geo" to "kat", "ger" to "deu",
    "gre" to "ell", "ice" to "isl", "mac" to "mkd", "mao" to "mri", "may" to "msa",
    "per" to "fas", "rum" to "ron", "slo" to "slk", "tib" to "bod", "wel" to "cym",
)

private val byIso3: Map<String, Locale> by lazy {
    Locale.getISOLanguages().mapNotNull { code ->
        runCatching { Locale.forLanguageTag(code).let { it.isO3Language to it } }.getOrNull()
    }.toMap()
}

/** A language's name in the device's language, from an ISO 639 code. */
fun languageName(code: String): String {
    val lower = code.lowercase()
    if (lower == "und") return "Unknown language"
    val locale = if (lower.length == 2) Locale.forLanguageTag(lower) else byIso3[BIBLIOGRAPHIC[lower] ?: lower]
    val name = locale?.getDisplayLanguage(Locale.getDefault())
    return name?.takeIf { it.isNotBlank() && it != lower }?.replaceFirstChar { it.titlecase(Locale.getDefault()) } ?: code
}

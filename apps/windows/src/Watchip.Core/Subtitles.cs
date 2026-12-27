// Text subtitles come from the server as WebVTT and are drawn by the app,
// like the web client does (web/src/subtitles.ts), so they never force a
// transcode and their timing can be moved while playing.

using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Watchip.Core;

/// <summary>One subtitle: shown from <see cref="Start"/> to <see cref="End"/> seconds.</summary>
public sealed record Cue(double Start, double End, IReadOnlyList<StyledLine> Lines);

/// <summary>A line of a cue, in runs of plain or italic or bold text.</summary>
public sealed record StyledLine(IReadOnlyList<Run> Runs)
{
    public string Text => string.Concat(Runs.Select(r => r.Text));
}

public sealed record Run(string Text, bool Italic = false, bool Bold = false);

public static partial class WebVtt
{
    [GeneratedRegex(@"\n[ \t]*\n")]
    private static partial Regex BlankLine();

    [GeneratedRegex(@"<(/?)([a-zA-Z0-9.]*)[^>]*>")]
    private static partial Regex Tag();

    [GeneratedRegex(@"\s+")]
    private static partial Regex Spaces();

    public static List<Cue> Parse(string source)
    {
        var cues = new List<Cue>();
        var blocks = BlankLine().Split(source.Replace("\r\n", "\n").Replace('\r', '\n'));
        foreach (var block in blocks)
        {
            var lines = block.Split('\n');
            var timing = Array.FindIndex(lines, l => l.Contains("-->"));
            if (timing < 0) continue;
            var parts = lines[timing].Split("-->", 2);
            if (Time(parts[0]) is not { } start) continue;
            var endText = Spaces().Split(parts.Length > 1 ? parts[1].Trim() : "").FirstOrDefault() ?? "";
            if (Time(endText) is not { } end || end <= start) continue;
            var text = lines.Skip(timing + 1).Select(Styled).Where(l => l.Runs.Any(r => !string.IsNullOrWhiteSpace(r.Text))).ToList();
            if (text.Count > 0) cues.Add(new Cue(start, end, text));
        }
        return cues;
    }

    /// <summary>`hh:mm:ss.ttt` or `mm:ss.ttt` in seconds.</summary>
    public static double? Time(string text)
    {
        var parts = text.Trim().Split(':');
        if (parts.Length is not (2 or 3)) return null;
        if (!double.TryParse(parts[^1].Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out var seconds)) return null;
        if (!int.TryParse(parts[^2], NumberStyles.None, CultureInfo.InvariantCulture, out var minutes)) return null;
        var hours = 0;
        if (parts.Length == 3 && !int.TryParse(parts[0], NumberStyles.None, CultureInfo.InvariantCulture, out hours)) return null;
        return hours * 3600.0 + minutes * 60.0 + seconds;
    }

    /// <summary>Keeps italic and bold; drops other tags (voices, classes, ruby, timestamps).</summary>
    public static StyledLine Styled(string line)
    {
        var runs = new List<Run>();
        int italic = 0, bold = 0, at = 0;
        foreach (Match match in Tag().Matches(line))
        {
            if (match.Index > at) runs.Add(new Run(Entities(line[at..match.Index]), italic > 0, bold > 0));
            var closing = match.Groups[1].Value == "/";
            var name = match.Groups[2].Value.Split('.')[0].ToLowerInvariant();
            if (name == "i") italic = Math.Max(0, italic + (closing ? -1 : 1));
            if (name == "b") bold = Math.Max(0, bold + (closing ? -1 : 1));
            at = match.Index + match.Length;
        }
        if (at < line.Length) runs.Add(new Run(Entities(line[at..]), italic > 0, bold > 0));
        return new StyledLine(runs.Where(r => r.Text.Length > 0).ToList());
    }

    static string Entities(string text) => text
        .Replace("&lt;", "<")
        .Replace("&gt;", ">")
        .Replace("&nbsp;", "\u00a0")
        .Replace("&lrm;", "\u200e")
        .Replace("&rlm;", "\u200f")
        .Replace("&amp;", "&");
}

/// <summary>Finds the cues showing at a given time.</summary>
public sealed class CueIndex
{
    readonly Cue[] cues;

    /// <summary>Latest end time among cues[0..=i], to stop looking back early.</summary>
    readonly double[] maxEnd;

    public CueIndex(IEnumerable<Cue> cues)
    {
        this.cues = cues.OrderBy(c => c.Start).ToArray();
        maxEnd = new double[this.cues.Length];
        var max = double.NegativeInfinity;
        for (var i = 0; i < this.cues.Length; i++)
        {
            max = Math.Max(max, this.cues[i].End);
            maxEnd[i] = max;
        }
    }

    public int Count => cues.Length;

    public List<Cue> At(double time)
    {
        int lo = 0, hi = cues.Length;
        while (lo < hi)
        {
            var mid = (lo + hi) >>> 1;
            if (cues[mid].Start <= time) lo = mid + 1;
            else hi = mid;
        }
        var showing = new List<Cue>();
        for (var i = lo - 1; i >= 0 && maxEnd[i] > time; i--)
        {
            if (cues[i].End > time) showing.Add(cues[i]);
        }
        showing.Reverse();
        return showing;
    }
}

public static class Timing
{
    /// <summary>A cue written for time t is shown at speed * t + offset: where to look up cues at video time [at].</summary>
    public static double CueTime(this SubtitleTiming? timing, double at) =>
        timing == null ? at : (at - timing.Offset) / timing.Speed;

    /// <summary>Whether a timing leaves the subtitles as they are in the file.</summary>
    public static bool IsUnchanged(this SubtitleTiming? timing) =>
        timing == null || (Math.Abs(timing.Offset) < 0.0005 && Math.Abs(timing.Speed - 1) < 1e-6);

    /// <summary>How a timing moves the subtitles, in words, as the web client says it.</summary>
    public static string Describe(SubtitleTiming? timing)
    {
        if (timing.IsUnchanged()) return "As in the subtitle file";
        var parts = new List<string>();
        if (Math.Abs(timing!.Speed - 1) >= 1e-6) parts.Add("matched to the video's frame rate");
        if (Math.Abs(timing.Offset) >= 0.05) parts.Add($"{Seconds(timing.Offset)} {(timing.Offset > 0 ? "later" : "earlier")}");
        return parts.Count == 0 ? "As in the subtitle file" : "Shown " + string.Join(" and ", parts);
    }

    static string Seconds(double value)
    {
        var rounded = Math.Round(Math.Abs(value) * 10) / 10.0;
        var number = rounded.ToString("0.#", CultureInfo.InvariantCulture);
        return $"{number} {(rounded == 1.0 ? "second" : "seconds")}";
    }
}

public static class SubtitleLabels
{
    /// <summary>Languages offered under "More languages" when searching online (the web client's list, ISO 639-2/B).</summary>
    public static readonly IReadOnlyList<string> Languages =
    [
        "eng", "swe", "nor", "dan", "fin", "ice", "ger", "fre", "spa", "ita", "por", "dut", "pol", "cze",
        "slo", "slv", "hrv", "srp", "bos", "hun", "rum", "bul", "gre", "tur", "rus", "ukr", "est", "lav",
        "lit", "ara", "heb", "per", "hin", "tha", "vie", "ind", "may", "chi", "jpn", "kor", "cat", "baq",
        "glg", "gle", "wel", "alb", "mac", "tam", "tel", "ben", "urd", "tgl", "lat",
    ];

    static readonly Dictionary<string, string> ProviderNames = new()
    {
        ["opensubtitles"] = "OpenSubtitles",
        ["subdl"] = "SubDL",
    };

    /// <summary>"Made for this file · SDH · 12,345 downloads · OpenSubtitles", for a search result.</summary>
    public static string Details(this OnlineSubtitle s)
    {
        var parts = new List<string>();
        if (s.HashMatch) parts.Add("Made for this file");
        if (s.HearingImpaired) parts.Add("SDH");
        if (s.Forced) parts.Add("Foreign parts only");
        if (s.MachineTranslated) parts.Add("Machine translated");
        if (s.Downloads is { } n && n > 0) parts.Add(n.ToString("N0", CultureInfo.CurrentCulture) + " downloads");
        parts.Add(ProviderNames.GetValueOrDefault(s.Provider, s.Provider));
        return string.Join(" · ", parts.Where(p => p.Length > 0));
    }

    static readonly Dictionary<string, string> CodecLabels = new()
    {
        ["subrip"] = "SRT",
        ["ass"] = "ASS",
        ["ssa"] = "SSA",
        ["webvtt"] = "WebVTT",
        ["mov_text"] = "MP4 text",
        ["hdmv_pgs_subtitle"] = "PGS",
        ["dvd_subtitle"] = "VobSub",
        ["dvb_subtitle"] = "DVB",
        ["xsub"] = "XSUB",
    };

    /// <summary>"English (Forced, SDH) · SRT", for the subtitle menu.</summary>
    public static string Label(this SubtitleTrack track)
    {
        var name = !string.IsNullOrWhiteSpace(track.Title) ? track.Title! : track.Language is { } l ? LanguageName(l) : "Unknown";
        var notes = new List<string>();
        if (track.Forced && !name.Contains("forced", StringComparison.OrdinalIgnoreCase)) notes.Add("Forced");
        if (track.HearingImpaired && !name.Contains("SDH", StringComparison.OrdinalIgnoreCase)) notes.Add("SDH");
        if (track.External) notes.Add("File");
        var codec = CodecLabels.GetValueOrDefault(track.Codec, track.Codec.ToUpperInvariant());
        var text = new StringBuilder(name);
        if (notes.Count > 0) text.Append(" (").Append(string.Join(", ", notes)).Append(')');
        return text.Append(" · ").Append(codec).ToString();
    }

    /// <summary>An audio track for the audio menu: "English · AC3 5.1".</summary>
    public static string AudioLabel(StreamInfo stream)
    {
        var name = !string.IsNullOrWhiteSpace(stream.Title) ? stream.Title! : stream.Language is { } l ? LanguageName(l) : $"Track {stream.Index}";
        var details = string.Join(" ", new[] { stream.Codec?.ToUpperInvariant(), stream.Channels is { } c ? Format.ChannelLayout(c) : null }
            .Where(s => !string.IsNullOrEmpty(s)));
        return details.Length == 0 ? name : $"{name} · {details}";
    }

    /// <summary>ISO 639-2/B codes (the server's) whose 639-2/T code, which .NET knows, differs.</summary>
    static readonly Dictionary<string, string> Bibliographic = new()
    {
        ["alb"] = "sqi", ["arm"] = "hye", ["baq"] = "eus", ["bur"] = "mya", ["chi"] = "zho",
        ["cze"] = "ces", ["dut"] = "nld", ["fre"] = "fra", ["geo"] = "kat", ["ger"] = "deu",
        ["gre"] = "ell", ["ice"] = "isl", ["mac"] = "mkd", ["mao"] = "mri", ["may"] = "msa",
        ["per"] = "fas", ["rum"] = "ron", ["slo"] = "slk", ["tib"] = "bod", ["wel"] = "cym",
    };

    static readonly Lazy<Dictionary<string, CultureInfo>> ByIso3 = new(() =>
    {
        var map = new Dictionary<string, CultureInfo>();
        foreach (var culture in CultureInfo.GetCultures(CultureTypes.NeutralCultures))
        {
            var code = culture.ThreeLetterISOLanguageName;
            if (code.Length == 3 && !map.ContainsKey(code)) map[code] = culture;
        }
        return map;
    });

    /// <summary>A language's name in the computer's language, from an ISO 639 code.</summary>
    public static string LanguageName(string code)
    {
        var lower = code.ToLowerInvariant();
        if (lower == "und") return "Unknown language";
        CultureInfo? culture = null;
        try
        {
            culture = lower.Length == 2
                ? CultureInfo.GetCultureInfo(lower)
                : ByIso3.Value.GetValueOrDefault(Bibliographic.GetValueOrDefault(lower, lower));
        }
        catch (CultureNotFoundException)
        {
        }
        var name = culture?.DisplayName;
        if (string.IsNullOrWhiteSpace(name) || string.Equals(name, lower, StringComparison.OrdinalIgnoreCase) || name.StartsWith("Unknown", StringComparison.Ordinal)) return code;
        // Neutral cultures can still say "English (World)"-style names on some systems.
        return char.ToUpper(name[0], CultureInfo.CurrentCulture) + name[1..];
    }
}

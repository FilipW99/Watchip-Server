using System.Globalization;

namespace Watchip.Core;

/// <summary>How items, times and files are written in the app, as in the other apps.</summary>
public static class Format
{
    /// <summary>"S1 · E2", or "Special 3".</summary>
    public static string? EpisodeCode(Item item)
    {
        if (item.EpisodeNumber is not { } episode) return null;
        return item.SeasonNumber switch
        {
            null => $"E{episode}",
            0 => $"Special {episode}",
            var season => $"S{season} · E{episode}",
        };
    }

    /// <summary>"S1 · E2 · Pilot", or the title alone.</summary>
    public static string EpisodeTitle(Item item) =>
        string.Join(" · ", new[] { EpisodeCode(item), item.Title }.Where(s => !string.IsNullOrEmpty(s)));

    /// <summary>1:23:45 or 23:45.</summary>
    public static string Time(double totalSeconds)
    {
        var seconds = (long)Math.Max(0, totalSeconds);
        long h = seconds / 3600, m = seconds % 3600 / 60, s = seconds % 60;
        return h > 0
            ? string.Create(CultureInfo.InvariantCulture, $"{h}:{m:00}:{s:00}")
            : string.Create(CultureInfo.InvariantCulture, $"{m}:{s:00}");
    }

    /// <summary>"1 h 52 min".</summary>
    public static string Runtime(int minutes) => minutes >= 60 ? $"{minutes / 60} h {minutes % 60} min" : $"{minutes} min";

    public static string ChannelLayout(int channels) => channels switch
    {
        1 => "mono",
        2 => "stereo",
        6 => "5.1",
        8 => "7.1",
        _ => $"{channels} ch",
    };

    public static string CardTitle(Item item) =>
        item.Kind == "season" && string.IsNullOrWhiteSpace(item.Title) ? $"Season {item.SeasonNumber}" : item.Title;

    public static string? CardSubtitle(Item item) => item.Kind switch
    {
        "show" => item.Episodes is { } counts && counts.Watched > 0 && counts.Watched < counts.Total
            ? $"{counts.Total - counts.Watched} unwatched"
            : item.Year?.ToString(CultureInfo.InvariantCulture),
        "season" => item.Episodes is { } counts ? $"{counts.Total} episodes" : null,
        "episode" => EpisodeTitle(item),
        _ => item.Year?.ToString(CultureInfo.InvariantCulture),
    };

    /// <summary>"2021 · 2 h 35 min · ★ 7.8 · Science Fiction, Adventure".</summary>
    public static string MetaLine(Item item)
    {
        var parts = new List<string>();
        if (item.Year is { } year) parts.Add(year.ToString(CultureInfo.InvariantCulture));
        if (item.RuntimeMinutes is { } minutes && minutes > 0) parts.Add(Runtime(minutes));
        if (item.Rating is { } rating && rating > 0) parts.Add(string.Create(CultureInfo.InvariantCulture, $"★ {rating:0.0}"));
        if (item.Genres.Count > 0) parts.Add(string.Join(", ", item.Genres.Take(3)));
        if (item.Kind != "episode" && item.Episodes is { Total: > 0 } e) parts.Add($"{e.Watched} of {e.Total} episodes watched");
        return string.Join(" · ", parts);
    }

    /// <summary>"MKV · HEVC 3840×2160 · EAC3 5.1".</summary>
    public static string FileLine(MediaFile file)
    {
        var parts = new List<string>();
        if (file.Container is { } container) parts.Add(container.ToUpperInvariant());
        if (file.VideoCodec is { } video)
            parts.Add(file.Width is { } w && file.Height is { } h ? $"{video.ToUpperInvariant()} {w}×{h}" : video.ToUpperInvariant());
        if (file.AudioCodec is { } audio)
            parts.Add(file.AudioChannels is { } c ? $"{audio.ToUpperInvariant()} {ChannelLayout(c)}" : audio.ToUpperInvariant());
        return string.Join(" · ", parts);
    }

    /// <summary>How far into an item the user is, 0 to 1, when started but not finished.</summary>
    public static double? ProgressFraction(Item item)
    {
        if (item.Watch is not { InProgress: true } watch) return null;
        var duration = watch.DurationSecs ?? item.RuntimeMinutes * 60.0;
        if (duration is not > 0) return null;
        return Math.Clamp(watch.PositionSecs / duration.Value, 0, 1);
    }

    /// <summary>"K7M 4QX": a sign-in code in two groups, easier to read out.</summary>
    public static string Code(string code) => code.Length == 6 ? $"{code[..3]} {code[3..]}" : code;
}

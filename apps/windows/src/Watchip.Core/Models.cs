// The Watchip API's JSON, as the server sends it (see web/src/api.ts for the
// web client's copy). Unknown fields are ignored, so newer servers that add
// fields keep working. Names are the server's snake_case (ApiJson).

using System.Text.Json.Nodes;

namespace Watchip.Core;

/// <summary>`GET /api/server`. Servers 0.3.0 and older leave out product, id and api_version.</summary>
public sealed record ServerInfo
{
    public string? Product { get; init; }
    public string? Id { get; init; }
    public string Name { get; init; } = "Watchip";
    public string? Version { get; init; }
    public int? ApiVersion { get; init; }
    public bool? SetupRequired { get; init; }
}

public sealed record User
{
    public long Id { get; init; }
    public string Username { get; init; } = "";
    public bool IsAdmin { get; init; }
}

public sealed record LoginRequest(string Username, string Password, string DeviceName);

public sealed record LoginResponse(string Token, User User);

public sealed record CodeRequest(string DeviceName);

public sealed record CodeResponse
{
    public string Code { get; init; } = "";
    public string Secret { get; init; } = "";
    public int ExpiresIn { get; init; } = 600;
    public int Interval { get; init; } = 2;
}

public sealed record CodePoll(string Secret);

public sealed record CodePollResponse
{
    /// <summary>pending, approved or expired.</summary>
    public string Status { get; init; } = "";
    public string? Token { get; init; }
    public User? User { get; init; }
}

public sealed record CodeApprove(string Code);

public sealed record CodeApproved
{
    public string? DeviceName { get; init; }
}

public sealed record WatchState
{
    public double PositionSecs { get; init; }
    public double? DurationSecs { get; init; }
    public bool Watched { get; init; }
    public int PlayCount { get; init; }
    public long LastWatchedAt { get; init; }

    /// <summary>Started but not finished.</summary>
    public bool InProgress => !Watched && PositionSecs > 0;
}

public sealed record EpisodeCounts
{
    public int Total { get; init; }
    public int Watched { get; init; }
}

public sealed record Item
{
    public long Id { get; init; }
    public long LibraryId { get; init; }
    /// <summary>movie, show, season or episode.</summary>
    public string Kind { get; init; } = "";
    public long? ParentId { get; init; }
    public string Title { get; init; } = "";
    public string? OriginalTitle { get; init; }
    public int? Year { get; init; }
    public int? SeasonNumber { get; init; }
    public int? EpisodeNumber { get; init; }
    public string? Overview { get; init; }
    public string? Tagline { get; init; }
    public List<string> Genres { get; init; } = [];
    public double? Rating { get; init; }
    public int? RuntimeMinutes { get; init; }
    public string? ReleaseDate { get; init; }
    public string? PosterPath { get; init; }
    public string? BackdropPath { get; init; }
    public string? StillPath { get; init; }
    public WatchState? Watch { get; init; }
    public long? ShowId { get; init; }
    public string? ShowTitle { get; init; }
    public EpisodeCounts? Episodes { get; init; }

    public bool Playable => Kind is "movie" or "episode";

    /// <summary>Watched, or a show or season with every episode watched.</summary>
    public bool IsWatched => Watch?.Watched == true || (Episodes is { Total: > 0 } e && e.Watched >= e.Total);

    /// <summary>What screen readers say for the item in a grid or row: "Dune (2021)", "Season 1".</summary>
    public override string ToString() => Kind switch
    {
        "episode" => ShowTitle is { } show ? $"{show}, {Format.EpisodeTitle(this)}" : Format.EpisodeTitle(this),
        "season" => Format.CardTitle(this),
        _ => Year is { } year ? $"{Title} ({year})" : Title,
    };
}

public sealed record StreamInfo
{
    public int Index { get; init; }
    public string Kind { get; init; } = "";
    public string? Codec { get; init; }
    public string? Profile { get; init; }
    public string? Language { get; init; }
    public string? Title { get; init; }
    public bool Default { get; init; }
    public bool Forced { get; init; }
    public int? Channels { get; init; }
    public int? Width { get; init; }
    public int? Height { get; init; }
}

public sealed record MediaFile
{
    public long Id { get; init; }
    public string FileName { get; init; } = "";
    public long Size { get; init; }
    public string? Container { get; init; }
    public double? DurationSecs { get; init; }
    public string? VideoCodec { get; init; }
    public int? Width { get; init; }
    public int? Height { get; init; }
    public string? AudioCodec { get; init; }
    public int? AudioChannels { get; init; }
    public List<StreamInfo> Streams { get; init; } = [];
}

/// <summary>What `GET /api/items/{id}` adds to the item's own fields.</summary>
public sealed record ItemExtras
{
    public List<MediaFile> Files { get; init; } = [];
    public List<Item> Children { get; init; } = [];
    public Item? OnDeck { get; init; }
    public Item? NextEpisode { get; init; }
}

public sealed record ItemDetail(Item Item, ItemExtras Extras)
{
    public List<MediaFile> Files => Extras.Files;
    public List<Item> Children => Extras.Children;
    public Item? OnDeck => Extras.OnDeck;
    public Item? NextEpisode => Extras.NextEpisode;
}

public sealed record Library
{
    public long Id { get; init; }
    public string Name { get; init; } = "";
    /// <summary>movies or shows.</summary>
    public string Kind { get; init; } = "";
}

public sealed record LibraryRow
{
    public Library Library { get; init; } = new();
    public List<Item> RecentlyAdded { get; init; } = [];
}

public sealed record Home
{
    public List<Item> ContinueWatching { get; init; } = [];
    public List<LibraryRow> Libraries { get; init; } = [];
}

public sealed record ItemsPage
{
    public List<Item> Items { get; init; } = [];
    public int Total { get; init; }
    public int Offset { get; init; }
}

/// <summary>What this device plays without the server converting it. Codec names are ffprobe's.</summary>
public sealed record Capabilities
{
    public List<string> Containers { get; init; } = [];
    public List<string> VideoCodecs { get; init; } = [];
    public List<string> AudioCodecs { get; init; } = [];
    [System.Text.Json.Serialization.JsonPropertyName("h264_10bit")]
    public bool H264TenBit { get; init; }
    public int? MaxWidth { get; init; }
    public int? MaxHeight { get; init; }
    public List<string> HlsVideoCodecs { get; init; } = [];
    public List<string> HlsAudioCodecs { get; init; } = [];
}

public sealed record PlayRequest
{
    public Capabilities Capabilities { get; init; } = new();
    public long? FileId { get; init; }
    public int? AudioStream { get; init; }
    /// <summary>A subtitle track id or "none"; left out, the user's language decides.</summary>
    public string? Subtitle { get; init; }
    public bool ForceTranscode { get; init; }
}

public sealed record SubtitleTiming
{
    public double Offset { get; init; }
    public double Speed { get; init; } = 1;
    public bool Manual { get; init; }
    public string? Sync { get; init; }
}

public sealed record SubtitleTrack
{
    public string Id { get; init; } = "";
    public string Codec { get; init; } = "";
    /// <summary>text (drawn by the app) or image (burned into the video by the server).</summary>
    public string Format { get; init; } = "";
    public string? Language { get; init; }
    public string? Title { get; init; }
    public bool Default { get; init; }
    public bool Forced { get; init; }
    public bool HearingImpaired { get; init; }
    public bool External { get; init; }
    public string? Url { get; init; }
    public SubtitleTiming? Timing { get; init; }

    public bool IsText => Format == "text";
}

/// <summary>An intro or the end credits, in seconds from the start of the video.</summary>
public sealed record Marker
{
    /// <summary>intro or credits.</summary>
    public string Kind { get; init; } = "";
    public double StartSecs { get; init; }
    public double EndSecs { get; init; }
    /// <summary>
    /// Credits that run to the end of the video (give or take a logo): the
    /// next episode is offered from their start. Other credits get a Skip button.
    /// </summary>
    public bool AtEnd { get; init; }

    public bool IsIntro => Kind == "intro";
    public bool LeadsToNext => Kind == "credits" && AtEnd;
}

public sealed record PlayResponse
{
    public string SessionId { get; init; } = "";
    /// <summary>direct or hls.</summary>
    public string Method { get; init; } = "";
    public string Url { get; init; } = "";
    public double? DurationSecs { get; init; }
    public double? ResumeSecs { get; init; }
    public List<string> Reasons { get; init; } = [];
    public bool CopyVideo { get; init; }
    public bool CopyAudio { get; init; }
    public MediaFile File { get; init; } = new();
    public List<StreamInfo> AudioStreams { get; init; } = [];
    public int? SelectedAudio { get; init; }
    public List<SubtitleTrack> Subtitles { get; init; } = [];
    public string? Subtitle { get; init; }
    public bool OnlineSubtitles { get; init; }
    /// <summary>The intro and end credits, where the server has found them.</summary>
    public List<Marker> Markers { get; init; } = [];

    public bool IsHls => Method == "hls";
}

public sealed record SubtitleSyncRequest(string SessionId, string Track, bool Automatic, int? AudioStream);

public sealed record SubtitleSyncResult
{
    public SubtitleTiming? Timing { get; init; }
    /// <summary>synced, in_sync or unsure.</summary>
    public string Result { get; init; } = "";
}

/// <summary>Timing set by hand in the player: a cue for time t is shown at speed * t + offset.</summary>
public sealed record SubtitleTimingUpdate(string SessionId, string Track, double Offset, double? Speed);

/// <summary>Subtitles found online for a file (`GET /api/items/{id}/subtitles/online`).</summary>
public sealed record OnlineSubtitleSearch
{
    /// <summary>The language searched, ISO 639-2/B.</summary>
    public string Language { get; init; } = "";
    /// <summary>Languages to offer first.</summary>
    public List<string> Languages { get; init; } = [];
    public List<SubtitleProvider> Providers { get; init; } = [];
    /// <summary>Best first; kept as sent, since a download sends one back unchanged.</summary>
    public List<JsonObject> Results { get; init; } = [];
    /// <summary>Subtitle sites that failed, with why.</summary>
    public List<string> Errors { get; init; } = [];

    public IEnumerable<OnlineSubtitle> Candidates => Results.Select(r => new OnlineSubtitle(r));
}

public sealed record SubtitleProvider
{
    public string Key { get; init; } = "";
    public string? Name { get; init; }
}

/// <summary>One search result.</summary>
public sealed class OnlineSubtitle(JsonObject json)
{
    public JsonObject Json { get; } = json;

    string? Text(string key) =>
        Json[key] is JsonValue value && value.TryGetValue(out string? text) ? text : null;

    bool Flag(string key) =>
        Json[key] is JsonValue value && value.TryGetValue(out bool flag) && flag;

    public string Provider => Text("provider") ?? "";
    public string Id => Json["id"]?.ToString() ?? "";
    public string? Release => Text("release");
    /// <summary>Made for this exact file, so it should be in sync.</summary>
    public bool HashMatch => Flag("hash_match");
    public bool HearingImpaired => Flag("hearing_impaired");
    /// <summary>Only translates the parts in another language.</summary>
    public bool Forced => Flag("forced");
    public bool MachineTranslated => Flag("machine_translated");
    public long? Downloads => Json["downloads"] is JsonValue value && value.TryGetValue(out long n) ? n : null;
}

/// <summary>What a download added to the playback session.</summary>
public sealed record SubtitleDownload
{
    public string? TrackId { get; init; }
    public List<SubtitleTrack>? Subtitles { get; init; }
}

public sealed record ProgressReport(double PositionSecs, double? DurationSecs);

public sealed record WatchedUpdate(bool Watched);

public sealed record Preferences
{
    public string? SubtitleLanguage { get; init; }
    public bool AutoplayNext { get; init; } = true;
}

public sealed record AutoplayUpdate(bool AutoplayNext);

public sealed record ErrorBody
{
    public string? Error { get; init; }
}

namespace Watchip.Core;

/// <summary>
/// The video player itself, as <see cref="Playback"/> uses it: Windows'
/// media player in the app, a fake in tests. Times are in seconds.
/// </summary>
public interface IVideoPlayer
{
    double Position { get; }
    /// <summary>The length the player found, when it knows it.</summary>
    double? Duration { get; }
    bool IsPlaying { get; }
    /// <summary>Opens a stream (the file itself, or HLS) and plays it from <paramref name="start"/>.</summary>
    void Open(Uri url, bool hls, double start);
    void Play();
    void Pause();
    void Seek(double seconds);
    /// <summary>The audio tracks the player found in a file played directly, or 0.</summary>
    int AudioTrackCount { get; }
    /// <summary>Switches to an audio track of a file played directly; false when it can't.</summary>
    bool SelectAudioTrack(int ordinal);
    void Stop();
}

/// <summary>
/// One item playing: the server session, the player, the subtitles the app
/// draws, and progress reports. Mirrors what the web client's player does
/// (web/src/pages/Player.tsx) and the Android app's Playback.
///
/// The server decides how the file reaches the device: the file itself
/// (direct play, which the player seeks in with range requests) or HLS with
/// the video copied or converted. Text subtitles are always drawn by the
/// app; image ones (PGS, DVD) are burned into the video by the server.
///
/// Runs on the UI thread: the player's events must be passed in there.
/// </summary>
public sealed class Playback(WatchipApi api, IVideoPlayer player, Func<Capabilities> capabilities)
{
    public const double SeekSecs = 10;
    const int ProgressEveryMs = 10_000;
    const int TimingSaveMs = 800;
    static readonly int[] PartialPollMs = [1000, 2000, 3000, 5000];

    /// <summary>Something shown changed: the page redraws.</summary>
    public event Action? Changed;

    public long ItemId { get; private set; }
    public ItemDetail? Detail { get; private set; }
    public PlayResponse? Source { get; private set; }
    public string? Error { get; private set; }
    public bool IsPlaying { get; private set; }
    public bool Buffering { get; private set; } = true;
    public bool Ended { get; private set; }
    /// <summary>The ffprobe index of the audio track playing.</summary>
    public int? AudioIndex { get; private set; }
    /// <summary>The subtitle track shown: drawn by the app (text) or burned in (image).</summary>
    public string? SubtitleId { get; private set; }
    public CueIndex? Cues { get; private set; }
    public string? Notice { get; private set; }
    /// <summary>How each text track's cues are moved to match the video.</summary>
    public Dictionary<string, SubtitleTiming> Timings { get; } = [];
    /// <summary>Syncing the shown track to the speech, on request.</summary>
    public bool Syncing { get; private set; }
    /// <summary>What the last sync found, or why it failed.</summary>
    public string? SyncMessage { get; private set; }

    bool triedTranscode;
    bool audioAligned;
    double lastReported = -1;
    /// <summary>Set by <see cref="SkipToEnd"/>: the progress saved from then on is the end, wherever the player is.</summary>
    bool skippedToEnd;
    bool released;
    readonly HashSet<string> autoSynced = [];
    CancellationTokenSource life = new();
    CancellationTokenSource? sessionRun;
    CancellationTokenSource? subtitleRun;
    CancellationTokenSource? noticeRun;
    CancellationTokenSource? timingSave;

    void Update() => Changed?.Invoke();

    /// <summary>Runs work that outlives the player (the last report, stopping the session); failures are ignored.</summary>
    static Task Background(Func<Task> work) => Task.Run(async () =>
    {
        try
        {
            await work();
        }
        catch (Exception)
        {
            // Best effort: the server may be gone.
        }
    });

    /// <summary>Starts <paramref name="id"/> at <paramref name="start"/> seconds, or where the user left off when null.</summary>
    public void Load(long id, double? start)
    {
        if (ItemId == 0) _ = ReportLoop(life.Token);
        // The episode before saves where it ended and frees its server session.
        if (Source != null && ItemId != id)
        {
            Report(force: true);
            StopSession(Source.SessionId);
            Source = null;
        }
        ItemId = id;
        Detail = null;
        Ended = false;
        skippedToEnd = false;
        triedTranscode = false;
        Timings.Clear();
        autoSynced.Clear();
        lastReported = -1;
        Cues = null;
        SubtitleId = null;
        Update();
        _ = LoadDetail(id);
        StartSession(start, audio: null, subtitle: null);
    }

    async Task LoadDetail(long id)
    {
        try
        {
            var detail = await api.Item(id, life.Token);
            if (ItemId != id) return;
            Detail = detail;
            Update();
        }
        catch (Exception e) when (e is ApiException or OperationCanceledException)
        {
        }
    }

    public double Position => Math.Max(0, player.Position);

    public double? Duration => Source?.DurationSecs ?? player.Duration;

    public void SeekTo(double seconds)
    {
        var max = Duration ?? double.MaxValue;
        player.Seek(Math.Clamp(seconds, 0, max));
        if (Ended && seconds < (Duration ?? 0) - 1)
        {
            Ended = false;
            Update();
        }
    }

    public void SeekBy(double seconds) => SeekTo(Position + seconds);

    /// <summary>"Skip to the end": stops here and saves the video as watched to its end.</summary>
    public void SkipToEnd()
    {
        skippedToEnd = true;
        Report(force: true);
        player.Pause();
    }

    public void TogglePlay()
    {
        if (Ended)
        {
            Ended = false;
            SeekTo(0);
            player.Play();
        }
        else if (player.IsPlaying)
        {
            player.Pause();
        }
        else
        {
            player.Play();
        }
    }

    public void Play() => player.Play();

    public void Pause() => player.Pause();

    void StartSession(double? at, int? audio, string? subtitle)
    {
        sessionRun?.Cancel();
        sessionRun = CancellationTokenSource.CreateLinkedTokenSource(life.Token);
        _ = RunSession(at, audio, subtitle, sessionRun.Token);
    }

    async Task RunSession(double? at, int? audio, string? subtitle, CancellationToken ct)
    {
        Error = null;
        Buffering = true;
        Update();
        var previous = Source;
        PlayResponse response;
        try
        {
            response = await api.Play(ItemId, new PlayRequest
            {
                Capabilities = capabilities(),
                AudioStream = audio,
                Subtitle = subtitle,
                ForceTranscode = triedTranscode,
            }, ct);
        }
        catch (OperationCanceledException)
        {
            return;
        }
        catch (ApiException e)
        {
            if (ct.IsCancellationRequested) return;
            Error = e.Message;
            Buffering = false;
            Update();
            return;
        }
        if (ct.IsCancellationRequested || released)
        {
            _ = StopSession(response.SessionId);
            return;
        }
        if (previous != null) _ = StopSession(previous.SessionId);
        Source = response;
        AudioIndex = response.SelectedAudio;
        audioAligned = false;
        foreach (var track in response.Subtitles)
        {
            if (track.Timing != null) KeepTiming(track.Id, track.Timing);
        }
        var startAt = at ?? response.ResumeSecs ?? 0;
        player.Open(api.Url(response.Url), response.IsHls, startAt);
        ShowSubtitle(response.Subtitle);
        Update();
    }

    /// <summary>Starts a new server session where the video is now, keeping the other choices.</summary>
    void Restart(int? audio = null, string? subtitle = null) =>
        StartSession(Position, audio ?? AudioIndex, subtitle ?? SubtitleId ?? "none");

    // ----- audio -----

    public IReadOnlyList<StreamInfo> AudioStreams => Source?.AudioStreams ?? [];

    /// <summary>Whether the player's audio tracks line up with the server's list (direct play).</summary>
    bool PlayerHasAudioTracks => Source is { IsHls: false } current && player.AudioTrackCount == current.AudioStreams.Count;

    public void ChooseAudio(StreamInfo stream)
    {
        var ordinal = AudioStreams.ToList().FindIndex(s => s.Index == stream.Index);
        if (PlayerHasAudioTracks && ordinal >= 0 && player.SelectAudioTrack(ordinal))
        {
            // A file played directly: the player switches tracks itself.
            AudioIndex = stream.Index;
            Update();
        }
        else
        {
            // HLS has one audio track, and Windows may not decode this one: the server converts it.
            Restart(audio: stream.Index);
        }
    }

    // ----- subtitles -----

    public IReadOnlyList<SubtitleTrack> Subtitles => Source?.Subtitles ?? [];

    public void ChooseSubtitle(SubtitleTrack? track)
    {
        // Remembered for the user: forced subtitles show anyway, so picking one means off.
        var preference = track == null || track.Forced ? null : track.Language ?? "und";
        Background(() => api.SetSubtitleLanguage(preference));
        var current = Subtitles.FirstOrDefault(s => s.Id == SubtitleId);
        if (current is { IsText: false } || track is { IsText: false })
        {
            // Burned-in subtitles need a new transcode.
            Restart(subtitle: track?.Id ?? "none");
        }
        else
        {
            ShowSubtitle(track?.Id);
        }
    }

    void ShowSubtitle(string? id)
    {
        subtitleRun?.Cancel();
        Cues = null;
        SubtitleId = id;
        Update();
        var track = Subtitles.FirstOrDefault(s => s.Id == id);
        if (track is not { IsText: true, Url: { } url }) return;
        subtitleRun = CancellationTokenSource.CreateLinkedTokenSource(life.Token);
        _ = LoadCues(api.Url(VttPath(url)), Position, subtitleRun.Token);
        AutoSync(track);
    }

    /// <summary>Embedded tracks of large files are read a while; the cues found so far show meanwhile.</summary>
    async Task LoadCues(Uri url, double at, CancellationToken ct)
    {
        var separator = url.Query.Length > 0 ? "&" : "?";
        var target = new Uri(url + separator + "at=" + (long)Math.Max(0, at));
        int polls = 0, failures = 0;
        var loadingShown = false;
        var started = DateTime.UtcNow;
        try
        {
            while (!ct.IsCancellationRequested)
            {
                string text;
                bool partial;
                try
                {
                    (text, partial) = await api.SubtitleText(target, ct);
                }
                catch (ApiException)
                {
                    if (++failures < 3)
                    {
                        await Task.Delay(2000 * failures, ct);
                        continue;
                    }
                    ShowNotice("Subtitles couldn't be loaded");
                    return;
                }
                failures = 0;
                var index = new CueIndex(WebVtt.Parse(text));
                if (ct.IsCancellationRequested) return;
                Cues = index;
                if (index.Count > 0 || !partial)
                {
                    if (loadingShown && Notice == "Loading subtitles…") Notice = null;
                }
                else if (!loadingShown && DateTime.UtcNow - started > TimeSpan.FromMilliseconds(1500))
                {
                    loadingShown = true;
                    Notice = "Loading subtitles…";
                }
                Update();
                if (!partial) return;
                await Task.Delay(PartialPollMs[Math.Min(polls++, PartialPollMs.Length - 1)], ct);
            }
        }
        catch (OperationCanceledException)
        {
        }
    }

    /// <summary>A subtitle file shown the first time is synced to the speech by the server.</summary>
    void AutoSync(SubtitleTrack track)
    {
        if (Source is not { } session) return;
        if (!track.IsText || !track.External || Timings.ContainsKey(track.Id) || !autoSynced.Add(track.Id)) return;
        _ = AutoSyncRun(session, track, life.Token);
    }

    async Task AutoSyncRun(PlayResponse session, SubtitleTrack track, CancellationToken ct)
    {
        SubtitleSyncResult result;
        try
        {
            result = await api.SyncSubtitles(ItemId, new SubtitleSyncRequest(session.SessionId, track.Id, true, AudioIndex), ct);
        }
        catch (Exception e) when (e is ApiException or OperationCanceledException)
        {
            return;
        }
        if (result.Timing is not { } timing) return;
        // A change made meanwhile wins.
        KeepTiming(track.Id, timing);
        Update();
        if (SubtitleId != track.Id) return;
        if (result.Result == "synced") ShowNotice("Subtitles synced to the speech");
        else if (result.Result == "unsure" && !track.Forced)
            ShowNotice("These subtitles don't match the speech. They may be for another episode or version.", 8000);
    }

    void ShowNotice(string text, int ms = 4000)
    {
        noticeRun?.Cancel();
        noticeRun = CancellationTokenSource.CreateLinkedTokenSource(life.Token);
        var ct = noticeRun.Token;
        Notice = text;
        Update();
        _ = Hide();

        async Task Hide()
        {
            try
            {
                await Task.Delay(ms, ct);
            }
            catch (OperationCanceledException)
            {
                return;
            }
            Notice = null;
            Update();
        }
    }

    void KeepTiming(string id, SubtitleTiming timing) => Timings.TryAdd(id, timing);

    // ----- timing set by hand, and syncing on request -----

    /// <summary>The shown track, when it is one the app draws (only those can be moved).</summary>
    public SubtitleTrack? TimedTrack => Subtitles.FirstOrDefault(s => s.Id == SubtitleId && s.IsText);

    /// <summary>Moves the shown subtitles <paramref name="delta"/> seconds later (negative: earlier).</summary>
    public void ShiftSubtitles(double delta)
    {
        if (TimedTrack is not { } track) return;
        var current = Timings.GetValueOrDefault(track.Id) ?? new SubtitleTiming();
        var offset = Math.Round((current.Offset + delta) * 1000) / 1000.0;
        SyncMessage = null;
        SetTiming(track.Id, current with { Offset = offset, Manual = true });
    }

    /// <summary>Back to the times in the subtitle file.</summary>
    public void ResetSubtitleTiming()
    {
        if (TimedTrack is not { } track) return;
        SyncMessage = null;
        SetTiming(track.Id, new SubtitleTiming { Offset = 0, Speed = 1, Manual = true, Sync = Timings.GetValueOrDefault(track.Id)?.Sync });
    }

    void SetTiming(string id, SubtitleTiming timing)
    {
        Timings[id] = timing;
        Update();
        if (Source is not { } session) return;
        var item = ItemId;
        // Saved for everyone once the presses stop, even if the player closes meanwhile.
        timingSave?.Cancel();
        timingSave = new CancellationTokenSource();
        var ct = timingSave.Token;
        Background(async () =>
        {
            await Task.Delay(TimingSaveMs, ct);
            await api.SetSubtitleTiming(item, new SubtitleTimingUpdate(session.SessionId, id, timing.Offset, timing.Speed));
        });
    }

    /// <summary>Has the server find where people speak and move the shown subtitles to match.</summary>
    public async Task SyncSubtitles()
    {
        if (Syncing || TimedTrack is not { } track || Source is not { } session) return;
        timingSave?.Cancel();
        Syncing = true;
        SyncMessage = "Listening to the audio. This can take a minute.";
        Update();
        SubtitleSyncResult result;
        try
        {
            result = await api.SyncSubtitles(ItemId, new SubtitleSyncRequest(session.SessionId, track.Id, false, AudioIndex), life.Token);
        }
        catch (OperationCanceledException)
        {
            return;
        }
        catch (ApiException e)
        {
            Syncing = false;
            SyncMessage = e.Message;
            Update();
            return;
        }
        if (result.Timing != null) Timings[track.Id] = result.Timing;
        Syncing = false;
        SyncMessage = result.Result switch
        {
            "synced" => $"Synced to the speech: {Timing.Describe(result.Timing).ToLowerInvariant()}.",
            "in_sync" => "These subtitles already match the speech.",
            _ => "These subtitles don't clearly match the speech, so the timing wasn't changed. They may be for another version of the video.",
        };
        Update();
    }

    public void ClearSyncMessage()
    {
        if (Syncing) return;
        SyncMessage = null;
        Update();
    }

    // ----- subtitles found online -----

    /// <summary>Whether the server can search subtitle sites.</summary>
    public bool CanSearchOnline => Source?.OnlineSubtitles == true;

    /// <summary>A downloaded subtitle joins the list and is shown straight away.</summary>
    public void AddDownloaded(SubtitleDownload result)
    {
        if (result.Subtitles is not { } tracks || result.TrackId is not { } id || Source == null) return;
        Source = Source with { Subtitles = tracks };
        // A new download replaces an earlier one with the same name.
        Timings.Remove(id);
        autoSynced.Remove(id);
        foreach (var track in tracks)
        {
            if (track.Id != id && track.Timing != null) KeepTiming(track.Id, track.Timing);
        }
        ChooseSubtitle(tracks.FirstOrDefault(t => t.Id == id));
    }

    /// <summary>The cues to show at video time <paramref name="at"/>, with the shown track's timing.</summary>
    public List<Cue> CuesAt(double at)
    {
        if (Cues == null || SubtitleId == null) return [];
        return Cues.At(Timings.GetValueOrDefault(SubtitleId).CueTime(at));
    }

    // ----- progress -----

    async Task ReportLoop(CancellationToken ct)
    {
        try
        {
            while (true)
            {
                await Task.Delay(ProgressEveryMs, ct);
                if (player.IsPlaying) Report();
            }
        }
        catch (OperationCanceledException)
        {
        }
    }

    public void Report(bool force = false) => _ = ReportTask(force);

    Task ReportTask(bool force)
    {
        if (Source == null) return Task.CompletedTask;
        var duration = Duration;
        var at = skippedToEnd && duration != null ? duration.Value : Position;
        if (!force && Math.Abs(at - lastReported) < 1) return Task.CompletedTask;
        if (at <= 0 && !Ended) return Task.CompletedTask;
        lastReported = at;
        var id = ItemId;
        return Background(() => api.Progress(id, at, duration));
    }

    Task StopSession(string sessionId) => Background(() => api.StopPlayback(sessionId));

    /// <summary>Leaving the player: saves where the user is and ends the server session.</summary>
    /// <remarks>The returned task ends once the server has the last report (or gave up), for an app that is closing.</remarks>
    public Task Release()
    {
        if (released) return Task.CompletedTask;
        var report = ReportTask(force: true);
        released = true;
        var stop = Source != null ? StopSession(Source.SessionId) : Task.CompletedTask;
        life.Cancel();
        player.Stop();
        return Task.WhenAll(report, stop);
    }

    // ----- the player's events -----

    public void OnPlayingChanged(bool playing)
    {
        if (IsPlaying == playing) return;
        IsPlaying = playing;
        if (playing)
        {
            Buffering = false;
            Ended = false;
        }
        else
        {
            Report(force: true);
        }
        Update();
    }

    public void OnBuffering(bool buffering)
    {
        if (Buffering == buffering) return;
        Buffering = buffering;
        Update();
    }

    /// <summary>The stream opened: play the audio track the server chose (players pick by the system language).</summary>
    public void OnOpened()
    {
        Buffering = false;
        if (!audioAligned && Source is { IsHls: false } current)
        {
            audioAligned = true;
            var ordinal = current.AudioStreams.FindIndex(s => s.Index == current.SelectedAudio);
            if (ordinal > 0 && PlayerHasAudioTracks && !player.SelectAudioTrack(ordinal)) Restart(audio: current.SelectedAudio);
        }
        Update();
    }

    public void OnEnded()
    {
        Ended = true;
        IsPlaying = false;
        // The whole way through: the server marks it watched.
        if (Duration is { } total)
        {
            lastReported = total;
            var id = ItemId;
            Background(() => api.Progress(id, total, total));
        }
        Update();
    }

    public void OnFailed(string reason)
    {
        if (Source is { } current && !triedTranscode && (!current.IsHls || current.CopyVideo || current.CopyAudio))
        {
            // Direct play or a copied stream failed on this PC: convert everything.
            triedTranscode = true;
            Restart();
            return;
        }
        Buffering = false;
        Error = $"This video couldn't be played ({reason}).";
        Update();
    }

    /// <summary>Tries again after an error, from where it stopped.</summary>
    public void Retry() => Restart();

    /// <summary>The WebVTT version of a text track (ASS tracks are offered as .ass).</summary>
    public static string VttPath(string url)
    {
        var q = url.IndexOf('?');
        var path = q >= 0 ? url[..q] : url;
        var query = q >= 0 ? url[(q + 1)..] : "";
        var dot = path.LastIndexOf('.');
        var slash = path.LastIndexOf('/');
        var vtt = dot > slash ? path[..dot] + ".vtt" : path + ".vtt";
        return query.Length == 0 ? vtt : $"{vtt}?{query}";
    }
}

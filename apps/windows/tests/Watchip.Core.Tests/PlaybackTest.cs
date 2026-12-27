using Watchip.Core;

namespace Watchip.Core.Tests;

/// <summary>A player that only records what it was asked to do.</summary>
sealed class FakePlayer : IVideoPlayer
{
    public List<(Uri Url, bool Hls, double Start)> Opened { get; } = [];
    public double Position { get; set; }
    public double? Duration { get; set; }
    public bool IsPlaying { get; set; }
    public int AudioTrackCount { get; set; }
    public int? SelectedAudio { get; private set; }
    public bool Stopped { get; private set; }

    public void Open(Uri url, bool hls, double start)
    {
        Opened.Add((url, hls, start));
        Position = start;
    }

    public void Play() => IsPlaying = true;
    public void Pause() => IsPlaying = false;
    public void Seek(double seconds) => Position = seconds;

    public bool SelectAudioTrack(int ordinal)
    {
        SelectedAudio = ordinal;
        return true;
    }

    public void Stop() => Stopped = true;
}

/// <summary>
/// The player's logic against a running server (see <see cref="LiveServerTest"/>
/// for what it needs). Skipped unless WATCHIP_TEST_SERVER is set.
/// </summary>
[TestClass]
public sealed class PlaybackTest
{
    static readonly string? Address = Environment.GetEnvironmentVariable("WATCHIP_TEST_SERVER");

    static async Task Until(Func<bool> condition, string what)
    {
        for (var i = 0; i < 100 && !condition(); i++) await Task.Delay(100);
        Assert.IsTrue(condition(), what);
    }

    [TestMethod]
    public async Task PlaysAMovieAndSwitchesTracks()
    {
        if (Address == null) Assert.Inconclusive("WATCHIP_TEST_SERVER isn't set");
        var http = new HttpClient();
        var found = ((Connection.Ok)await new Connector().ConnectAsync(Address)).Found;
        var login = await new WatchipApi(http, found.Base, null).Login(
            Environment.GetEnvironmentVariable("WATCHIP_TEST_USER") ?? "filip",
            Environment.GetEnvironmentVariable("WATCHIP_TEST_PASSWORD") ?? "secret123", "Windows PC");
        var api = new WatchipApi(http, found.Base, login.Token);
        var movies = (await api.Libraries()).First(l => l.Kind == "movies");
        var movie = (await api.LibraryItems(movies.Id, "title", 0, 10)).Items.First(i => i.Kind == "movie");
        await api.SetWatched(movie.Id, false);

        var player = new FakePlayer { AudioTrackCount = 2 };
        var playback = new Playback(api, player, () => CapabilityRules.Build(["h264"], ["aac"]));
        playback.Load(movie.Id, 12);
        await Until(() => player.Opened.Count == 1, "the stream opens");
        Assert.IsFalse(player.Opened[0].Hls);
        Assert.AreEqual(12, player.Opened[0].Start);
        playback.OnOpened();
        playback.OnPlayingChanged(true);
        await Until(() => playback.Detail != null, "the item's details load");

        // A second audio track, in a file played directly, is switched by the player.
        var second = playback.AudioStreams[1];
        playback.ChooseAudio(second);
        Assert.AreEqual(1, player.SelectedAudio);
        Assert.AreEqual(second.Index, playback.AudioIndex);
        Assert.AreEqual(1, player.Opened.Count);

        // Text subtitles load as cues, with their timing.
        var track = playback.Subtitles.First(s => s.IsText);
        playback.ChooseSubtitle(track);
        await Until(() => playback.Cues?.Count > 0, "the cues load");
        // The server syncs a subtitle file to the speech the first time it is
        // shown; this file has none, so whatever it finds is set back to zero.
        playback.ResetSubtitleTiming();
        Assert.AreEqual("Hello there", playback.CuesAt(2).Single().Lines[0].Text);
        playback.ShiftSubtitles(1);
        Assert.AreEqual(1, playback.Timings[track.Id].Offset);
        Assert.AreEqual(0, playback.CuesAt(1.5).Count);
        playback.ResetSubtitleTiming();

        // A failure on a file played directly asks the server to convert it.
        playback.OnFailed("decoder");
        await Until(() => player.Opened.Count == 2, "the converted stream opens");
        Assert.IsTrue(player.Opened[1].Hls);
        Assert.IsNull(playback.Error);

        // Skip to the end saves it as watched.
        player.Position = 20;
        playback.SkipToEnd();
        await Task.Delay(500);
        await playback.Release();
        Assert.IsTrue(player.Stopped);
        Assert.IsTrue((await api.Item(movie.Id)).Item.Watch?.Watched == true);
        await api.SetWatched(movie.Id, false);
        await api.SetSubtitleLanguage(null);
    }
}

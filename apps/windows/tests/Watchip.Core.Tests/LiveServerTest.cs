using Watchip.Core;

namespace Watchip.Core.Tests;

/// <summary>
/// The app's API code against a running Watchip server. Skipped unless
/// WATCHIP_TEST_SERVER is set:
///
///     WATCHIP_TEST_SERVER=127.0.0.1:8460 WATCHIP_TEST_USER=filip \
///     WATCHIP_TEST_PASSWORD=secret123 dotnet test --filter LiveServerTest
///
/// The server needs a movie library with a movie that has an H.264/AAC MKV
/// file with two audio tracks and a text subtitle, and a show library with
/// a show of at least two episodes. It changes that user's watch state and
/// preferences. With a subtitle site set up on the server, it also
/// downloads a subtitle next to the movie.
/// </summary>
[TestClass]
public sealed class LiveServerTest
{
    static readonly string? Address = Environment.GetEnvironmentVariable("WATCHIP_TEST_SERVER");
    static readonly HttpClient Http = new();

    [TestMethod]
    public async Task AppTalksToARealServer()
    {
        if (Address == null) Assert.Inconclusive("WATCHIP_TEST_SERVER isn't set");

        // Connecting as the server picker does.
        var connector = new Connector();
        var connection = await connector.ConnectAsync(Address);
        Assert.IsInstanceOfType<Connection.Ok>(connection, connection.ToString());
        var found = ((Connection.Ok)connection).Found;
        Assert.AreEqual("watchip", found.Info.Product);
        Assert.AreEqual(36, found.Info.Id?.Length);
        Assert.IsFalse(found.TooNew);
        var nothing = await connector.ConnectAsync("127.0.0.1:1");
        Assert.IsInstanceOfType<Connection.Failed>(nothing);
        StringAssert.StartsWith(((Connection.Failed)nothing).Message, "Couldn't reach 127.0.0.1");

        // Signing in with a password.
        var anonymous = new WatchipApi(Http, found.Base, null);
        var login = await anonymous.Login(
            Environment.GetEnvironmentVariable("WATCHIP_TEST_USER") ?? "filip",
            Environment.GetEnvironmentVariable("WATCHIP_TEST_PASSWORD") ?? "secret123",
            "Windows PC");
        var revoked = false;
        var api = new WatchipApi(Http, found.Base, login.Token, () => revoked = true);
        Assert.AreEqual(login.User.Username, (await api.Me()).Username);

        // Browsing.
        var home = await api.Home();
        var libraries = await api.Libraries();
        Assert.IsTrue(libraries.Count > 0);
        CollectionAssert.AreEquivalent(libraries.Select(l => l.Id).ToList(), home.Libraries.Select(l => l.Library.Id).ToList());
        var movies = libraries.First(l => l.Kind == "movies");
        var shows = libraries.First(l => l.Kind == "shows");
        var movieItems = await api.LibraryItems(movies.Id, "added", 0, 100);
        Assert.AreEqual(movieItems.Items.Count, movieItems.Total);
        var movie = movieItems.Items.First(i => i.Kind == "movie");
        var show = (await api.LibraryItems(shows.Id, "title", 0, 100)).Items.First(i => i.Kind == "show");
        Assert.IsTrue((show.Episodes?.Total ?? 0) >= 2);
        var seasons = await api.Children(show.Id);
        var episodes = await api.Children(seasons.First(s => s.Kind == "season").Id);
        Assert.IsTrue(episodes.Count >= 2);
        var first = await api.Item(episodes[0].Id);
        Assert.AreEqual("episode", first.Item.Kind);
        Assert.AreEqual(episodes[1].Id, first.NextEpisode?.Id);
        Assert.IsTrue(first.Files.Count > 0);
        Assert.IsTrue((await api.Search(movie.Title)).Any(i => i.Id == movie.Id));

        // Direct play, as a PC that plays H.264 and AAC.
        var capabilities = CapabilityRules.Build(["h264"], ["aac"]);
        var detail = await api.Item(movie.Id);
        var file = detail.Files[0];
        Assert.IsTrue(file.Streams.Count(s => s.Kind == "audio") >= 2);
        var direct = await api.Play(movie.Id, new PlayRequest { Capabilities = capabilities, Subtitle = "none" });
        Assert.AreEqual("direct", direct.Method);
        Assert.AreEqual(file.Id, direct.File.Id);
        Assert.IsTrue(direct.AudioStreams.Count >= 2);
        Assert.AreEqual(200, await Fetch(api, direct.Url, range: true));

        // The text subtitle as WebVTT, the way the player loads it.
        var track = direct.Subtitles.First(s => s.IsText);
        var (vtt, partial) = await api.SubtitleText(api.Url(Playback.VttPath(track.Url!)));
        Assert.IsFalse(partial);
        Assert.IsTrue(WebVtt.Parse(vtt).Count > 0, vtt);

        // Timing set in the player is kept for the file and comes back with the next session.
        var moved = await api.SetSubtitleTiming(movie.Id, new SubtitleTimingUpdate(direct.SessionId, track.Id, 1.5, null));
        Assert.AreEqual(1.5, moved.Offset, 1e-9);
        Assert.IsTrue(moved.Manual);
        await api.StopPlayback(direct.SessionId);
        var again = await api.Play(movie.Id, new PlayRequest { Capabilities = capabilities, Subtitle = "none" });
        Assert.AreEqual(1.5, again.Subtitles.First(s => s.Id == track.Id).Timing?.Offset ?? 0, 1e-9);
        await api.SetSubtitleTiming(movie.Id, new SubtitleTimingUpdate(again.SessionId, track.Id, 0, 1));
        // Syncing to the speech answers, even for a video with only tones in it.
        try
        {
            var sync = await api.SyncSubtitles(movie.Id, new SubtitleSyncRequest(again.SessionId, track.Id, false, null));
            CollectionAssert.Contains(new[] { "synced", "in_sync", "unsure" }, sync.Result);
        }
        catch (ApiException e) when (e.Status == 503)
        {
        }

        // Subtitles from the subtitle sites, when the server has one set up
        // and can reach it (the test server in CI points them nowhere).
        if (again.OnlineSubtitles)
        {
            OnlineSubtitleSearch? search = null;
            try
            {
                search = await api.SearchSubtitles(movie.Id, null, file.Id);
            }
            catch (ApiException e) when (e.Status == 503)
            {
            }
            if (search?.Candidates.FirstOrDefault() is { } candidate)
            {
                var downloaded = await api.DownloadSubtitle(movie.Id, candidate, file.Id, again.SessionId);
                var added = downloaded.Subtitles!.First(s => s.Id == downloaded.TrackId);
                Assert.IsTrue(added.External && added.IsText);
            }
        }
        else
        {
            var error = await Assert.ThrowsExactlyAsync<ApiException>(() => api.SearchSubtitles(movie.Id, null, file.Id));
            Assert.AreEqual(503, error.Status);
        }
        await api.StopPlayback(again.SessionId);

        // A second audio track makes it HLS, with the video copied.
        var second = direct.AudioStreams[1].Index;
        var hls = await api.Play(movie.Id, new PlayRequest { Capabilities = capabilities, AudioStream = second, Subtitle = "none" });
        Assert.IsTrue(hls.IsHls);
        Assert.AreEqual(second, hls.SelectedAudio);
        Assert.AreEqual(200, await Fetch(api, hls.Url));
        await api.StopPlayback(hls.SessionId);

        // Progress (past the 30 s the server ignores) shows up under Continue
        // watching, and resumes. The test movie must be longer than 45 s.
        await api.Progress(movie.Id, 40, direct.DurationSecs);
        Assert.IsTrue((await api.Home()).ContinueWatching.Any(i => i.Id == movie.Id));
        var resumed = await api.Play(movie.Id, new PlayRequest { Capabilities = capabilities, Subtitle = "none" });
        Assert.AreEqual(40, resumed.ResumeSecs ?? 0, 1);
        await api.StopPlayback(resumed.SessionId);
        Assert.IsTrue((await api.SetWatched(movie.Id, true)).Watch?.Watched == true);
        Assert.IsFalse((await api.SetWatched(movie.Id, false)).Watch?.Watched == true);

        // Preferences.
        Assert.IsFalse((await api.SetAutoplay(false)).AutoplayNext);
        Assert.IsTrue((await api.SetAutoplay(true)).AutoplayNext);
        await api.SetSubtitleLanguage("eng");
        Assert.AreEqual("eng", (await api.Preferences()).SubtitleLanguage);
        await api.SetSubtitleLanguage(null);
        Assert.IsNull((await api.Preferences()).SubtitleLanguage);

        // Signing a TV in with a code, approved from this PC.
        var code = await anonymous.StartCodeSignIn("LG TV");
        Assert.AreEqual("pending", (await anonymous.PollCodeSignIn(code.Secret)).Status);
        Assert.AreEqual("LG TV", (await api.ApproveCode(code.Code)).DeviceName);
        var approved = await anonymous.PollCodeSignIn(code.Secret);
        Assert.AreEqual("approved", approved.Status);
        var tv = new WatchipApi(Http, found.Base, approved.Token);
        Assert.AreEqual(login.User.Username, (await tv.Me()).Username);

        // A signed-out token is reported as revoked.
        await api.Logout();
        var unauthorized = await Assert.ThrowsExactlyAsync<ApiException>(() => api.Me());
        Assert.IsTrue(unauthorized.Unauthorized);
        Assert.IsTrue(revoked);
        Assert.IsNotNull(await tv.Me());
        await tv.Logout();
    }

    static async Task<int> Fetch(WatchipApi api, string path, bool range = false)
    {
        using var request = new HttpRequestMessage(HttpMethod.Get, api.Url(path));
        if (range) request.Headers.Range = new System.Net.Http.Headers.RangeHeaderValue(0, 1023);
        using var response = await Http.SendAsync(request);
        return (int)response.StatusCode == 206 ? 200 : (int)response.StatusCode;
    }
}

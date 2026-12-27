using System.Text.Json;
using Watchip.Core;

namespace Watchip.Core.Tests;

[TestClass]
public sealed class ModelsTest
{
    [TestMethod]
    public void ReadsAPlayResponse()
    {
        const string json = """
            {"session_id":"s1","method":"hls","url":"/api/play/s1/master.m3u8","duration_secs":1400.5,
             "resume_secs":null,"reasons":["audio dts isn't supported"],"copy_video":true,"copy_audio":false,
             "file":{"id":7,"file_name":"a.mkv","size":10,"container":"mkv","streams":[]},
             "audio_streams":[{"index":1,"kind":"audio","codec":"dts","language":"eng","channels":6,"default":true}],
             "selected_audio":1,
             "subtitles":[{"id":"e2","codec":"subrip","format":"text","language":"swe","url":"/api/play/s1/subtitles/e2.vtt","timing":{"offset":1.5,"speed":1,"manual":false}}],
             "subtitle":"e2","online_subtitles":true,
             "markers":[{"kind":"intro","start_secs":10,"end_secs":70,"at_end":false,"source":"chapters"}],
             "something_new":{"x":1}}
            """;
        var play = JsonSerializer.Deserialize(json, ApiJson.Default.PlayResponse)!;
        Assert.IsTrue(play.IsHls);
        Assert.AreEqual(1400.5, play.DurationSecs);
        Assert.IsTrue(play.CopyVideo);
        Assert.AreEqual("dts", play.AudioStreams[0].Codec);
        Assert.IsTrue(play.AudioStreams[0].Default);
        Assert.AreEqual(1.5, play.Subtitles[0].Timing!.Offset);
        Assert.IsTrue(play.Markers[0].IsIntro);
    }

    [TestMethod]
    public void WritesAPlayRequestTheServerReads()
    {
        var request = new PlayRequest
        {
            Capabilities = CapabilityRules.Build(["h264", "hevc", "vp9"], ["aac", "ac3", "opus"]),
            AudioStream = 2,
        };
        var json = JsonSerializer.Serialize(request, ApiJson.Default.PlayRequest);
        StringAssert.Contains(json, "\"h264_10bit\":false");
        StringAssert.Contains(json, "\"hls_video_codecs\":[\"h264\",\"hevc\"]");
        StringAssert.Contains(json, "\"hls_audio_codecs\":[\"aac\"]");
        StringAssert.Contains(json, "\"containers\":[\"mp4\",\"mov\",\"mkv\",\"webm\",\"ts\"]");
        StringAssert.Contains(json, "\"audio_stream\":2");
        StringAssert.Contains(json, "\"force_transcode\":false");
        Assert.IsFalse(json.Contains("\"subtitle\""), "a subtitle left out lets the user's language decide");
    }

    [TestMethod]
    public void MapsDecoderSubtypes()
    {
        var names = CapabilityRules.Names(["{34363248-0000-0010-8000-00aa00389b71}", "{00001610-0000-0010-8000-00AA00389B71}", "{deadbeef-0000-0010-8000-00AA00389B71}"],
            CapabilityRules.VideoSubtypes).ToList();
        CollectionAssert.AreEqual(new[] { "h264" }, names);
    }

    [TestMethod]
    public void ReadsOnlineSubtitleResults()
    {
        const string json = """
            {"language":"swe","languages":["swe","eng"],"providers":[{"key":"opensubtitles","name":"OpenSubtitles.com"}],
             "results":[{"provider":"opensubtitles","id":123,"release":"Show.S01E01","hash_match":true,"downloads":12345}],"errors":[]}
            """;
        var search = JsonSerializer.Deserialize(json, ApiJson.Default.OnlineSubtitleSearch)!;
        var first = search.Candidates.Single();
        Assert.AreEqual("123", first.Id);
        Assert.IsTrue(first.HashMatch);
        Assert.AreEqual(12345L, first.Downloads);
        StringAssert.StartsWith(first.Details(), "Made for this file · ");
        StringAssert.EndsWith(first.Details(), " downloads · OpenSubtitles");
    }

    [TestMethod]
    public void FormatsLikeTheOtherApps()
    {
        var episode = new Item { Kind = "episode", Title = "Pilot", SeasonNumber = 1, EpisodeNumber = 2 };
        Assert.AreEqual("S1 · E2 · Pilot", Format.EpisodeTitle(episode));
        Assert.AreEqual("Special 3", Format.EpisodeCode(episode with { SeasonNumber = 0, EpisodeNumber = 3 }));
        Assert.AreEqual("1:02:03", Format.Time(3723.9));
        Assert.AreEqual("2:03", Format.Time(123));
        Assert.AreEqual("1 h 52 min", Format.Runtime(112));
        Assert.AreEqual("K7M 4QX", Format.Code("K7M4QX"));
        Assert.AreEqual(0.5, Format.ProgressFraction(new Item { Watch = new WatchState { PositionSecs = 30, DurationSecs = 60 } }));
        Assert.IsNull(Format.ProgressFraction(new Item { Watch = new WatchState { PositionSecs = 30, DurationSecs = 60, Watched = true } }));
    }
}

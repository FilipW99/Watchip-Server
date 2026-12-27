using System.Globalization;
using Watchip.Core;

namespace Watchip.Core.Tests;

[TestClass]
public sealed class SubtitlesTest
{
    const string Sample = """
        WEBVTT

        1
        00:00:01.000 --> 00:00:04.000 line:90%
        <i>Hello</i> &amp; <b>welcome</b>
        <v Bob>Second line</v>

        00:05.500 --> 00:07.000
        Short form

        00:00:08.000 --> 00:00:06.000
        Ends before it starts

        00:01:00.000 --> 00:01:30.000
        Long

        00:01:10.000 --> 00:01:12.000
        Overlapping
        """;

    [TestMethod]
    public void ParsesCuesWithStyles()
    {
        var cues = WebVtt.Parse(Sample);
        Assert.AreEqual(4, cues.Count);
        Assert.AreEqual(1.0, cues[0].Start);
        Assert.AreEqual(4.0, cues[0].End);
        var first = cues[0].Lines[0].Runs;
        Assert.AreEqual(new Run("Hello", Italic: true), first[0]);
        Assert.AreEqual(new Run(" & "), first[1]);
        Assert.AreEqual(new Run("welcome", Bold: true), first[2]);
        Assert.AreEqual("Second line", cues[0].Lines[1].Text);
        Assert.AreEqual(5.5, cues[1].Start);
    }

    [TestMethod]
    public void FindsOverlappingCues()
    {
        var index = new CueIndex(WebVtt.Parse(Sample));
        Assert.AreEqual(0, index.At(0.5).Count);
        Assert.AreEqual("Short form", index.At(6).Single().Lines[0].Text);
        CollectionAssert.AreEqual(new[] { "Long", "Overlapping" }, index.At(71).Select(c => c.Lines[0].Text).ToArray());
        Assert.AreEqual("Long", index.At(80).Single().Lines[0].Text);
        Assert.AreEqual(0, index.At(90).Count);
    }

    [TestMethod]
    public void TimingMovesCues()
    {
        var timing = new SubtitleTiming { Offset = 2, Speed = 1 };
        Assert.AreEqual(3.0, timing.CueTime(5));
        Assert.AreEqual(5.0, ((SubtitleTiming?)null).CueTime(5));
        Assert.AreEqual("As in the subtitle file", Timing.Describe(null));
        Assert.AreEqual("Shown 2 seconds later", Timing.Describe(timing));
        Assert.AreEqual("Shown 1 second earlier", Timing.Describe(new SubtitleTiming { Offset = -1 }));
        Assert.AreEqual("Shown matched to the video's frame rate and 0.5 seconds later",
            Timing.Describe(new SubtitleTiming { Offset = 0.5, Speed = 1.04 }));
    }

    [TestMethod]
    public void LabelsTracks()
    {
        CultureInfo.CurrentUICulture = CultureInfo.GetCultureInfo("en-US");
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("en-US");
        Assert.AreEqual("English (Forced, File) · SRT",
            new SubtitleTrack { Codec = "subrip", Format = "text", Language = "eng", Forced = true, External = true }.Label());
        Assert.AreEqual("Commentary · PGS", new SubtitleTrack { Codec = "hdmv_pgs_subtitle", Format = "image", Title = "Commentary" }.Label());
        Assert.AreEqual("Swedish", SubtitleLabels.LanguageName("swe"));
        Assert.AreEqual("German", SubtitleLabels.LanguageName("ger"));
        Assert.AreEqual("French", SubtitleLabels.LanguageName("fr"));
        Assert.AreEqual("Unknown language", SubtitleLabels.LanguageName("und"));
        Assert.AreEqual("qqq", SubtitleLabels.LanguageName("qqq"));
        Assert.AreEqual("English · AC3 5.1", SubtitleLabels.AudioLabel(new StreamInfo { Index = 1, Language = "eng", Codec = "ac3", Channels = 6 }));
    }
}

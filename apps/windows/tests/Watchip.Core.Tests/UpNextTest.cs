using Watchip.Core;

namespace Watchip.Core.Tests;

[TestClass]
public sealed class UpNextTest
{
    static readonly Marker Intro = new() { Kind = "intro", StartSecs = 60, EndSecs = 150 };
    static readonly Marker Credits = new() { Kind = "credits", StartSecs = 1300, EndSecs = 1390, AtEnd = true };
    static readonly Marker MidCredits = new() { Kind = "credits", StartSecs = 1200, EndSecs = 1260 };

    [TestMethod]
    public void WithoutCreditsTheCardShowsInTheLastHalfMinute()
    {
        var input = new UpNextInput { Duration = 1400, HasNext = true };
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 1360 }).CardShown);
        var state = UpNext.Evaluate(input with { Position = 1371 });
        Assert.IsTrue(state.CardShown);
        Assert.IsNull(state.PlayAt);
        Assert.IsFalse(state.CountingDown);
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 1371, Cancelled = true }).CardShown);
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 1371, HasNext = false }).CardShown);
    }

    [TestMethod]
    public void ShortVideosUseFivePercent()
    {
        var input = new UpNextInput { Duration = 200, HasNext = true };
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 189 }).CardShown);
        Assert.IsTrue(UpNext.Evaluate(input with { Position = 191 }).CardShown);
    }

    [TestMethod]
    public void CreditsStartTheCountdown()
    {
        var input = new UpNextInput { Duration = 1400, HasNext = true, Markers = [Intro, Credits] };
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 1299 }).CardShown);
        var state = UpNext.Evaluate(input with { Position = 1301 });
        Assert.IsTrue(state.CardShown);
        Assert.IsTrue(state.CountingDown);
        Assert.AreEqual(1311.0, state.PlayAt);
        // A jump into the credits counts from where the card appeared.
        Assert.AreEqual(1360.0, UpNext.Evaluate(input with { Position = 1350, CountdownFrom = 1350 }).PlayAt);
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 1301, WatchingCredits = true }).CardShown);
        Assert.IsTrue(UpNext.Evaluate(input with { Position = 1400, WatchingCredits = true, Ended = true }).CardShown);
        Assert.IsFalse(UpNext.Evaluate(input with { Position = 1301, Autoplay = false }).CountingDown);
    }

    [TestMethod]
    public void SkipButtonDuringIntroAndCreditsWithAScene()
    {
        var input = new UpNextInput { Duration = 1400, Markers = [Intro, MidCredits, Credits] };
        Assert.IsNull(UpNext.Evaluate(input with { Position = 59 }).Skippable);
        Assert.AreEqual(Intro, UpNext.Evaluate(input with { Position = 61 }).Skippable);
        Assert.IsNull(UpNext.Evaluate(input with { Position = 149.5 }).Skippable);
        Assert.AreEqual(MidCredits, UpNext.Evaluate(input with { Position = 1210 }).Skippable);
        // Credits that lead to the next episode get the card, not a Skip button.
        Assert.IsNull(UpNext.Evaluate(input with { Position = 1310 }).Skippable);
    }
}

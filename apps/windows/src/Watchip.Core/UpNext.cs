namespace Watchip.Core;

/// <summary>What the player knows when deciding about Up next and Skip intro.</summary>
public sealed record UpNextInput
{
    public double Position { get; init; }
    public double? Duration { get; init; }
    public IReadOnlyList<Marker> Markers { get; init; } = [];
    public bool HasNext { get; init; }
    public bool Ended { get; init; }
    public bool Error { get; init; }
    /// <summary>Cancel pressed on the card (no end credits known).</summary>
    public bool Cancelled { get; init; }
    /// <summary>"Watch credits": the card stays hidden until the episode ends.</summary>
    public bool WatchingCredits { get; init; }
    /// <summary>Where the countdown at the credits started: where the card appeared.</summary>
    public double? CountdownFrom { get; init; }
    public bool Autoplay { get; init; } = true;
    public bool StillWatching { get; init; }
    /// <summary>A marker whose Skip button was pressed, hidden while the seek takes effect.</summary>
    public Marker? Skipped { get; init; }
}

/// <summary>What the player shows, from <see cref="UpNext.Evaluate"/>.</summary>
public sealed record UpNextState
{
    /// <summary>End credits that lead to the next episode, if the server found them.</summary>
    public Marker? Credits { get; init; }
    /// <summary>In the credits, or in the last half minute without them.</summary>
    public bool NearEnd { get; init; }
    public bool CardShown { get; init; }
    /// <summary>With the credits known: when the next episode starts.</summary>
    public double? PlayAt { get; init; }
    public bool CountingDown { get; init; }
    /// <summary>The intro or credits the Skip button would skip.</summary>
    public Marker? Skippable { get; init; }
}

/// <summary>
/// When the player offers the next episode and when it shows Skip intro,
/// as in the other apps (web/src/pages/Player.tsx): with the end credits
/// found, the card appears when they start and the next episode starts 10
/// seconds after it does; otherwise in the last 30 seconds (or 5% of a
/// short video), and the next episode starts at the end.
/// </summary>
public static class UpNext
{
    public const double WindowSecs = 30;
    public const double WindowShare = 0.05;
    public const double CreditsCountdownSecs = 10;
    /// <summary>The Skip intro button goes once this little of the intro is left.</summary>
    public const double SkipHideBeforeEndSecs = 1;
    /// <summary>Episodes started by autoplay in a row before asking "Still watching?".</summary>
    public const int UnattendedLimit = 3;

    public static UpNextState Evaluate(UpNextInput input)
    {
        var duration = input.Duration;
        var position = input.Position;
        var credits = duration is { } d
            ? input.Markers.FirstOrDefault(m => m.LeadsToNext && m.StartSecs < d - 1)
            : null;
        var window = duration is { } total ? Math.Min(WindowSecs, total * WindowShare) : 0;
        var nearEnd = duration != null &&
            (credits != null ? position >= credits.StartSecs : duration.Value - position <= window);
        var cardShown = input.HasNext && duration != null && !input.Error && !input.Cancelled &&
            (input.Ended || (nearEnd && !input.WatchingCredits));
        double? playAt = credits != null && duration != null
            ? Math.Min(duration.Value, Math.Max(credits.StartSecs, input.CountdownFrom ?? position) + CreditsCountdownSecs)
            : null;
        var countingDown = credits != null && input.Autoplay && !input.StillWatching && !input.Ended;
        var skippable = input.Markers.FirstOrDefault(m =>
            !m.LeadsToNext && position >= m.StartSecs && position < m.EndSecs - SkipHideBeforeEndSecs);
        return new UpNextState
        {
            Credits = credits,
            NearEnd = nearEnd,
            CardShown = cardShown,
            PlayAt = playAt,
            CountingDown = countingDown,
            Skippable = skippable,
        };
    }
}

using System.Globalization;
using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Input;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;
using Windows.Media;
using Windows.Media.Playback;
using Windows.Storage.Streams;
using Windows.System;
using Windows.UI;
using DispatcherQueueTimer = Microsoft.UI.Dispatching.DispatcherQueueTimer;

namespace Watchip.Views;

/// <summary>
/// The player: the video with Windows' media player, the app's own
/// controls over it, text subtitles drawn by the app, Skip intro, Up next
/// and "Are you still watching?". Mirrors the other apps' players
/// (web/src/pages/Player.tsx); the rules live in <see cref="Playback"/> and
/// <see cref="UpNext"/>.
/// </summary>
public sealed partial class PlayerPage : Page
{
    const int HideControlsMs = 3000;
    const double VolumeStep = 5;

    /// <summary>Episodes started by autoplay in a row; kept across players.</summary>
    static int unattended;

    readonly DispatcherQueueTimer ticker;
    readonly DispatcherQueueTimer hideTimer;
    readonly DispatcherQueueTimer seekTimer;
    readonly DispatcherQueueTimer flashTimer;

    WindowsVideoPlayer? player;
    Playback? playback;
    MediaPlaybackItem? described;
    long describedId;

    bool controlsShown = true;
    bool pointerOnControls;
    int menusOpen;
    bool cursorHidden;
    bool closing;

    bool autoplay = true;
    bool upNextCancelled;
    bool watchingCredits;
    bool stillWatching;
    double? countdownFrom;
    Marker? skipped;
    UpNextState upNext = new();
    bool wasEnded;
    bool wasPlaying;

    bool settingSeekBar;
    bool seekPointerDown;
    double? pendingSeek;
    bool settingVolume;
    List<Cue> shownCues = [];
    string? flash;
    DateTime lastClick;

    public PlayerPage()
    {
        InitializeComponent();
        var queue = DispatcherQueue;
        ticker = queue.CreateTimer();
        ticker.Interval = TimeSpan.FromMilliseconds(100);
        ticker.Tick += (_, _) => Tick();
        hideTimer = queue.CreateTimer();
        hideTimer.Interval = TimeSpan.FromMilliseconds(HideControlsMs);
        hideTimer.IsRepeating = false;
        hideTimer.Tick += (_, _) => MaybeHideControls();
        seekTimer = queue.CreateTimer();
        seekTimer.Interval = TimeSpan.FromMilliseconds(250);
        seekTimer.IsRepeating = false;
        seekTimer.Tick += (_, _) => CommitSeek();
        flashTimer = queue.CreateTimer();
        flashTimer.Interval = TimeSpan.FromMilliseconds(1200);
        flashTimer.IsRepeating = false;
        flashTimer.Tick += (_, _) =>
        {
            flash = null;
            ShowNotice();
        };

        SeekBar.ThumbToolTipValueConverter = new TimeConverter();
        SeekBar.AddHandler(PointerPressedEvent, new PointerEventHandler((_, _) => seekPointerDown = true), true);
        SeekBar.AddHandler(PointerReleasedEvent, new PointerEventHandler((_, _) => EndSeekDrag()), true);
        SeekBar.AddHandler(PointerCaptureLostEvent, new PointerEventHandler((_, _) => EndSeekDrag()), true);
        BottomBar.PointerEntered += (_, _) => pointerOnControls = true;
        BottomBar.PointerExited += (_, _) =>
        {
            pointerOnControls = false;
            RestartHideTimer();
        };
        foreach (var flyout in new FlyoutBase[] { AudioMenu, SubtitlesMenu, VolumeFlyout })
        {
            flyout.Opened += (_, _) => menusOpen++;
            flyout.Closed += (_, _) =>
            {
                menusOpen = Math.Max(0, menusOpen - 1);
                RestartHideTimer();
                App.State.Settings.Save();
            };
        }
    }

    // ----- opening and closing -----

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        var args = (PlayArgs)e.Parameter;
        if (App.State.Session is not { } session)
        {
            Close();
            return;
        }
        App.Window.EnterPlayerMode(DragArea);
        player = new WindowsVideoPlayer(DispatcherQueue) { Describe = Describe };
        var settings = App.State.Settings;
        player.Player.Volume = Math.Clamp(settings.Volume, 0, 1);
        player.Player.IsMuted = settings.Muted;
        ShowVolume();
        ConnectMediaKeys(player.Player);
        Video.SetMediaPlayer(player.Player);
        playback = new Playback(session.Api, player, () => DeviceCapabilities.Current);
        player.Owner = playback;
        playback.Changed += OnChanged;
        playback.Load(args.ItemId, args.Start);
        _ = LoadAutoplay(session.Api);
        ticker.Start();
        UserActivity();
        PlayButton.Focus(FocusState.Programmatic);
        UpdateWindowButtons();
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e) => _ = Shutdown();

    /// <summary>Stops playing and saves where the user is; the task ends when the server has it.</summary>
    public Task Shutdown()
    {
        if (closing || playback == null) return Task.CompletedTask;
        closing = true;
        ticker.Stop();
        hideTimer.Stop();
        seekTimer.Stop();
        ShowCursor();
        KeepAwake.Set(false);
        playback.Changed -= OnChanged;
        var released = playback.Release();
        if (player != null)
        {
            player.Owner = null;
            Video.SetMediaPlayer(null);
            player.Dispose();
        }
        App.State.Settings.Save();
        App.Window.LeavePlayerMode();
        return released;
    }

    /// <summary>Back to the page the video was started from.</summary>
    public void Close()
    {
        if (Frame.CanGoBack) Frame.GoBack();
        else App.Window.Start();
    }

    async Task LoadAutoplay(WatchipApi api)
    {
        try
        {
            autoplay = (await api.Preferences()).AutoplayNext;
        }
        catch (ApiException)
        {
            autoplay = true;
        }
    }

    // ----- what the page shows -----

    Item? Next => playback?.Detail?.NextEpisode;

    void OnChanged()
    {
        if (playback is not { } p || closing) return;
        var item = p.Detail?.Item;
        TitleText.Text = item == null ? "" : item.Kind == "episode" ? item.ShowTitle ?? item.Title : item.Title;
        SubtitleText.Text = item == null ? "" : item.Kind == "episode" ? Format.EpisodeTitle(item) : item.Year?.ToString(CultureInfo.InvariantCulture) ?? "";
        if (item != null && described != null && describedId != item.Id) Describe(described);

        var endLabel = Next != null ? "Next episode" : "Skip to the end";
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(EndButton, endLabel);
        ToolTipService.SetToolTip(EndButton, endLabel);

        PlayIcon.Glyph = p.IsPlaying ? Ui.Glyph.Pause : Ui.Glyph.Play;
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(PlayButton, p.IsPlaying ? "Pause" : "Play");
        Spinner.Visibility = p.Buffering && p.Error == null ? Visibility.Visible : Visibility.Collapsed;
        AudioButton.Visibility = p.AudioStreams.Count > 1 ? Visibility.Visible : Visibility.Collapsed;

        var failed = p.Error != null;
        if (failed && ErrorPanel.Visibility == Visibility.Collapsed)
        {
            ErrorPanel.Visibility = Visibility.Visible;
            RetryButton.Focus(FocusState.Programmatic);
        }
        else if (!failed)
        {
            ErrorPanel.Visibility = Visibility.Collapsed;
        }
        ErrorText.Text = p.Error ?? "";
        Controls.Visibility = failed ? Visibility.Collapsed : Visibility.Visible;

        ShowNotice();
        if (TimingPanel.Visibility == Visibility.Visible) ShowTiming();
        KeepAwake.Set(p.IsPlaying);

        // Paused: the controls stay up.
        if (wasPlaying && !p.IsPlaying && !p.Ended) SetControls(true);
        if (!wasPlaying && p.IsPlaying) RestartHideTimer();
        wasPlaying = p.IsPlaying;

        if (p.Ended && !wasEnded) OnEndedNow();
        wasEnded = p.Ended;
    }

    /// <summary>The end: the next episode, the card asking, or back to where the user came from.</summary>
    void OnEndedNow()
    {
        if (Next == null || upNextCancelled)
        {
            Close();
        }
        else if (!autoplay)
        {
            SetControls(false);
        }
        else if (unattended >= UpNext.UnattendedLimit - 1)
        {
            stillWatching = true;
            SetControls(false);
        }
        else
        {
            PlayNext(automatic: true);
        }
    }

    /// <summary>Ten times a second: the position, subtitles, and the Up next and Skip buttons.</summary>
    void Tick()
    {
        if (playback is not { } p || closing) return;
        var position = p.Position;
        var duration = p.Duration;
        if (!seekPointerDown && pendingSeek == null)
        {
            settingSeekBar = true;
            SeekBar.Maximum = Math.Max(duration ?? 0, 1);
            SeekBar.Value = Math.Min(position, SeekBar.Maximum);
            settingSeekBar = false;
            PositionText.Text = Format.Time(position);
        }
        DurationText.Text = duration is { } total ? Format.Time(total) : "";

        var cues = p.CuesAt(position);
        if (!cues.SequenceEqual(shownCues)) ShowCues(cues);

        upNext = UpNext.Evaluate(new UpNextInput
        {
            Position = position,
            Duration = duration,
            Markers = p.Source?.Markers ?? [],
            HasNext = Next != null,
            Ended = p.Ended,
            Error = p.Error != null,
            Cancelled = upNextCancelled,
            WatchingCredits = watchingCredits,
            CountdownFrom = countdownFrom,
            Autoplay = autoplay,
            StillWatching = stillWatching,
            Skipped = skipped,
        });
        // Seeking back out of the last seconds (or the credits) undoes Cancel.
        if (!upNext.NearEnd && !p.Ended)
        {
            upNextCancelled = false;
            watchingCredits = false;
            countdownFrom = null;
        }
        if (upNext.Skippable == null) skipped = null;
        if (upNext.CardShown && upNext.Credits != null && countdownFrom == null) countdownFrom = position;
        // The countdown at the credits: the next episode starts before this one ends.
        if (upNext.CardShown && upNext.CountingDown && upNext.PlayAt is { } playAt && position >= playAt && playAt < (duration ?? 0))
        {
            if (unattended >= UpNext.UnattendedLimit - 1)
            {
                stillWatching = true;
            }
            else
            {
                PlayNext(automatic: true);
                return;
            }
        }
        ShowUpNext(position);
        ShowSkip();
    }

    void ShowUpNext(double position)
    {
        var p = playback!;
        var next = Next;
        var shown = next != null && p.Error == null && TimingPanel.Visibility == Visibility.Collapsed && (upNext.CardShown || stillWatching);
        var wasShown = UpNextCard.Visibility == Visibility.Visible;
        UpNextCard.Visibility = shown ? Visibility.Visible : Visibility.Collapsed;
        if (!shown || next == null) return;
        if (UpNextItem.Content is not WideCard { Tag: long id } || id != next.Id)
        {
            var card = new WideCard { Tag = next.Id };
            card.Show(next);
            UpNextItem.Content = card;
        }
        int? secondsLeft = upNext.PlayAt is { } at ? Math.Max(0, (int)Math.Ceiling(at - position)) : null;
        UpNextLabel.Text = stillWatching
            ? "Are you still watching?"
            : upNext.CountingDown && secondsLeft is { } left
                ? $"Next episode in {left} {(left == 1 ? "second" : "seconds")}"
                : "Up next";
        UpNextPlay.Content = stillWatching ? "Keep watching" : "Play now";
        UpNextCancel.Content = p.Ended || stillWatching ? "Stop" : upNext.Credits != null ? "Watch credits" : "Cancel";
        UpNextCard.Margin = new Thickness(0, 0, 32, controlsShown ? BottomBar.ActualHeight + 8 : 32);
        if (!wasShown && !controlsShown) UpNextPlay.Focus(FocusState.Programmatic);
    }

    void ShowSkip()
    {
        var marker = upNext.Skippable;
        var shown = marker != null && marker != skipped && playback!.Error == null &&
            UpNextCard.Visibility == Visibility.Collapsed && !stillWatching && TimingPanel.Visibility == Visibility.Collapsed;
        SkipButton.Visibility = shown ? Visibility.Visible : Visibility.Collapsed;
        if (!shown || marker == null) return;
        SkipText.Text = marker.IsIntro ? "Skip intro" : "Skip credits";
        SkipButton.Margin = new Thickness(0, 0, 32, controlsShown ? BottomBar.ActualHeight + 8 : 32);
    }

    void ShowNotice()
    {
        var text = flash ?? playback?.Notice;
        NoticeText.Text = text ?? "";
        NoticeBox.Visibility = text == null ? Visibility.Collapsed : Visibility.Visible;
    }

    /// <summary>A short message over the video, such as the volume.</summary>
    void Flash(string text)
    {
        flash = text;
        ShowNotice();
        flashTimer.Stop();
        flashTimer.Start();
    }

    // ----- subtitles -----

    double SubtitleSize => Math.Clamp(Root.ActualHeight * 0.048, 14, 44);

    /// <summary>White text with a dark outline (copies of the text drawn around it), as in the other apps.</summary>
    void ShowCues(List<Cue> cues)
    {
        shownCues = cues;
        CueLines.Children.Clear();
        var size = SubtitleSize;
        var outline = Math.Max(1, size * 0.06);
        foreach (var cue in cues)
        {
            foreach (var line in cue.Lines)
            {
                var grid = new Grid { HorizontalAlignment = HorizontalAlignment.Center };
                for (var dx = -1; dx <= 1; dx++)
                {
                    for (var dy = -1; dy <= 1; dy++)
                    {
                        if (dx == 0 && dy == 0) continue;
                        var shadow = LineText(line, size, Color.FromArgb(255, 0, 0, 0));
                        shadow.RenderTransform = new TranslateTransform { X = dx * outline, Y = dy * outline };
                        grid.Children.Add(shadow);
                    }
                }
                grid.Children.Add(LineText(line, size, Color.FromArgb(255, 255, 255, 255)));
                CueLines.Children.Add(grid);
            }
        }
        PlaceSubtitles();
    }

    TextBlock LineText(StyledLine line, double size, Color color)
    {
        var text = new TextBlock
        {
            FontSize = size,
            Foreground = new SolidColorBrush(color),
            FontWeight = FontWeights.Medium,
            TextAlignment = TextAlignment.Center,
            HorizontalAlignment = HorizontalAlignment.Center,
            TextWrapping = TextWrapping.Wrap,
            MaxWidth = Math.Max(200, Root.ActualWidth * 0.84),
            LineHeight = size * 1.2,
        };
        foreach (var run in line.Runs)
        {
            text.Inlines.Add(new Microsoft.UI.Xaml.Documents.Run
            {
                Text = run.Text,
                FontStyle = run.Italic ? Windows.UI.Text.FontStyle.Italic : Windows.UI.Text.FontStyle.Normal,
                FontWeight = run.Bold ? FontWeights.Bold : FontWeights.Medium,
            });
        }
        return text;
    }

    void PlaceSubtitles() =>
        SubtitleArea.Margin = new Thickness(0, 0, 0, controlsShown && Controls.Visibility == Visibility.Visible
            ? BottomBar.ActualHeight + 8
            : Root.ActualHeight * 0.07);

    void OnSizeChanged(object sender, SizeChangedEventArgs e)
    {
        // A small window (the mini player) keeps only the main buttons.
        var width = e.NewSize.Width;
        var narrow = width < 560 ? Visibility.Collapsed : Visibility.Visible;
        StartButton.Visibility = narrow;
        EndButton.Visibility = narrow;
        RewindButton.Visibility = width < 400 ? Visibility.Collapsed : Visibility.Visible;
        ForwardButton.Visibility = width < 400 ? Visibility.Collapsed : Visibility.Visible;
        VolumeGroup.Visibility = width < 460 ? Visibility.Collapsed : Visibility.Visible;
        BottomBar.Padding = width < 560 ? new Thickness(8, 24, 8, 4) : new Thickness(24, 40, 24, 16);
        if (shownCues.Count > 0) ShowCues(shownCues);
        PlaceSubtitles();
        UpdateWindowButtons();
    }

    void UpdateWindowButtons()
    {
        var full = App.Window.IsFullScreen;
        FullScreenIcon.Glyph = full ? Ui.Glyph.BackToWindow : Ui.Glyph.FullScreen;
        var fullLabel = full ? "Exit full screen" : "Full screen";
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(FullScreenButton, fullLabel);
        ToolTipService.SetToolTip(FullScreenButton, $"{fullLabel} (F)");
        var mini = App.Window.IsMiniPlayer;
        var miniLabel = mini ? "Back to the full window" : "Mini player, on top of other windows";
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(MiniButton, mini ? "Leave mini player" : "Mini player");
        ToolTipService.SetToolTip(MiniButton, miniLabel);
    }

    // ----- the controls showing and hiding -----

    void UserActivity()
    {
        unattended = 0;
        SetControls(true);
        RestartHideTimer();
    }

    void RestartHideTimer()
    {
        hideTimer.Stop();
        hideTimer.Start();
    }

    void MaybeHideControls()
    {
        if (playback?.IsPlaying != true || menusOpen > 0 || pointerOnControls || seekPointerDown ||
            TimingPanel.Visibility == Visibility.Visible)
        {
            if (playback?.IsPlaying == true) RestartHideTimer();
            return;
        }
        SetControls(false);
    }

    void SetControls(bool shown)
    {
        if (controlsShown == shown) return;
        controlsShown = shown;
        Controls.Opacity = shown ? 1 : 0;
        Controls.IsHitTestVisible = shown;
        if (shown) ShowCursor();
        else HideCursor();
        PlaceSubtitles();
        if (playback != null) ShowUpNext(playback.Position);
        ShowSkip();
    }

    void OnPointerMoved(object sender, PointerRoutedEventArgs e) => UserActivity();

    void OnPointerExited(object sender, PointerRoutedEventArgs e) => ShowCursor();

    [LibraryImport("user32.dll")]
    private static partial int ShowCursor([MarshalAs(UnmanagedType.Bool)] bool show);

    /// <summary>The mouse pointer hides with the controls, over this window only.</summary>
    void HideCursor()
    {
        if (cursorHidden) return;
        cursorHidden = true;
        ShowCursor(false);
    }

    void ShowCursor()
    {
        if (!cursorHidden) return;
        cursorHidden = false;
        ShowCursor(true);
    }

    void OnSurfaceTapped(object sender, TappedRoutedEventArgs e)
    {
        if (e.PointerDeviceType == PointerDeviceType.Mouse)
        {
            // A click plays or pauses, as in most players on a PC.
            lastClick = DateTime.UtcNow;
            PlayPause();
            UserActivity();
        }
        else if (controlsShown)
        {
            SetControls(false);
        }
        else
        {
            UserActivity();
        }
    }

    void OnSurfaceDoubleTapped(object sender, DoubleTappedRoutedEventArgs e)
    {
        // The first click of a double-click paused or played: undo that.
        if (e.PointerDeviceType == PointerDeviceType.Mouse && DateTime.UtcNow - lastClick < TimeSpan.FromSeconds(1)) PlayPause();
        App.Window.ToggleFullScreen();
    }

    // ----- keyboard -----

    void OnPreviewKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (playback is not { } p) return;
        var focused = FocusManager.GetFocusedElement(XamlRoot) as DependencyObject;
        // Panels and the card keep the arrow keys (and Space) for their own buttons.
        var inPanel = IsInside(focused, TimingPanel) || IsInside(focused, UpNextCard) || IsInside(focused, ErrorPanel) || IsInside(focused, SkipButton);
        var onOtherButton = focused is ButtonBase && focused != PlayButton;
        var handled = true;
        switch (e.Key)
        {
            case VirtualKey.Space when !inPanel && !onOtherButton:
            case VirtualKey.K:
                PlayPause();
                break;
            case VirtualKey.Left when !inPanel:
            case VirtualKey.J:
                p.SeekBy(-Playback.SeekSecs);
                break;
            case VirtualKey.Right when !inPanel:
            case VirtualKey.L:
                p.SeekBy(Playback.SeekSecs);
                break;
            case VirtualKey.Up when !inPanel && menusOpen == 0:
                SetVolume(VolumeSlider.Value + VolumeStep);
                break;
            case VirtualKey.Down when !inPanel && menusOpen == 0:
                SetVolume(VolumeSlider.Value - VolumeStep);
                break;
            case VirtualKey.M:
                ToggleMute();
                break;
            case VirtualKey.F:
            case VirtualKey.F11:
                App.Window.ToggleFullScreen();
                break;
            case VirtualKey.C:
                SubtitlesMenu.ShowAt(SubtitlesButton);
                break;
            case VirtualKey.Home when !inPanel:
                ToStart();
                break;
            case VirtualKey.Escape:
                if (TimingPanel.Visibility == Visibility.Visible) CloseTiming();
                else if (App.Window.IsFullScreen || App.Window.IsMiniPlayer) App.Window.Restore();
                else if (UpNextCard.Visibility == Visibility.Visible && !p.Ended && !stillWatching) CancelUpNext();
                else handled = false;
                break;
            default:
                handled = false;
                break;
        }
        UserActivity();
        if (handled) e.Handled = true;
    }

    static bool IsInside(DependencyObject? element, DependencyObject container)
    {
        for (var current = element; current != null; current = VisualTreeHelper.GetParent(current))
        {
            if (current == container) return true;
        }
        return false;
    }

    /// <summary>Windows' media keys and the media flyout by the volume, through the player's command manager.</summary>
    void ConnectMediaKeys(MediaPlayer media)
    {
        var commands = media.CommandManager;
        commands.NextBehavior.EnablingRule = MediaCommandEnablingRule.Always;
        commands.PreviousBehavior.EnablingRule = MediaCommandEnablingRule.Always;
        commands.NextReceived += (_, a) =>
        {
            a.Handled = true;
            DispatcherQueue.TryEnqueue(ToEnd);
        };
        commands.PreviousReceived += (_, a) =>
        {
            a.Handled = true;
            DispatcherQueue.TryEnqueue(ToStart);
        };
        // Play on an ended episode starts the next one, rather than this one over.
        commands.PlayReceived += (_, a) =>
        {
            a.Handled = true;
            DispatcherQueue.TryEnqueue(() =>
            {
                if (playback?.Ended == true) PlayPause();
                else playback?.Play();
            });
        };
    }

    /// <summary>The title and poster in Windows' media flyout.</summary>
    void Describe(MediaPlaybackItem item)
    {
        described = item;
        if (playback?.Detail?.Item is not { } shown) return;
        describedId = shown.Id;
        var props = item.GetDisplayProperties();
        props.Type = MediaPlaybackType.Video;
        props.VideoProperties.Title = shown.Kind == "episode" ? shown.ShowTitle ?? shown.Title : shown.Title;
        props.VideoProperties.Subtitle = shown.Kind == "episode" ? Format.EpisodeTitle(shown) : "";
        var art = App.State.Session?.Api.ImageUrl(shown.PosterPath, "w342") ?? App.State.Session?.Api.ImageUrl(shown.StillPath, "w300");
        if (art != null && Uri.TryCreate(art, UriKind.Absolute, out var uri)) props.Thumbnail = RandomAccessStreamReference.CreateFromUri(uri);
        item.ApplyDisplayProperties(props);
    }

    // ----- buttons -----

    void PlayNext(bool automatic)
    {
        if (Next is not { } episode || playback == null) return;
        if (automatic) unattended++;
        else unattended = 0;
        var resume = episode.Watch is { InProgress: true } watch ? watch.PositionSecs : 0;
        upNextCancelled = false;
        watchingCredits = false;
        countdownFrom = null;
        stillWatching = false;
        skipped = null;
        wasEnded = false;
        UpNextCard.Visibility = Visibility.Collapsed;
        playback.Load(episode.Id, resume);
        if (!automatic) UserActivity();
    }

    /// <summary>Once the episode has ended (Up next waits), Play starts the next one: playing the ended one would start it over.</summary>
    void PlayPause()
    {
        if (playback == null) return;
        if (playback.Ended && Next != null) PlayNext(automatic: false);
        else playback.TogglePlay();
    }

    void ToStart()
    {
        playback?.SeekTo(0);
        UserActivity();
    }

    /// <summary>Saves the video as watched, then the next episode, or back for a movie or the last episode.</summary>
    void ToEnd()
    {
        if (playback == null) return;
        playback.SkipToEnd();
        if (Next != null) PlayNext(automatic: false);
        else Close();
    }

    void CancelUpNext()
    {
        if (playback == null) return;
        if (playback.Ended || stillWatching) Close();
        else if (upNext.Credits != null) watchingCredits = true;
        else upNextCancelled = true;
        UpNextCard.Visibility = Visibility.Collapsed;
    }

    void OnBack(object sender, RoutedEventArgs e) => Close();

    void OnPlayPause(object sender, RoutedEventArgs e) => PlayPause();

    void OnStart(object sender, RoutedEventArgs e) => ToStart();

    void OnRewind(object sender, RoutedEventArgs e) => playback?.SeekBy(-Playback.SeekSecs);

    void OnForward(object sender, RoutedEventArgs e) => playback?.SeekBy(Playback.SeekSecs);

    void OnEnd(object sender, RoutedEventArgs e) => ToEnd();

    void OnFullScreen(object sender, RoutedEventArgs e) => App.Window.ToggleFullScreen();

    void OnMiniPlayer(object sender, RoutedEventArgs e) => App.Window.ToggleMiniPlayer();

    void OnRetry(object sender, RoutedEventArgs e) => playback?.Retry();

    void OnSkip(object sender, RoutedEventArgs e)
    {
        if (upNext.Skippable is not { } marker || playback == null) return;
        skipped = marker;
        playback.SeekTo(marker.EndSecs);
        SkipButton.Visibility = Visibility.Collapsed;
        PlayButton.Focus(FocusState.Programmatic);
    }

    void OnUpNextPlay(object sender, RoutedEventArgs e) => PlayNext(automatic: false);

    void OnUpNextCancel(object sender, RoutedEventArgs e) => CancelUpNext();

    // ----- seeking -----

    void OnSeekChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        if (settingSeekBar) return;
        // Seeks once the thumb is let go (or the keys rest), so HLS isn't restarted at every step.
        pendingSeek = e.NewValue;
        PositionText.Text = Format.Time(e.NewValue);
        if (!seekPointerDown)
        {
            seekTimer.Stop();
            seekTimer.Start();
        }
    }

    void EndSeekDrag()
    {
        if (!seekPointerDown) return;
        seekPointerDown = false;
        CommitSeek();
    }

    void CommitSeek()
    {
        if (pendingSeek is not { } target) return;
        pendingSeek = null;
        playback?.SeekTo(target);
    }

    // ----- volume -----

    void ShowVolume()
    {
        if (player == null) return;
        settingVolume = true;
        VolumeSlider.Value = Math.Round(player.Player.Volume * 100);
        settingVolume = false;
        var glyph = player.Player.IsMuted || player.Player.Volume == 0 ? Ui.Glyph.Mute : Ui.Glyph.Volume;
        VolumeIcon.Glyph = glyph;
        MuteIcon.Glyph = glyph;
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(MuteButton, player.Player.IsMuted ? "Unmute" : "Mute");
    }

    void SetVolume(double percent)
    {
        if (player == null) return;
        var value = Math.Clamp(percent, 0, 100);
        player.Player.Volume = value / 100;
        player.Player.IsMuted = false;
        App.State.Settings.Volume = player.Player.Volume;
        App.State.Settings.Muted = false;
        ShowVolume();
        Flash($"Volume {value:0}%");
    }

    void ToggleMute()
    {
        if (player == null) return;
        player.Player.IsMuted = !player.Player.IsMuted;
        App.State.Settings.Muted = player.Player.IsMuted;
        ShowVolume();
        Flash(player.Player.IsMuted ? "Sound off" : "Sound on");
    }

    void OnVolumeChanged(object sender, RangeBaseValueChangedEventArgs e)
    {
        if (settingVolume || player == null) return;
        player.Player.Volume = e.NewValue / 100;
        if (player.Player.IsMuted && e.NewValue > 0) player.Player.IsMuted = false;
        App.State.Settings.Volume = player.Player.Volume;
        App.State.Settings.Muted = player.Player.IsMuted;
        ShowVolume();
    }

    void OnMute(object sender, RoutedEventArgs e) => ToggleMute();

    // ----- audio and subtitle menus -----

    void OnAudioMenuOpening(object? sender, object e)
    {
        AudioMenu.Items.Clear();
        if (playback is not { } p) return;
        foreach (var stream in p.AudioStreams)
        {
            var item = new RadioMenuFlyoutItem { Text = SubtitleLabels.AudioLabel(stream), GroupName = "audio", IsChecked = stream.Index == p.AudioIndex };
            item.Click += (_, _) => p.ChooseAudio(stream);
            AudioMenu.Items.Add(item);
        }
    }

    void OnSubtitlesMenuOpening(object? sender, object e)
    {
        SubtitlesMenu.Items.Clear();
        if (playback is not { } p) return;
        if (p.Subtitles.Count == 0)
        {
            SubtitlesMenu.Items.Add(new MenuFlyoutItem { Text = "This video has no subtitles.", IsEnabled = false });
        }
        else
        {
            var off = new RadioMenuFlyoutItem { Text = "Off", GroupName = "subtitles", IsChecked = p.SubtitleId == null };
            off.Click += (_, _) => p.ChooseSubtitle(null);
            SubtitlesMenu.Items.Add(off);
            foreach (var track in p.Subtitles)
            {
                var item = new RadioMenuFlyoutItem { Text = track.Label(), GroupName = "subtitles", IsChecked = track.Id == p.SubtitleId };
                item.Click += (_, _) => p.ChooseSubtitle(track);
                SubtitlesMenu.Items.Add(item);
            }
        }
        SubtitlesMenu.Items.Add(new MenuFlyoutSeparator());
        if (p.TimedTrack != null)
        {
            var timing = new MenuFlyoutItem { Text = "Timing…", Icon = new FontIcon { Glyph = Ui.Glyph.Clock } };
            timing.Click += (_, _) => OpenTiming();
            SubtitlesMenu.Items.Add(timing);
        }
        if (p.CanSearchOnline)
        {
            var online = new MenuFlyoutItem { Text = "Search online…", Icon = new FontIcon { Glyph = Ui.Glyph.Globe } };
            online.Click += (_, _) => _ = OpenOnline();
            SubtitlesMenu.Items.Add(online);
        }
        else
        {
            SubtitlesMenu.Items.Add(new MenuFlyoutItem { Text = "To search online, an admin adds a SubDL key in the server's settings", IsEnabled = false });
        }
    }

    // ----- subtitle timing -----

    void OpenTiming()
    {
        TimingPanel.Visibility = Visibility.Visible;
        ShowTiming();
        SetControls(true);
        ShiftSmallLater.Focus(FocusState.Programmatic);
    }

    void CloseTiming()
    {
        TimingPanel.Visibility = Visibility.Collapsed;
        playback?.ClearSyncMessage();
        PlayButton.Focus(FocusState.Programmatic);
        RestartHideTimer();
    }

    void ShowTiming()
    {
        if (playback?.TimedTrack is not { } track)
        {
            CloseTiming();
            return;
        }
        var timing = playback.Timings.GetValueOrDefault(track.Id);
        TimingText.Text = Timing.Describe(timing);
        ResetTimingButton.Visibility = timing.IsUnchanged() ? Visibility.Collapsed : Visibility.Visible;
        // Stays enabled while syncing, so keyboard focus doesn't fall off it.
        SyncButton.Content = playback.Syncing ? "Syncing…" : "Sync with the speech";
        SyncText.Text = playback.SyncMessage ?? "";
        SyncText.Visibility = playback.SyncMessage == null ? Visibility.Collapsed : Visibility.Visible;
    }

    void OnShift(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: string tag } && double.TryParse(tag, NumberStyles.Float, CultureInfo.InvariantCulture, out var delta))
            playback?.ShiftSubtitles(delta);
    }

    void OnSync(object sender, RoutedEventArgs e) => _ = playback?.SyncSubtitles();

    void OnResetTiming(object sender, RoutedEventArgs e) => playback?.ResetSubtitleTiming();

    void OnTimingDone(object sender, RoutedEventArgs e) => CloseTiming();

    // ----- subtitles online -----

    async Task OpenOnline()
    {
        if (playback == null || App.State.Session is not { } session) return;
        var dialog = new OnlineSubtitlesDialog(session.Api, playback) { XamlRoot = XamlRoot };
        menusOpen++;
        try
        {
            await dialog.ShowAsync();
        }
        finally
        {
            menusOpen = Math.Max(0, menusOpen - 1);
            RestartHideTimer();
        }
    }
}

/// <summary>Seconds as 1:23:45, for the position bar's tooltip.</summary>
public sealed partial class TimeConverter : IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, string language) =>
        value is double seconds ? Format.Time(seconds) : "";

    public object ConvertBack(object value, Type targetType, object parameter, string language) =>
        throw new NotSupportedException();
}

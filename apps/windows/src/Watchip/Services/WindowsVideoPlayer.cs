using Microsoft.UI.Dispatching;
using Watchip.Core;
using Windows.Media.Core;
using Windows.Media.Playback;
using Windows.Media.Streaming.Adaptive;

namespace Watchip;

/// <summary>
/// Windows' own media player (Media Foundation) behind <see cref="IVideoPlayer"/>.
/// It plays the file itself (MP4, MKV, WebM, MPEG-TS) over HTTP with range
/// requests, or the server's HLS through AdaptiveMediaSource, with the
/// PC's hardware decoders. Its events arrive on other threads and are
/// passed to <see cref="Playback"/> on the UI thread.
/// </summary>
public sealed class WindowsVideoPlayer : IVideoPlayer, IDisposable
{
    readonly DispatcherQueue ui;
    MediaPlaybackItem? item;
    int generation;

    public MediaPlayer Player { get; } = new() { AutoPlay = true, AudioCategory = MediaPlayerAudioCategory.Movie };

    /// <summary>Set once the page has made its <see cref="Playback"/>.</summary>
    public Playback? Owner { get; set; }

    /// <summary>The item's title and artwork for Windows' media controls (the volume flyout, media keys).</summary>
    public Action<MediaPlaybackItem>? Describe { get; set; }

    public WindowsVideoPlayer(DispatcherQueue ui)
    {
        this.ui = ui;
        Player.MediaOpened += (_, _) => OnUi(p => p.OnOpened());
        Player.MediaEnded += (_, _) => OnUi(p => p.OnEnded());
        Player.MediaFailed += (_, e) =>
        {
            var reason = string.IsNullOrWhiteSpace(e.ErrorMessage) ? e.Error.ToString() : e.ErrorMessage.Trim();
            Log.Error($"Playback failed: {e.Error} {e.ExtendedErrorCode?.HResult:X8} {e.ErrorMessage}");
            OnUi(p => p.OnFailed(reason));
        };
        Player.PlaybackSession.PlaybackStateChanged += (session, _) =>
        {
            var state = session.PlaybackState;
            OnUi(p =>
            {
                p.OnBuffering(state is MediaPlaybackState.Buffering or MediaPlaybackState.Opening);
                p.OnPlayingChanged(state == MediaPlaybackState.Playing);
            });
        };
        Player.PlaybackSession.BufferingStarted += (_, _) => OnUi(p => p.OnBuffering(true));
        Player.PlaybackSession.BufferingEnded += (_, _) => OnUi(p => p.OnBuffering(false));
    }

    void OnUi(Action<Playback> action) => ui.TryEnqueue(() =>
    {
        if (Owner != null) action(Owner);
    });

    public double Position => Player.PlaybackSession.Position.TotalSeconds;

    public double? Duration
    {
        get
        {
            var duration = Player.PlaybackSession.NaturalDuration.TotalSeconds;
            return duration > 0 ? duration : null;
        }
    }

    public bool IsPlaying => Player.PlaybackSession.PlaybackState == MediaPlaybackState.Playing;

    public int AudioTrackCount => item?.AudioTracks.Count ?? 0;

    public async void Open(Uri url, bool hls, double start)
    {
        var mine = ++generation;
        MediaSource source;
        try
        {
            if (hls)
            {
                var result = await AdaptiveMediaSource.CreateFromUriAsync(url);
                if (mine != generation) return;
                if (result.Status != AdaptiveMediaSourceCreationStatus.Success)
                {
                    Log.Error($"HLS couldn't be opened: {result.Status} {result.ExtendedError?.Message}");
                    Owner?.OnFailed($"HLS {result.Status}");
                    return;
                }
                source = MediaSource.CreateFromAdaptiveMediaSource(result.MediaSource);
            }
            else
            {
                source = MediaSource.CreateFromUri(url);
            }
        }
        catch (Exception e)
        {
            Log.Error("The stream couldn't be opened", e);
            Owner?.OnFailed(e.Message);
            return;
        }
        var next = new MediaPlaybackItem(source, TimeSpan.FromSeconds(Math.Max(0, start)));
        // Subtitles are drawn by the app from the server's list, never by the player.
        next.TimedMetadataTracksChanged += (sender, _) =>
        {
            for (uint i = 0; i < sender.TimedMetadataTracks.Count; i++)
                sender.TimedMetadataTracks.SetPresentationMode(i, TimedMetadataTrackPresentationMode.Disabled);
        };
        Describe?.Invoke(next);
        item = next;
        Player.Source = next;
        Player.Play();
    }

    public void Play() => Player.Play();

    public void Pause() => Player.Pause();

    public void Seek(double seconds)
    {
        if (Player.PlaybackSession.CanSeek || item != null) Player.PlaybackSession.Position = TimeSpan.FromSeconds(seconds);
    }

    public bool SelectAudioTrack(int ordinal)
    {
        if (item == null || ordinal < 0 || ordinal >= item.AudioTracks.Count) return false;
        item.AudioTracks.SelectedIndex = ordinal;
        return true;
    }

    public void Stop()
    {
        generation++;
        Player.Pause();
        Player.Source = null;
        item = null;
    }

    public void Dispose()
    {
        Stop();
        Player.Dispose();
    }
}

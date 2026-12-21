// Full-screen video player with remote-friendly controls.
//
// Remote / keyboard:
//   OK or Space      play / pause (and show the controls)
//   Left / Right     seek 10 s back / forward (when the controls are hidden
//                    or the progress bar is focused)
//   Up / Down        show the controls
//   Back             hide the controls, then leave the player
//   Media keys       play, pause, stop, rewind, fast-forward

import type Hls from 'hls.js';
import { useEffect, useRef, useState } from 'preact/hooks';

import { type Item, type PlayResponse, api, sendProgressBeacon, serverPath, stopPlaybackBeacon } from '../api';
import { detectCapabilities, supportsNativeHls } from '../capabilities';
import { Button, Dialog, Icon, Spinner } from '../components/ui';
import { episodeCode, formatDuration, languageName } from '../format';
import { useInterval } from '../hooks';
import { KEY, directionOf, focusElement, isBackKey, pushBackHandler } from '../nav';
import { goBack } from '../router';

const HIDE_AFTER_MS = 4000;
const SEEK_STEP = 10;
const PROGRESS_EVERY_MS = 10000;

interface Source {
  play: PlayResponse;
  start: number;
}

export function PlayerPage({ id, start }: { id: number; start: number | null }) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const hlsRef = useRef<Hls | null>(null);
  const [item, setItem] = useState<Item | null>(null);
  const [source, setSource] = useState<Source | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [paused, setPaused] = useState(true);
  const [buffering, setBuffering] = useState(true);
  const [time, setTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [overlay, setOverlay] = useState(true);
  const [pendingSeek, setPendingSeek] = useState<number | null>(null);
  const [audioDialog, setAudioDialog] = useState(false);
  const hideTimer = useRef<number | undefined>(undefined);
  const seekTimer = useRef<number | undefined>(undefined);
  const pendingSeekRef = useRef<number | null>(null);
  const triedTranscode = useRef(false);
  const lastReported = useRef(0);

  // ----- starting playback -----

  const startSession = async (startAt: number, options: { force_transcode?: boolean; audio_stream?: number } = {}) => {
    setError(null);
    setBuffering(true);
    try {
      const play = await api.play(id, { capabilities: detectCapabilities(), ...options });
      setSource({ play, start: startAt });
    } catch (err) {
      setError((err as Error).message);
    }
  };

  useEffect(() => {
    api.item(id).then(setItem).catch(() => undefined);
    startSession(start ?? 0);
  }, [id]);

  // Attach the source to the <video> element.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !source) return;
    const url = serverPath(source.play.url);
    let cancelled = false;
    let hls: Hls | null = null;
    let recoveries = 0;

    const begin = () => {
      video.play().catch(() => {
        // Autoplay was blocked; wait for the user to press play.
        setPaused(true);
        showOverlay();
      });
    };

    if (source.play.method === 'direct') {
      video.src = url;
      const onMeta = () => {
        if (source.start > 0) video.currentTime = source.start;
        begin();
      };
      video.addEventListener('loadedmetadata', onMeta, { once: true });
    } else if (supportsNativeHls() && !/Chrome|Firefox/.test(navigator.userAgent)) {
      // Safari and TVs with built-in HLS.
      video.src = url;
      video.addEventListener(
        'loadedmetadata',
        () => {
          if (source.start > 0) video.currentTime = source.start;
          begin();
        },
        { once: true },
      );
    } else {
      import('hls.js/light').then(({ default: HlsClass }) => {
        if (cancelled) return;
        if (!HlsClass.isSupported()) {
          video.src = url;
          video.addEventListener('loadedmetadata', begin, { once: true });
          return;
        }
        hls = new HlsClass({
          startPosition: source.start,
          maxBufferLength: 30,
          maxMaxBufferLength: 90,
          // The server may need a few seconds to (re)start ffmpeg.
          fragLoadPolicy: {
            default: {
              maxTimeToFirstByteMs: 60000,
              maxLoadTimeMs: 120000,
              timeoutRetry: { maxNumRetry: 2, retryDelayMs: 0, maxRetryDelayMs: 0 },
              errorRetry: { maxNumRetry: 4, retryDelayMs: 1000, maxRetryDelayMs: 8000 },
            },
          },
        });
        hlsRef.current = hls;
        hls.on(HlsClass.Events.MANIFEST_PARSED, begin);
        hls.on(HlsClass.Events.ERROR, (_event, data) => {
          if (!data.fatal || !hls) return;
          if (recoveries < 3) {
            recoveries += 1;
            if (data.type === HlsClass.ErrorTypes.MEDIA_ERROR) hls.recoverMediaError();
            else hls.startLoad();
            return;
          }
          setError('Playback failed. The server may not be able to transcode this file.');
        });
        hls.loadSource(url);
        hls.attachMedia(video);
      });
    }

    return () => {
      cancelled = true;
      if (hls) hls.destroy();
      hlsRef.current = null;
      video.removeAttribute('src');
      video.load();
    };
  }, [source]);

  // Stop the server-side session when switching sources or leaving.
  useEffect(() => {
    if (!source) return;
    const sessionId = source.play.session_id;
    return () => stopPlaybackBeacon(sessionId);
  }, [source]);

  // ----- progress reporting -----

  const report = (force = false) => {
    const video = videoRef.current;
    if (!video || !source) return;
    const position = video.currentTime;
    if (!force && Math.abs(position - lastReported.current) < 1) return;
    lastReported.current = position;
    const total = source.play.duration_secs || (isFinite(video.duration) ? video.duration : null);
    api.progress(id, position, total).catch(() => undefined);
  };

  useInterval(() => {
    if (!paused) report();
  }, PROGRESS_EVERY_MS);

  useEffect(() => {
    return () => {
      const video = videoRef.current;
      if (video && video.currentTime > 0) {
        sendProgressBeacon(id, video.currentTime, isFinite(video.duration) ? video.duration : null);
      }
    };
  }, [id]);

  // ----- video events -----

  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    const onTime = () => setTime(video.currentTime);
    const onDuration = () => {
      if (isFinite(video.duration)) setDuration(video.duration);
    };
    const onPlay = () => {
      setPaused(false);
      scheduleHide();
    };
    const onPause = () => {
      setPaused(true);
      showOverlay(false);
      report(true);
    };
    const onWaiting = () => setBuffering(true);
    const onPlaying = () => setBuffering(false);
    const onEnded = () => {
      report(true);
      goBack();
    };
    const onError = () => {
      if (!source) return;
      if (source.play.method === 'direct' && !triedTranscode.current) {
        // The browser couldn't play the original file after all.
        triedTranscode.current = true;
        startSession(video.currentTime || source.start, { force_transcode: true });
      } else if (source.play.method === 'direct') {
        setError("This file can't be played.");
      }
    };
    video.addEventListener('timeupdate', onTime);
    video.addEventListener('durationchange', onDuration);
    video.addEventListener('play', onPlay);
    video.addEventListener('pause', onPause);
    video.addEventListener('waiting', onWaiting);
    video.addEventListener('playing', onPlaying);
    video.addEventListener('canplay', onPlaying);
    video.addEventListener('ended', onEnded);
    video.addEventListener('error', onError);
    return () => {
      video.removeEventListener('timeupdate', onTime);
      video.removeEventListener('durationchange', onDuration);
      video.removeEventListener('play', onPlay);
      video.removeEventListener('pause', onPause);
      video.removeEventListener('waiting', onWaiting);
      video.removeEventListener('playing', onPlaying);
      video.removeEventListener('canplay', onPlaying);
      video.removeEventListener('ended', onEnded);
      video.removeEventListener('error', onError);
    };
  }, [source]);

  // ----- controls -----

  const totalDuration = duration || source?.play.duration_secs || 0;

  function scheduleHide() {
    window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => {
      const video = videoRef.current;
      if (video && !video.paused) setOverlay(false);
    }, HIDE_AFTER_MS);
  }

  function showOverlay(autoHide = true) {
    setOverlay(true);
    if (autoHide) scheduleHide();
    else window.clearTimeout(hideTimer.current);
  }

  const togglePlay = () => {
    const video = videoRef.current;
    if (!video) return;
    if (video.paused) video.play().catch(() => undefined);
    else video.pause();
    showOverlay();
  };

  // Repeated presses add up; the seek happens once the presses stop.
  const seekBy = (delta: number) => {
    const video = videoRef.current;
    if (!video) return;
    const base = pendingSeekRef.current ?? video.currentTime;
    const target = Math.max(0, Math.min(totalDuration > 0 ? totalDuration - 1 : Infinity, base + delta));
    pendingSeekRef.current = target;
    setPendingSeek(target);
    showOverlay();
    window.clearTimeout(seekTimer.current);
    seekTimer.current = window.setTimeout(() => {
      video.currentTime = target;
      setTime(target);
      pendingSeekRef.current = null;
      setPendingSeek(null);
    }, 600);
  };

  const stop = () => {
    report(true);
    goBack();
  };

  // Back first hides the controls, then leaves.
  useEffect(() => {
    return pushBackHandler(() => {
      if (audioDialog) return false;
      stop();
      return true;
    });
  }, [audioDialog, source]);

  // Keys handled before the global arrow-key navigation.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (audioDialog) return;
      const code = event.keyCode;
      const consume = () => {
        event.preventDefault();
        event.stopPropagation();
      };
      if (isBackKey(event)) {
        if (overlay && !paused) {
          consume();
          setOverlay(false);
        }
        return;
      }
      switch (code) {
        case KEY.PLAY:
          consume();
          videoRef.current?.play().catch(() => undefined);
          return;
        case KEY.PAUSE:
          consume();
          videoRef.current?.pause();
          return;
        case KEY.PLAY_PAUSE:
        case KEY.SPACE:
          consume();
          togglePlay();
          return;
        case KEY.STOP:
          consume();
          stop();
          return;
        case KEY.REWIND:
          consume();
          seekBy(-SEEK_STEP * 3);
          return;
        case KEY.FAST_FORWARD:
          consume();
          seekBy(SEEK_STEP * 3);
          return;
      }
      const dir = directionOf(event);
      if (!overlay) {
        if (dir === 'left' || dir === 'right') {
          consume();
          seekBy(dir === 'left' ? -SEEK_STEP : SEEK_STEP);
          return;
        }
        if (dir || code === KEY.ENTER) {
          consume();
          if (code === KEY.ENTER) togglePlay();
          showOverlay();
          window.requestAnimationFrame(() => {
            const button = document.querySelector<HTMLElement>('.player-controls [data-autofocus]');
            if (button) focusElement(button);
          });
          return;
        }
      }
      showOverlay(!(videoRef.current?.paused ?? true));
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [overlay, paused, audioDialog, pendingSeek, totalDuration, source]);

  // Focus the play button when the controls first appear.
  useEffect(() => {
    if (!overlay) return;
    const active = document.activeElement;
    if (active && active.closest('.player-controls')) return;
    const button = document.querySelector<HTMLElement>('.player-controls [data-autofocus]');
    if (button) focusElement(button);
  }, [overlay, source]);

  const switchAudio = (index: number) => {
    setAudioDialog(false);
    const video = videoRef.current;
    startSession(video ? video.currentTime : 0, { audio_stream: index });
  };

  const shownTime = pendingSeek ?? time;
  const fraction = totalDuration > 0 ? Math.min(1, shownTime / totalDuration) : 0;
  const title = item ? (item.kind === 'episode' ? item.show_title || item.title : item.title) : '';
  const subtitle = item && item.kind === 'episode' ? `${episodeCode(item)} · ${item.title}` : item?.year ? String(item.year) : '';

  return (
    <div
      class={`player${overlay ? ' show-controls' : ''}`}
      onMouseMove={() => showOverlay(!paused)}
      onClick={(e) => {
        if ((e.target as HTMLElement).tagName === 'VIDEO') togglePlay();
      }}
    >
      <video ref={videoRef} class="player-video" playsInline preload="auto" />
      {buffering && !error && (
        <div class="player-center">
          <Spinner />
        </div>
      )}
      {error && (
        <div class="player-center" data-nav-scope>
          <div class="error-box">
            <p>{error}</p>
            <Button autofocus onClick={stop}>
              Back
            </Button>
          </div>
        </div>
      )}
      {!error && (
        <div class="player-overlay" data-nav-scope={overlay ? '' : undefined}>
          <div class="player-top">
            <div class="player-title">{title}</div>
            {subtitle && <div class="player-subtitle">{subtitle}</div>}
            {source && source.play.method === 'hls' && <div class="player-badge">Transcoding</div>}
          </div>
          <div class="player-controls">
            <div
              class="progress focusable"
              tabIndex={0}
              role="slider"
              aria-label="Position"
              aria-valuemin={0}
              aria-valuemax={Math.round(totalDuration)}
              aria-valuenow={Math.round(shownTime)}
              onKeyDown={(e) => {
                const dir = directionOf(e as unknown as KeyboardEvent);
                if (dir === 'left' || dir === 'right') {
                  e.preventDefault();
                  seekBy(dir === 'left' ? -SEEK_STEP : SEEK_STEP);
                }
              }}
              onClick={(e) => {
                const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
                const ratio = ((e as MouseEvent).clientX - rect.left) / rect.width;
                const video = videoRef.current;
                if (video && totalDuration) video.currentTime = ratio * totalDuration;
              }}
            >
              <div class="progress-track">
                <div class="progress-fill" style={{ width: `${fraction * 100}%` }} />
                <div class="progress-knob" style={{ left: `${fraction * 100}%` }} />
              </div>
            </div>
            <div class="player-times">
              <span>{formatDuration(shownTime)}</span>
              <span>-{formatDuration(Math.max(0, totalDuration - shownTime))}</span>
            </div>
            <div class="player-buttons" data-nav-group="player-buttons">
              <button class="icon-btn focusable" aria-label="Back 10 seconds" onClick={() => seekBy(-SEEK_STEP)}>
                {Icon.back10}
              </button>
              <button class="icon-btn icon-btn-large focusable" data-autofocus aria-label={paused ? 'Play' : 'Pause'} onClick={togglePlay}>
                {paused ? Icon.play : Icon.pause}
              </button>
              <button class="icon-btn focusable" aria-label="Forward 30 seconds" onClick={() => seekBy(SEEK_STEP * 3)}>
                {Icon.fwd30}
              </button>
              {source && source.play.audio_streams.length > 1 && (
                <button class="icon-btn focusable" aria-label="Audio track" onClick={() => setAudioDialog(true)}>
                  {Icon.audio}
                </button>
              )}
            </div>
          </div>
        </div>
      )}
      {audioDialog && source && (
        <Dialog title="Audio" onClose={() => setAudioDialog(false)}>
          <div class="option-list">
            {source.play.audio_streams.map((stream) => (
              <button
                key={stream.index}
                class={`option focusable${stream.index === source.play.selected_audio ? ' active' : ''}`}
                data-autofocus={stream.index === source.play.selected_audio ? '' : undefined}
                onClick={() => switchAudio(stream.index)}
              >
                {[languageName(stream.language), stream.title, stream.codec?.toUpperCase(), stream.channels ? `${stream.channels} ch` : null]
                  .filter(Boolean)
                  .join(' · ')}
              </button>
            ))}
          </div>
        </Dialog>
      )}
    </div>
  );
}

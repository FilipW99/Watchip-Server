// Full-screen video player with remote-friendly controls.
//
// Remote / keyboard:
//   OK or Space      play / pause (and show the controls)
//   Left / Right     seek 10 s back / forward (when the controls are hidden
//                    or the progress bar is focused)
//   Up / Down        show the controls
//   Back             hide the controls, then leave the player (the Back
//                    button at the top left leaves straight away)
//   Media keys       play, pause, stop, rewind, fast-forward
//   Subtitle key, C  choose subtitles

import type Hls from 'hls.js';
import { useEffect, useRef, useState } from 'preact/hooks';

import {
  type ItemDetail,
  type PlayOptions,
  type PlayResponse,
  type SubtitleDownload,
  type SubtitleTiming,
  type SubtitleTrack,
  api,
  sendProgressBeacon,
  serverPath,
  stopPlaybackBeacon,
} from '../api';
import { detectCapabilities, usesNativeHls } from '../capabilities';
import { OnlineSubtitlesDialog } from '../components/OnlineSubtitles';
import { useUpNext } from '../components/UpNext';
import { Button, Dialog, Icon, Spinner } from '../components/ui';
import { episodeCode, formatDuration, languageName } from '../format';
import { useInterval } from '../hooks';
import { KEY, directionOf, focusElement, isBackKey, pushBackHandler } from '../nav';
import { goBack } from '../router';
import {
  type Cue,
  CueIndex,
  describeTiming,
  isUnchanged,
  parseVtt,
  preferenceFor,
  subtitleLabel,
  syncedNotice,
} from '../subtitles';

const HIDE_AFTER_MS = 4000;
const SEEK_STEP = 10;
const PROGRESS_EVERY_MS = 10000;
const SUBTITLE_RETRIES = 3;
const NOTICE_MS = 5000;
/** Subtitle timing steps in seconds, and how long after the last press the
    timing is saved. */
const TIMING_STEP = 0.1;
const TIMING_BIG_STEP = 1;
const TIMING_SAVE_MS = 800;

interface Source {
  play: PlayResponse;
  start: number;
}

export function PlayerPage({ id, start }: { id: number; start: number | null }) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const hlsRef = useRef<Hls | null>(null);
  const [item, setItem] = useState<ItemDetail | null>(null);
  const [source, setSource] = useState<Source | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [paused, setPaused] = useState(true);
  const [buffering, setBuffering] = useState(true);
  const [time, setTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [overlay, setOverlay] = useState(true);
  const [pendingSeek, setPendingSeek] = useState<number | null>(null);
  const [audioDialog, setAudioDialog] = useState(false);
  const [subtitleDialog, setSubtitleDialog] = useState(false);
  const [timingDialog, setTimingDialog] = useState(false);
  const [onlineDialog, setOnlineDialog] = useState(false);
  // The file's subtitle tracks; grows when subtitles are downloaded.
  const [tracks, setTracks] = useState<SubtitleTrack[]>([]);
  // The subtitle track shown; text tracks are drawn here, image tracks are
  // burned into the video by the server.
  const [subtitleId, setSubtitleId] = useState<string | null>(null);
  const [cueIndex, setCueIndex] = useState<CueIndex | null>(null);
  const [activeCues, setActiveCues] = useState<Cue[]>([]);
  const [subtitleNotice, setSubtitleNotice] = useState<string | null>(null);
  const subtitleRef = useRef<string | null>(null);
  // How each text track's cues are moved to match the video, by track id:
  // found by syncing to the speech, or set in the timing dialog.
  const [timings, setTimings] = useState<Record<string, SubtitleTiming>>({});
  const timingRef = useRef<SubtitleTiming | null>(null);
  const [timingNotice, setTimingNotice] = useState<string | null>(null);
  const [syncState, setSyncState] = useState<{ busy: boolean; message: string | null }>({ busy: false, message: null });
  // Tracks the player has asked the server to sync by itself.
  const autoSynced = useRef<Set<string>>(new Set());
  const timingSaveTimer = useRef<number | undefined>(undefined);
  const hideTimer = useRef<number | undefined>(undefined);
  const seekTimer = useRef<number | undefined>(undefined);
  const pendingSeekRef = useRef<number | null>(null);
  // Set once the browser failed on the original file or a copied stream:
  // from then on the server encodes everything.
  const triedTranscode = useRef(false);
  const lastReported = useRef(0);
  // Where the video element's timeline starts. Chrome plays files directly
  // on their own timestamps, which don't always start at zero (files cut
  // from a broadcast, say); positions, progress and subtitles count from
  // the file's start, as on the server.
  const timelineStart = useRef(0);

  // The position in the video, from its start.
  const position = (video: HTMLVideoElement) => Math.max(0, video.currentTime - timelineStart.current);
  const seekVideo = (video: HTMLVideoElement, to: number) => {
    video.currentTime = to + timelineStart.current;
  };

  // ----- starting playback -----

  const startSession = async (startAt: number, options: PlayOptions = {}) => {
    setError(null);
    setBuffering(true);
    try {
      const play = await api.play(id, {
        capabilities: detectCapabilities(),
        ...options,
        force_transcode: triedTranscode.current || options.force_transcode,
      });
      setSource({ play, start: startAt });
    } catch (err) {
      setError((err as Error).message);
    }
  };

  useEffect(() => {
    api.item(id).then(setItem).catch(() => undefined);
    startSession(start ?? 0);
  }, [id]);

  // The server copied the video or audio into the stream and the browser
  // can't play it after all: start again with everything encoded. False
  // when there's nothing left to try.
  const encodeInstead = (video: HTMLVideoElement, current: Source) => {
    if (triedTranscode.current || !(current.play.copy_video || current.play.copy_audio)) return false;
    triedTranscode.current = true;
    startSession(position(video) || current.start, {
      audio_stream: current.play.selected_audio === null ? undefined : current.play.selected_audio,
      subtitle: subtitleRef.current || 'none',
    });
    return true;
  };

  // Attach the source to the <video> element.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !source) return;
    const url = serverPath(source.play.url);
    let cancelled = false;
    let hls: Hls | null = null;
    let recoveries = 0;
    timelineStart.current = 0;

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
        timelineStart.current = video.currentTime > 0.05 ? video.currentTime : 0;
        if (source.start > 0) seekVideo(video, source.start);
        begin();
      };
      video.addEventListener('loadedmetadata', onMeta, { once: true });
    } else if (usesNativeHls()) {
      // Safari and TVs with built-in HLS.
      video.src = url;
      video.addEventListener(
        'loadedmetadata',
        () => {
          if (source.start > 0) seekVideo(video, source.start);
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
          if (data.type !== HlsClass.ErrorTypes.NETWORK_ERROR && encodeInstead(video, source)) return;
          if (recoveries < 3) {
            recoveries += 1;
            if (data.type === HlsClass.ErrorTypes.MEDIA_ERROR) hls.recoverMediaError();
            else hls.startLoad();
            return;
          }
          if (encodeInstead(video, source)) return;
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

  // ----- subtitles -----

  useEffect(() => {
    if (!source) return;
    subtitleRef.current = source.play.subtitle;
    setSubtitleId(source.play.subtitle);
    setTracks(source.play.subtitles);
    setTimings(timingsOf(source.play.subtitles));
    autoSynced.current = new Set();
  }, [source]);

  useEffect(() => {
    timingRef.current = (subtitleId && timings[subtitleId]) || null;
  }, [timings, subtitleId]);

  // The time in the subtitles that is showing now.
  const subtitleTime = (video: HTMLVideoElement) => {
    const timing = timingRef.current;
    const at = position(video);
    return timing ? (at - timing.offset) / timing.speed : at;
  };

  // A subtitle file shown for the first time is synced to the speech by
  // the server, which leaves it alone when it already matches.
  useEffect(() => {
    if (!source || !subtitleId || autoSynced.current.has(subtitleId)) return;
    const track = tracks.find((t) => t.id === subtitleId);
    if (!track || track.format !== 'text' || !track.external || timings[track.id]) return;
    autoSynced.current.add(track.id);
    api
      .syncSubtitles(id, {
        session_id: source.play.session_id,
        track: track.id,
        automatic: true,
        audio_stream: source.play.selected_audio === null ? undefined : source.play.selected_audio,
      })
      .then((result) => {
        const timing = result.timing;
        if (!timing) return;
        // A change made in the player meanwhile wins.
        setTimings((current) => (current[track.id] ? current : { ...current, [track.id]: timing }));
        if (result.result === 'synced' && subtitleRef.current === track.id) {
          setTimingNotice(syncedNotice(timing));
          window.setTimeout(() => setTimingNotice(null), NOTICE_MS);
        }
      })
      .catch(() => undefined);
  }, [subtitleId, tracks, source]);

  // Load the cues of the chosen text track.
  useEffect(() => {
    setCueIndex(null);
    setSubtitleNotice(null);
    const track = subtitleId ? tracks.find((t) => t.id === subtitleId) : undefined;
    if (!track || track.format !== 'text' || !track.url) return;
    const url = serverPath(track.url);
    let cancelled = false;
    let retryTimer: number | undefined;
    // Embedded subtitles are read out of the whole video file the first
    // time, which can take a while.
    const noticeTimer = window.setTimeout(() => {
      if (!cancelled) setSubtitleNotice('Loading subtitles…');
    }, 1500);
    const load = (attempt: number) => {
      fetch(url)
        .then((response) => {
          if (!response.ok) throw new Error(`HTTP ${response.status}`);
          return response.text();
        })
        .then((text) => {
          if (cancelled) return;
          window.clearTimeout(noticeTimer);
          setSubtitleNotice(null);
          setCueIndex(new CueIndex(parseVtt(text)));
        })
        .catch(() => {
          if (cancelled) return;
          if (attempt < SUBTITLE_RETRIES) {
            retryTimer = window.setTimeout(() => load(attempt + 1), 2000 * attempt);
            return;
          }
          window.clearTimeout(noticeTimer);
          setSubtitleNotice("Subtitles couldn't be loaded");
          retryTimer = window.setTimeout(() => setSubtitleNotice(null), NOTICE_MS);
        });
    };
    load(1);
    return () => {
      cancelled = true;
      window.clearTimeout(noticeTimer);
      window.clearTimeout(retryTimer);
    };
  }, [tracks, subtitleId]);

  // Show the cues for the current time, checking every frame so they appear
  // on time (timeupdate only fires a few times a second).
  useEffect(() => {
    const video = videoRef.current;
    setActiveCues([]);
    if (!video || !cueIndex || !cueIndex.size) return;
    let frame = 0;
    let shown: Cue[] = [];
    const tick = () => {
      const now = cueIndex.at(subtitleTime(video));
      if (now.length !== shown.length || now.some((cue, i) => cue !== shown[i])) {
        shown = now;
        setActiveCues(now);
      }
      frame = window.requestAnimationFrame(tick);
    };
    tick();
    return () => window.cancelAnimationFrame(frame);
  }, [cueIndex]);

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
    const at = position(video);
    if (!force && Math.abs(at - lastReported.current) < 1) return;
    lastReported.current = at;
    const total = source.play.duration_secs || (isFinite(video.duration) ? video.duration - timelineStart.current : null);
    api.progress(id, at, total).catch(() => undefined);
  };

  useInterval(() => {
    if (!paused) report();
  }, PROGRESS_EVERY_MS);

  useEffect(() => {
    return () => {
      const video = videoRef.current;
      if (video && position(video) > 0) {
        sendProgressBeacon(id, position(video), isFinite(video.duration) ? video.duration - timelineStart.current : null);
      }
    };
  }, [id]);

  // ----- video events -----

  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    const onTime = () => setTime(position(video));
    const onDuration = () => {
      if (isFinite(video.duration)) setDuration(video.duration - timelineStart.current);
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
      if (!upNext.ended()) goBack();
    };
    const onError = () => {
      if (!source) return;
      if (source.play.method === 'direct' && !triedTranscode.current) {
        // The browser couldn't play the original file after all.
        triedTranscode.current = true;
        startSession(position(video) || source.start, {
          subtitle: subtitleRef.current || 'none',
        });
      } else if (source.play.method === 'direct') {
        setError("This file can't be played.");
      } else if (usesNativeHls()) {
        // Native HLS (hls.js reports its own errors).
        encodeInstead(video, source);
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
    const base = pendingSeekRef.current ?? position(video);
    const target = Math.max(0, Math.min(totalDuration > 0 ? totalDuration - 1 : Infinity, base + delta));
    pendingSeekRef.current = target;
    setPendingSeek(target);
    showOverlay();
    window.clearTimeout(seekTimer.current);
    seekTimer.current = window.setTimeout(() => {
      seekVideo(video, target);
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
  const dialogOpen = audioDialog || subtitleDialog || onlineDialog || timingDialog;

  // The next episode, offered near the end and started when this one ends.
  const upNext = useUpNext({
    itemId: id,
    next: item?.next_episode,
    time,
    duration: totalDuration,
    controlsShown: overlay,
    hideControls: () => setOverlay(false),
    hidden: dialogOpen || !!error,
    leave: stop,
  });

  // Hide the controls again after a choice that didn't restart playback.
  useEffect(() => {
    const video = videoRef.current;
    if (!dialogOpen && video && !video.paused) scheduleHide();
  }, [dialogOpen]);
  useEffect(() => {
    return pushBackHandler(() => {
      if (dialogOpen) return false;
      stop();
      return true;
    });
  }, [dialogOpen, source]);

  // Keys handled before the global arrow-key navigation.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (dialogOpen) return;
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
        case KEY.SUBTITLES:
        case KEY.C:
          consume();
          if (source) {
            showOverlay(false);
            setSubtitleDialog(true);
          }
          return;
      }
      const dir = directionOf(event);
      if (!overlay) {
        // The up-next card takes Left, Right and OK.
        if (upNext.active && (dir === 'left' || dir === 'right' || code === KEY.ENTER)) return;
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
  }, [overlay, paused, dialogOpen, pendingSeek, totalDuration, source, upNext.active]);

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
    startSession(video ? position(video) : 0, { audio_stream: index, subtitle: subtitleRef.current || 'none' });
  };

  const chooseSubtitle = (track: SubtitleTrack | null) => {
    setSubtitleDialog(false);
    if (!source) return;
    api.setPreferences({ subtitle_language: preferenceFor(track) }).catch(() => undefined);
    const current = tracks.find((t) => t.id === subtitleRef.current);
    const burnedIn = current && current.format === 'image';
    if (burnedIn || (track && track.format === 'image')) {
      // Burned-in subtitles need a new transcode.
      const video = videoRef.current;
      startSession(video ? position(video) : source.start, {
        audio_stream: source.play.selected_audio === null ? undefined : source.play.selected_audio,
        subtitle: track ? track.id : 'none',
      });
      return;
    }
    subtitleRef.current = track ? track.id : null;
    setSubtitleId(subtitleRef.current);
  };

  // A downloaded subtitle joins the list and is shown straight away.
  const onlineDownloaded = (result: SubtitleDownload) => {
    setOnlineDialog(false);
    if (!result.subtitles || !result.track_id) return;
    const track = result.subtitles.find((t) => t.id === result.track_id) || null;
    setTracks(result.subtitles);
    // A new download replaces an earlier one with the same name.
    const downloaded = result.track_id;
    setTimings((current) => {
      const next = { ...current, ...timingsOf(result.subtitles || []) };
      delete next[downloaded];
      return next;
    });
    autoSynced.current.delete(downloaded);
    if (track) {
      api.setPreferences({ subtitle_language: preferenceFor(track) }).catch(() => undefined);
      subtitleRef.current = track.id;
      setSubtitleId(track.id);
    }
  };

  // ----- subtitle timing -----

  const saveTiming = (trackId: string, timing: SubtitleTiming) => {
    if (!source) return;
    window.clearTimeout(timingSaveTimer.current);
    timingSaveTimer.current = window.setTimeout(() => {
      api
        .setSubtitleTiming(id, {
          session_id: source.play.session_id,
          track: trackId,
          offset: timing.offset,
          speed: timing.speed,
        })
        .catch(() => undefined);
    }, TIMING_SAVE_MS);
  };

  const setTiming = (timing: SubtitleTiming) => {
    const trackId = subtitleRef.current;
    if (!trackId) return;
    setTimings((current) => ({ ...current, [trackId]: timing }));
    timingRef.current = timing;
    saveTiming(trackId, timing);
  };

  const shiftSubtitles = (delta: number) => {
    const current = timingRef.current || { offset: 0, speed: 1, manual: true };
    const offset = Math.round((current.offset + delta) * 1000) / 1000;
    setSyncState({ busy: false, message: null });
    setTiming({ ...current, offset, manual: true });
  };

  const resetSubtitleTiming = () => {
    const current = timingRef.current;
    setSyncState({ busy: false, message: null });
    setTiming({ offset: 0, speed: 1, manual: true, sync: current ? current.sync : undefined });
  };

  const syncSubtitles = () => {
    const trackId = subtitleRef.current;
    if (!source || !trackId) return;
    window.clearTimeout(timingSaveTimer.current);
    setSyncState({ busy: true, message: 'Listening to the audio. This can take a minute.' });
    api
      .syncSubtitles(id, {
        session_id: source.play.session_id,
        track: trackId,
        automatic: false,
        audio_stream: source.play.selected_audio === null ? undefined : source.play.selected_audio,
      })
      .then((result) => {
        const timing = result.timing;
        if (timing) {
          setTimings((current) => ({ ...current, [trackId]: timing }));
          if (subtitleRef.current === trackId) timingRef.current = timing;
        }
        const message =
          result.result === 'synced'
            ? `Synced to the speech: ${describeTiming(timing).toLowerCase()}.`
            : result.result === 'in_sync'
              ? 'These subtitles already match the speech.'
              : "These subtitles don't clearly match the speech, so the timing wasn't changed. They may be for another version of the video.";
        setSyncState({ busy: false, message });
      })
      .catch((err) => setSyncState({ busy: false, message: (err as Error).message }));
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
      {(activeCues.length > 0 || subtitleNotice || timingNotice) && !error && (
        <div class="player-subs" aria-hidden="true">
          {(subtitleNotice || timingNotice) && <div class="player-subs-notice">{subtitleNotice || timingNotice}</div>}
          {activeCues.map((cue, i) => (
            <div key={i} class="player-cue">
              {cue.lines.map((line, j) => (
                <div key={j} class="player-cue-line">
                  <span>
                    {line.map((run, k) => (
                      <span
                        key={k}
                        class={[run.italic ? 'cue-i' : '', run.bold ? 'cue-b' : '', run.underline ? 'cue-u' : '']
                          .join(' ')
                          .trim()}
                      >
                        {run.text}
                      </span>
                    ))}
                  </span>
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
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
      {upNext.card}
      {!error && (
        <div class="player-overlay" data-nav-scope={overlay ? '' : undefined}>
          <div class="player-top">
            <button class="icon-btn player-back focusable" aria-label="Back" title="Back" onClick={stop}>
              {Icon.arrowBack}
            </button>
            <div class="player-heading">
              <div class="player-title">{title}</div>
              {subtitle && <div class="player-subtitle">{subtitle}</div>}
              {source && source.play.method === 'hls' && (
                <div class="player-badge">{source.play.copy_video ? 'Direct stream' : 'Transcoding'}</div>
              )}
            </div>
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
                if (video && totalDuration) seekVideo(video, ratio * totalDuration);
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
              <button class="icon-btn focusable" aria-label="Forward 10 seconds" onClick={() => seekBy(SEEK_STEP)}>
                {Icon.fwd10}
              </button>
              {source && source.play.audio_streams.length > 1 && (
                <button class="icon-btn focusable" aria-label="Audio track" onClick={() => setAudioDialog(true)}>
                  {Icon.audio}
                </button>
              )}
              {source && (
                <button
                  class={`icon-btn focusable${subtitleId ? ' icon-btn-on' : ''}`}
                  aria-label="Subtitles"
                  title="Subtitles"
                  onClick={() => setSubtitleDialog(true)}
                >
                  {Icon.subtitles}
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
      {subtitleDialog && source && (
        <SubtitlePicker
          tracks={tracks}
          selected={subtitleId}
          online={source.play.online_subtitles}
          onChoose={chooseSubtitle}
          onSearchOnline={() => {
            setSubtitleDialog(false);
            setOnlineDialog(true);
          }}
          onTiming={() => {
            setSubtitleDialog(false);
            setSyncState({ busy: false, message: null });
            setTimingDialog(true);
          }}
          onClose={() => setSubtitleDialog(false)}
        />
      )}
      {timingDialog && source && subtitleId && (
        <SubtitleTimingDialog
          timing={timings[subtitleId] || null}
          sync={syncState}
          onShift={shiftSubtitles}
          onSync={syncSubtitles}
          onReset={resetSubtitleTiming}
          onClose={() => setTimingDialog(false)}
        />
      )}
      {onlineDialog && source && (
        <OnlineSubtitlesDialog
          itemId={id}
          fileId={source.play.file.id}
          sessionId={source.play.session_id}
          onDownloaded={onlineDownloaded}
          onClose={() => setOnlineDialog(false)}
        />
      )}
    </div>
  );
}

/** Stored timings of the tracks that have one, by track id. */
function timingsOf(tracks: SubtitleTrack[]): Record<string, SubtitleTiming> {
  const timings: Record<string, SubtitleTiming> = {};
  for (const track of tracks) {
    if (track.timing) timings[track.id] = track.timing;
  }
  return timings;
}

/** The file's subtitle tracks, and a way to find more online. */
function SubtitlePicker({
  tracks,
  selected,
  online,
  onChoose,
  onSearchOnline,
  onTiming,
  onClose,
}: {
  tracks: SubtitleTrack[];
  selected: string | null;
  online: boolean;
  onChoose: (track: SubtitleTrack | null) => void;
  onSearchOnline: () => void;
  onTiming: () => void;
  onClose: () => void;
}) {
  const none = tracks.length === 0;
  const shown = tracks.find((t) => t.id === selected);
  return (
    <Dialog title="Subtitles" onClose={onClose}>
      {none && <p class="muted subtitle-picker-note">This video has no subtitles.</p>}
      <div class="option-list">
        {!none && (
          <button
            class={`option focusable${selected === null ? ' active' : ''}`}
            data-autofocus={selected === null ? '' : undefined}
            onClick={() => onChoose(null)}
          >
            Off
          </button>
        )}
        {tracks.map((track) => (
          <button
            key={track.id}
            class={`option focusable${track.id === selected ? ' active' : ''}`}
            data-autofocus={track.id === selected ? '' : undefined}
            onClick={() => onChoose(track)}
          >
            {subtitleLabel(track)}
          </button>
        ))}
        {shown && shown.format === 'text' && (
          <button class="option focusable option-action" onClick={onTiming}>
            Timing…
          </button>
        )}
        {online && (
          <button class="option focusable option-action" data-autofocus={none ? '' : undefined} onClick={onSearchOnline}>
            Search online…
          </button>
        )}
      </div>
      {!online && (
        <p class="muted subtitle-picker-note">
          {none ? 'To find subtitles online, an admin' : 'To find more subtitles online, an admin'} can add a SubDL
          key under Settings, Subtitles.
        </p>
      )}
      {none && !online && (
        <div class="dialog-actions">
          <Button autofocus onClick={onClose}>
            Close
          </Button>
        </div>
      )}
    </Dialog>
  );
}

/** Moving the subtitles earlier or later, or syncing them to the speech,
    while they keep showing over the video. */
function SubtitleTimingDialog({
  timing,
  sync,
  onShift,
  onSync,
  onReset,
  onClose,
}: {
  timing: SubtitleTiming | null;
  sync: { busy: boolean; message: string | null };
  onShift: (delta: number) => void;
  onSync: () => void;
  onReset: () => void;
  onClose: () => void;
}) {
  const steps = [-TIMING_BIG_STEP, -TIMING_STEP, TIMING_STEP, TIMING_BIG_STEP];
  return (
    <Dialog title="Subtitle timing" onClose={onClose} clear>
      <p class="timing-status">{describeTiming(timing)}</p>
      <div class="timing-steps" data-nav-group="subtitle-timing">
        {steps.map((delta) => (
          <button
            key={delta}
            class="btn focusable timing-step"
            data-autofocus={delta === TIMING_STEP ? '' : undefined}
            aria-label={`${Math.abs(delta)} seconds ${delta > 0 ? 'later' : 'earlier'}`}
            onClick={() => onShift(delta)}
          >
            {delta > 0 ? '+' : '−'}
            {Math.abs(delta)} s
          </button>
        ))}
      </div>
      <p class="muted timing-hint">− shows them earlier, + later.</p>
      {sync.message && <p class="timing-message">{sync.message}</p>}
      <div class="dialog-actions" data-nav-group="subtitle-timing-actions">
        <Button onClick={onSync} disabled={sync.busy}>
          {sync.busy ? 'Syncing…' : 'Sync with the speech'}
        </Button>
        {!isUnchanged(timing) && <Button onClick={onReset}>As in the file</Button>}
        <Button primary onClick={onClose}>
          Done
        </Button>
      </div>
    </Dialog>
  );
}

// Full-screen video player with remote-friendly controls.
//
// Remote / keyboard:
//   OK or Space      play / pause (and show the controls)
//   Left / Right     seek 10 s back / forward (when the controls are hidden
//                    or the progress bar is focused)
//   Up / Down        show the controls
//   Back             hide the controls, then leave the player (the Back
//                    button at the top left leaves straight away)
//   Media keys       play, pause, stop, rewind, fast-forward; previous and
//                    next track go back to the beginning and skip to the end
//   Subtitle key, C  choose subtitles
//   F                full screen (in a browser; double-clicking the video
//                    does the same)
//
// Skip to the end counts the video as watched and goes on to the next
// episode, or leaves the player when there's none, as at the end.
//
// Casting: the cast button plays the video on a Chromecast (through the
// server, or from Chrome itself on an HTTPS page, or else by the browser
// sending this video element there, as Edge can) or, in Safari, with
// AirPlay. While a Chromecast plays it, the player shows that and its
// controls drive the Chromecast.

import type Hls from 'hls.js';
import { useCallback, useEffect, useMemo, useRef, useState } from 'preact/hooks';

import {
  type CastDevices,
  type CastStatus,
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
import { type AssScript, looksLikeAss, parseAss } from '../ass';
import { detectCapabilities, usesNativeHls } from '../capabilities';
import { AssSubtitles } from '../components/AssSubtitles';
import {
  type CastTarget,
  type RemotePlaybackState,
  airPlayCompatible,
  airPlayRequest,
  airPlaySupported,
  browserName,
  castEnded,
  castTarget,
  caster,
  chromeTarget,
  hasTextSubtitles,
  isAirPlaying,
  remotePlayback,
  serverOrigin,
  setBrowserCasting,
  setCastTarget,
  showAirPlayPicker,
  takeBrowserCasting,
} from '../cast';
import { loadChromeCast, pickChromecast, watchCastsStartedElsewhere, watchChromecasts } from '../chromecast';
import { CastDialog, CastScreen } from '../components/Cast';
import { OnlineSubtitlesDialog } from '../components/OnlineSubtitles';
import { useSkip } from '../components/Skip';
import { useUpNext } from '../components/UpNext';
import { Button, Dialog, Icon, Spinner } from '../components/ui';
import { episodeCode, formatDuration, languageName } from '../format';
import { exitFullscreen, fullscreenSupported, isFullscreen, onFullscreenChange, toggleFullscreen } from '../fullscreen';
import { useInterval } from '../hooks';
import { KEY, directionOf, focusElement, isBackKey, pushBackHandler } from '../nav';
import { goBack } from '../router';
import {
  type Cue,
  CueIndex,
  describeTiming,
  isUnchanged,
  loadSubtitleText,
  parseVtt,
  preferenceFor,
  subtitleLabel,
  syncedNotice,
} from '../subtitles';

const HIDE_AFTER_MS = 4000;
const SEEK_STEP = 10;
const PROGRESS_EVERY_MS = 10000;
const NOTICE_MS = 5000;
const CAST_POLL_MS = 1000;
/** Subtitle timing steps in seconds, and how long after the last press the
    timing is saved. */
const TIMING_STEP = 0.1;
const TIMING_BIG_STEP = 1;
const TIMING_SAVE_MS = 800;
/** How long direct play waits for the first frame before starting anyway. */
const FIRST_FRAME_WAIT_MS = 3000;
/** Playback stuck this long with video loaded past it gets a skip forward
    of STUCK_SKIP_SECS (more each time it stays stuck), at most
    STUCK_MAX_SKIPS times in a row. */
const STUCK_MS = 2000;
const STUCK_SKIP_SECS = 0.5;
const STUCK_MAX_SKIPS = 3;

interface Source {
  play: PlayResponse;
  start: number;
  /** Load it paused (after casting ends, say). */
  paused?: boolean;
  /** Playing on a Chromecast instead of here. */
  remote?: CastTarget;
  /** Started for AirPlay: in formats an Apple TV plays, with text subtitles in the HLS playlist. */
  airPlay?: boolean;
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
  const [onlineDialog, setOnlineDialog] = useState(false);
  const [timingDialog, setTimingDialog] = useState(false);
  // The file's subtitle tracks; grows when subtitles are downloaded.
  const [tracks, setTracks] = useState<SubtitleTrack[]>([]);
  // The subtitle track shown; text tracks are drawn here, image tracks are
  // burned into the video by the server.
  const [subtitleId, setSubtitleId] = useState<string | null>(null);
  const [cueIndex, setCueIndex] = useState<CueIndex | null>(null);
  // An ASS/SSA track, drawn with its own styling and positions instead.
  const [assScript, setAssScript] = useState<AssScript | null>(null);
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
  // Set by Skip to the end: the progress saved from then on is the end,
  // wherever the video element still is.
  const skippedToEnd = useRef(false);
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
  // Casting.
  const [castDialog, setCastDialog] = useState(false);
  const [castDevices, setCastDevices] = useState<CastDevices | null>(null);
  const [castStatus, setCastStatus] = useState<CastStatus | null>(null);
  const [airPlayAvailable, setAirPlayAvailable] = useState(false);
  // Chrome sees Chromecasts it can cast to itself (HTTPS pages only).
  const [chromecasts, setChromecasts] = useState(false);
  // The browser can send this video element to a Chromecast itself (Edge,
  // say), and whether it does now: it plays there, driven from here.
  const [browserCastAvailable, setBrowserCastAvailable] = useState(false);
  const [browserCast, setBrowserCast] = useState<RemotePlaybackState>('disconnected');
  const [airPlaying, setAirPlaying] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const airPlayingRef = useRef(false);
  // The Chromecast's position, as last reported.
  const remoteTime = useRef(0);
  // The session whose end was handled, so it's handled once.
  const castEndHandled = useRef<string | null>(null);
  // Casts being started. Meanwhile the device's status still describes
  // what it played before, which ends when the new one starts.
  const castStarting = useRef(0);
  const remote = source && source.remote ? source.remote : null;
  // For event handlers set up once.
  const latestSource = useRef(source);
  latestSource.current = source;
  // Whether the Chromecast plays, for timers; null when not casting.
  const castPlaying = useRef<boolean | null>(null);
  // Full screen, in a browser (TV apps fill the screen already).
  const canFullscreen = useMemo(fullscreenSupported, []);
  const [fullscreen, setFullscreen] = useState(isFullscreen);
  useEffect(() => {
    const stopListening = onFullscreenChange(() => setFullscreen(isFullscreen()));
    return () => {
      stopListening();
      // The next episode stays full screen; leaving the player leaves it.
      if (window.location.hash.indexOf('#/play/') !== 0) exitFullscreen();
    };
  }, []);

  // ----- starting playback -----

  const startSession = async (startAt: number, options: PlayOptions = {}, paused = false) => {
    setError(null);
    setBuffering(true);
    // While AirPlaying, the Apple TV fetches the stream itself.
    const airPlay = airPlayingRef.current;
    const current = latestSource.current;
    try {
      const play = await api.play(id, {
        ...(airPlay
          ? airPlayRequest(!!current && hasTextSubtitles(current.play))
          : { capabilities: detectCapabilities() }),
        ...options,
        force_transcode: triedTranscode.current || options.force_transcode,
      });
      setSource({ play, start: startAt, paused, airPlay });
    } catch (err) {
      setError((err as Error).message);
    }
  };

  // Plays the item on a Chromecast; the local video stops once it does.
  const castTo = async (target: CastTarget, startAt: number, options: PlayOptions = {}) => {
    setError(null);
    setBuffering(true);
    showNotice(`Connecting to ${target.name}…`, 30000);
    castStarting.current += 1;
    const previous = latestSource.current ? latestSource.current.remote : undefined;
    try {
      const status = await caster(target).play({
        item_id: id,
        start_secs: startAt,
        origin: serverOrigin(),
        ...options,
      });
      castStarting.current -= 1;
      if (previous && (previous.id !== target.id || !!previous.chrome !== !!target.chrome)) {
        // Moved to another screen: the video stops on the one before.
        caster(previous)
          .control('stop')
          .catch(() => undefined);
      }
      setNotice(null);
      setCastTarget(target);
      castEndHandled.current = null;
      remoteTime.current = status.position_secs;
      setCastStatus(status);
      setTime(status.position_secs);
      setSource({ play: status.play, start: startAt, remote: target });
    } catch (err) {
      castStarting.current -= 1;
      setBuffering(false);
      showNotice(`Couldn't play on ${target.name}: ${(err as Error).message}`);
      throw err;
    }
  };

  const noticeTimer = useRef<number | undefined>(undefined);
  function showNotice(text: string, ms = NOTICE_MS * 2) {
    window.clearTimeout(noticeTimer.current);
    setNotice(text);
    noticeTimer.current = window.setTimeout(() => setNotice(null), ms);
  }
  useEffect(() => () => window.clearTimeout(noticeTimer.current), []);

  useEffect(() => {
    api.item(id).then(setItem).catch(() => undefined);
    api.castDevices().then(setCastDevices).catch(() => undefined);
    const target = castTarget();
    if (!target) {
      // The browser sent the last video to a Chromecast: wait for the cast
      // button rather than play here.
      const wasCasting = takeBrowserCasting();
      startSession(start ?? 0, {}, wasCasting);
      if (wasCasting) showNotice('Press Cast to keep watching on your TV', 20000);
      return;
    }
    // While casting, what's played goes to the same device (unless it's
    // playing there already), until it's stopped there.
    caster(target)
      .status()
      .then((status) => {
        if (status && status.item_id === id && !castEnded(status.state)) {
          remoteTime.current = status.position_secs;
          setCastStatus(status);
          setTime(status.position_secs);
          setSource({ play: status.play, start: status.position_secs, remote: target });
          return;
        }
        if (status && (status.state === 'stopped' || status.state === 'interrupted')) {
          setCastTarget(null);
          startSession(start ?? 0);
          return;
        }
        return castTo(target, start ?? 0);
      })
      .catch(() => {
        setCastTarget(null);
        startSession(start ?? 0);
      });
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
    if (!video || !source || source.remote) return;
    const url = serverPath(source.play.url);
    let cancelled = false;
    let hls: Hls | null = null;
    let recoveries = 0;
    let firstFrameTimer: number | undefined;
    timelineStart.current = 0;

    const begin = () => {
      if (source.paused) {
        setBuffering(false);
        setPaused(true);
        showOverlay(false);
        return;
      }
      video.play().catch(() => {
        // Autoplay was blocked; wait for the user to press play.
        setPaused(true);
        showOverlay();
      });
    };

    if (source.play.method === 'direct') {
      video.src = url;
      // Chrome plays a file on its own timestamps, and only says where they
      // start once the first frame is in (currentTime is still 0 before):
      // find that out before seeking to where to resume.
      let started = false;
      const onFirstFrame = () => {
        if (started || cancelled) return;
        started = true;
        window.clearTimeout(firstFrameTimer);
        timelineStart.current = video.currentTime > 0.05 ? video.currentTime : 0;
        if (isFinite(video.duration)) setDuration(video.duration - timelineStart.current);
        if (source.start > 0) seekVideo(video, source.start);
        begin();
      };
      // Some browsers load no frame before playing (iOS ignores preload).
      const onMeta = () => {
        if (!cancelled) firstFrameTimer = window.setTimeout(onFirstFrame, FIRST_FRAME_WAIT_MS);
      };
      video.addEventListener('loadedmetadata', onMeta, { once: true });
      video.addEventListener('loadeddata', onFirstFrame, { once: true });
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
      window.clearTimeout(firstFrameTimer);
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

  // The file's stored picture size: ASS text keeps its shape in it (wider
  // on anamorphic video), and some scripts size outlines by it.
  const pictureSize = useMemo(() => {
    const file = source && source.play.file;
    return file && file.width && file.height ? { width: file.width, height: file.height } : null;
  }, [source]);

  // Where subtitles are in their own timeline: the position in the video,
  // moved by the track's timing when it has one.
  const subtitleTime = useCallback(() => {
    const video = videoRef.current;
    if (!video) return 0;
    const at = position(video);
    const timing = timingRef.current;
    return timing ? (at - timing.offset) / timing.speed : at;
  }, []);

  const timingNoticeTimer = useRef<number | undefined>(undefined);
  const showTimingNotice = (text: string, ms: number) => {
    window.clearTimeout(timingNoticeTimer.current);
    setTimingNotice(text);
    timingNoticeTimer.current = window.setTimeout(() => setTimingNotice(null), ms);
  };
  useEffect(() => () => window.clearTimeout(timingNoticeTimer.current), []);

  // A subtitle file shown for the first time is synced to the speech by
  // the server, which leaves it alone when it already matches.
  useEffect(() => {
    if (!source || source.remote || !subtitleId || autoSynced.current.has(subtitleId)) return;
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
        if (subtitleRef.current !== track.id) return;
        if (result.result === 'synced') {
          showTimingNotice(syncedNotice(timing), NOTICE_MS);
        } else if (result.result === 'unsure' && !track.forced) {
          // Most often subtitles for another episode, or another cut.
          showTimingNotice(
            "These subtitles don't match the speech. They may be for another episode or version.",
            NOTICE_MS * 2,
          );
        }
      })
      .catch(() => undefined);
  }, [subtitleId, tracks, source]);

  // Load the cues of the chosen text track. Embedded subtitles of a large
  // file can take a while to read; the cues found so far show meanwhile.
  useEffect(() => {
    setCueIndex(null);
    setAssScript(null);
    setSubtitleNotice(null);
    const track = subtitleId ? tracks.find((t) => t.id === subtitleId) : undefined;
    if (!track || track.format !== 'text' || !track.url) return;
    const video = videoRef.current;
    const at = video && video.currentTime > 0 ? position(video) : source ? source.start : 0;
    let loaded = false;
    let hideTimer: number | undefined;
    const noticeTimer = window.setTimeout(() => {
      if (!loaded) setSubtitleNotice('Loading subtitles…');
    }, 1500);
    const stop = loadSubtitleText(
      serverPath(track.url),
      at,
      (text, complete) => {
        const script = looksLikeAss(text) ? parseAss(text) : null;
        const index = script ? null : new CueIndex(parseVtt(text));
        const found = script ? script.events.length : index ? index.size : 0;
        if (!loaded && (found > 0 || complete)) {
          loaded = true;
          window.clearTimeout(noticeTimer);
          setSubtitleNotice(null);
        }
        if (script) setAssScript(script);
        else setCueIndex(index);
      },
      () => {
        window.clearTimeout(noticeTimer);
        setSubtitleNotice("Subtitles couldn't be loaded");
        hideTimer = window.setTimeout(() => setSubtitleNotice(null), NOTICE_MS);
      },
    );
    return () => {
      stop();
      window.clearTimeout(noticeTimer);
      window.clearTimeout(hideTimer);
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
      const now = cueIndex.at(subtitleTime());
      if (now.length !== shown.length || now.some((cue, i) => cue !== shown[i])) {
        shown = now;
        setActiveCues(now);
      }
      frame = window.requestAnimationFrame(tick);
    };
    tick();
    return () => window.cancelAnimationFrame(frame);
  }, [cueIndex, subtitleTime]);

  // Stop the server-side session when switching sources or leaving. A
  // cast keeps playing: the server ends its session.
  useEffect(() => {
    if (!source || source.remote) return;
    const sessionId = source.play.session_id;
    return () => stopPlaybackBeacon(sessionId);
  }, [source]);

  // ----- progress reporting -----

  // The position to save, and the video's length.
  const progressOf = (video: HTMLVideoElement, current: Source | null) => {
    const total =
      (current && current.play.duration_secs) || (isFinite(video.duration) ? video.duration - timelineStart.current : null);
    return { at: skippedToEnd.current && total ? total : position(video), total };
  };

  const report = (force = false) => {
    const video = videoRef.current;
    // The server saves a cast's progress itself.
    if (!video || !source || source.remote) return;
    const { at, total } = progressOf(video, source);
    if (!force && Math.abs(at - lastReported.current) < 1) return;
    lastReported.current = at;
    api.progress(id, at, total).catch(() => undefined);
  };

  useInterval(() => {
    if (!paused) report();
  }, PROGRESS_EVERY_MS);

  useEffect(() => {
    return () => {
      const video = videoRef.current;
      const current = latestSource.current;
      if (!video || (current && current.remote)) return;
      const { at, total } = progressOf(video, current);
      if (at > 0) sendProgressBeacon(id, at, total);
    };
  }, [id]);

  // ----- video events -----

  useEffect(() => {
    const video = videoRef.current;
    // While casting, the Chromecast's status drives these.
    if (!video || (source && source.remote)) return;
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

  // Getting past a spot where playback is stuck. LG's TVs stop at the
  // smallest gap in a stream's audio and wait there for good, with video
  // loaded past it; hls.js doesn't see such a gap, so it doesn't jump it.
  // Other browsers jump gaps themselves, or hls.js does, before this does.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !source || source.remote || source.play.method !== 'hls') return;
    let last = -1;
    let since = Date.now();
    let skips = 0;
    let skippedAt = 0;
    const check = () => {
      const now = Date.now();
      const at = video.currentTime;
      const halted = video.paused || video.seeking || video.ended || video.playbackRate === 0;
      if (halted || video.readyState === 0 || at !== last) {
        last = at;
        since = now;
        if (now - skippedAt > STUCK_MS * 5) skips = 0;
        return;
      }
      if (now - since < STUCK_MS || skips >= STUCK_MAX_SKIPS) return;
      const target = at + STUCK_SKIP_SECS * (skips + 1);
      if (!loadedAt(video, target)) return;
      skips += 1;
      skippedAt = now;
      since = now;
      console.warn(`Playback stuck at ${at.toFixed(3)} s; skipping to ${target.toFixed(3)} s`);
      video.currentTime = target;
    };
    const timer = window.setInterval(check, 500);
    return () => window.clearInterval(timer);
  }, [source]);

  // ----- casting -----

  // Follow the Chromecast: position, state, and how it ends.
  const onCastStatus = (target: CastTarget, status: CastStatus | null) => {
    if (!source || !source.remote) return;
    if (!status || status.item_id !== id) {
      endCast(`Something else is playing on ${target.name}`);
      return;
    }
    setCastStatus(status);
    if (status.play.session_id !== source.play.session_id) {
      // The server loaded it again (other subtitles, or an encoded stream).
      setSource({ ...source, play: status.play });
    }
    if (pendingSeekRef.current === null) {
      remoteTime.current = status.position_secs;
      setTime(status.position_secs);
    }
    if (status.duration_secs) setDuration(status.duration_secs);
    setPaused(status.state === 'paused');
    setBuffering(status.state === 'loading' || status.state === 'buffering');
    if (!castEnded(status.state) || castEndHandled.current === status.play.session_id) return;
    castEndHandled.current = status.play.session_id;
    if (status.state === 'finished') {
      // After Skip to the end, the next episode starts whatever autoplay says.
      const goingOn = skippedToEnd.current ? upNext.playNext() : upNext.ended();
      if (!goingOn) {
        setCastTarget(null);
        goBack();
      }
    } else {
      endCast(status.message || `Playback on ${target.name} stopped`, status.position_secs);
    }
  };
  const castHandler = useRef(onCastStatus);
  castHandler.current = onCastStatus;

  useEffect(() => {
    if (!source || !source.remote) {
      setCastStatus(null);
      return;
    }
    const target = source.remote;
    let cancelled = false;
    const poll = () =>
      caster(target)
        .status()
        .then((status) => {
          if (!cancelled && !castStarting.current) castHandler.current(target, status);
        })
        .catch(() => undefined);
    const timer = window.setInterval(poll, CAST_POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [source]);

  // The cast ended elsewhere: carry on here, paused.
  function endCast(message: string, position = remoteTime.current) {
    setCastTarget(null);
    showNotice(message);
    startSession(position, playOptions(), true);
  }

  // The current audio and subtitle choice, for a new session.
  function playOptions(): PlayOptions {
    return {
      file_id: source ? source.play.file.id : undefined,
      audio_stream: source && source.play.selected_audio !== null ? source.play.selected_audio : undefined,
      subtitle: subtitleRef.current || 'none',
    };
  }

  // Chrome may cast to Chromecasts it finds itself.
  const castEnabled = !!castDevices && castDevices.enabled;
  useEffect(() => {
    if (!castEnabled) return;
    let cancelled = false;
    let unwatch: (() => void) | null = null;
    loadChromeCast().then((available) => {
      if (available && !cancelled) unwatch = watchChromecasts(setChromecasts);
    });
    return () => {
      cancelled = true;
      if (unwatch) unwatch();
    };
  }, [castEnabled]);

  // The browser's own Cast menu can connect a Chromecast for this page (the
  // SDK offers it there) instead of Watchip's cast button: play on it.
  const onCastStartedElsewhere = (name: string) => {
    const current = latestSource.current;
    if (!current || castStarting.current) return;
    const casting = current.remote;
    if (casting && casting.chrome && casting.name === name) return;
    const video = videoRef.current;
    const at = casting ? remoteTime.current : video ? position(video) : current.start;
    castTo(chromeTarget(name), at, playOptions()).catch(() => undefined);
  };
  const startedElsewhereHandler = useRef(onCastStartedElsewhere);
  startedElsewhereHandler.current = onCastStartedElsewhere;
  useEffect(() => {
    if (!castEnabled) return;
    return watchCastsStartedElsewhere((name) => startedElsewhereHandler.current(name));
  }, [castEnabled]);

  // The browser may send the video element to a Chromecast itself. While it
  // does, the element plays there and the controls work as they do here.
  useEffect(() => {
    const video = videoRef.current;
    const remotely = video && castEnabled ? remotePlayback(video) : null;
    if (!remotely) return;
    let cancelled = false;
    let watchId: number | null = null;
    remotely
      .watchAvailability((available) => {
        if (!cancelled) setBrowserCastAvailable(available);
      })
      .then((id) => {
        watchId = id;
        if (cancelled) remotely.cancelWatchAvailability(id).catch(() => undefined);
      })
      // Some devices can't watch for Chromecasts.
      .catch(() => undefined);
    const onState = () => {
      if (!cancelled) setBrowserCast(remotely.state);
    };
    remotely.addEventListener('connecting', onState);
    remotely.addEventListener('connect', onState);
    remotely.addEventListener('disconnect', onState);
    onState();
    return () => {
      cancelled = true;
      // As the player closes: the next video waits for the cast button.
      setBrowserCasting(remotely.state !== 'disconnected');
      if (watchId !== null) remotely.cancelWatchAvailability(watchId).catch(() => undefined);
      remotely.removeEventListener('connecting', onState);
      remotely.removeEventListener('connect', onState);
      remotely.removeEventListener('disconnect', onState);
      setBrowserCastAvailable(false);
    };
  }, [castEnabled]);
  // Sent to a Chromecast by the browser (not while the server or Chrome casts).
  const browserCasting = browserCast !== 'disconnected' && !remote;

  const openCast = () => {
    api.castDevices().then(setCastDevices).catch(() => undefined);
    if (browserCasting) {
      // The browser's own dialog stops the cast or moves it.
      castWithBrowser();
      return;
    }
    const found = castDevices && castDevices.enabled ? castDevices.devices.length : 0;
    const video = videoRef.current;
    if (!found && !remote && video) {
      // Nothing else to choose from: the browser's own picker.
      if (airPlayAvailable) {
        showAirPlayPicker(video);
        return;
      }
      if (chromecasts) {
        castWithChrome();
        return;
      }
      if (browserCastAvailable) {
        castWithBrowser();
        return;
      }
    }
    showOverlay(false);
    setCastDialog(true);
  };

  // The browser's list of Chromecasts, to send this video element to one.
  // It has to open from the click itself.
  const castWithBrowser = () => {
    setCastDialog(false);
    const video = videoRef.current;
    const remotely = video ? remotePlayback(video) : null;
    if (!remotely) return;
    remotely.prompt().catch((err: Error) => {
      // Closed without choosing a device.
      if (err.name === 'NotAllowedError' || err.name === 'AbortError') return;
      showNotice(`${browserName()} couldn't cast this video${err.message ? `: ${err.message}` : ''}`);
    });
  };

  // Chrome's list of Chromecasts. It has to open from the click itself.
  const castWithChrome = () => {
    setCastDialog(false);
    // Meanwhile Chrome may end a cast it's switching away from.
    castStarting.current += 1;
    pickChromecast().then((name) => {
      castStarting.current -= 1;
      const current = latestSource.current;
      const casting = current ? current.remote : undefined;
      if (!name || (casting && casting.chrome && casting.name === name)) return;
      const video = videoRef.current;
      const at = casting ? remoteTime.current : video ? position(video) : 0;
      castTo(chromeTarget(name), at, playOptions()).catch(() => undefined);
    });
  };

  const castToDevice = (deviceId: string, name: string) => {
    setCastDialog(false);
    if (remote && remote.id === deviceId) return;
    const video = videoRef.current;
    const at = remote ? remoteTime.current : video ? position(video) : 0;
    castTo({ id: deviceId, name }, at, playOptions()).catch(() => undefined);
  };

  const playHere = () => {
    setCastDialog(false);
    if (!remote) return;
    const target = remote;
    setCastTarget(null);
    caster(target)
      .control('stop')
      .then((status) => startSession(status.position_secs, playOptions()))
      .catch(() => startSession(remoteTime.current, playOptions()));
  };

  const airPlay = () => {
    setCastDialog(false);
    const video = videoRef.current;
    if (video) showAirPlayPicker(video);
  };

  // AirPlay hands the stream's address to the Apple TV, which plays fewer
  // formats than Safari on a Mac, and which only gets subtitles from an HLS
  // playlist: switch to such a stream when needed.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !airPlaySupported()) return;
    const onAvailability = (event: Event) => {
      setAirPlayAvailable((event as Event & { availability?: string }).availability === 'available');
    };
    const onWireless = () => {
      const wireless = isAirPlaying(video);
      airPlayingRef.current = wireless;
      setAirPlaying(wireless);
      const current = latestSource.current;
      const suitable =
        !!current && (current.airPlay || (airPlayCompatible(current.play) && !hasTextSubtitles(current.play)));
      if (wireless && current && !current.remote && !suitable) {
        startSession(position(video) || current.start, {
          audio_stream: current.play.selected_audio === null ? undefined : current.play.selected_audio,
          subtitle: subtitleRef.current || 'none',
        });
      }
    };
    video.addEventListener('webkitplaybacktargetavailabilitychanged', onAvailability);
    video.addEventListener('webkitcurrentplaybacktargetiswirelesschanged', onWireless);
    return () => {
      video.removeEventListener('webkitplaybacktargetavailabilitychanged', onAvailability);
      video.removeEventListener('webkitcurrentplaybacktargetiswirelesschanged', onWireless);
    };
  }, []);

  // The playlist's subtitles, which Safari lists as text tracks: the Apple
  // TV shows the chosen one while AirPlaying. Here the player draws its own.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !source || !source.airPlay || !airPlaySupported()) return;
    const list = video.textTracks;
    const inPlaylist = source.play.subtitles.filter((track) => track.format === 'text');
    const apply = () => {
      const chosen = airPlaying ? inPlaylist.findIndex((track) => track.id === subtitleId) : -1;
      let n = 0;
      for (let i = 0; i < list.length; i++) {
        const track = list[i];
        if (track.kind !== 'subtitles' && track.kind !== 'captions') continue;
        const mode = n === chosen ? 'showing' : 'disabled';
        if (track.mode !== mode) track.mode = mode;
        n += 1;
      }
    };
    apply();
    list.addEventListener('addtrack', apply);
    list.addEventListener('change', apply);
    return () => {
      list.removeEventListener('addtrack', apply);
      list.removeEventListener('change', apply);
    };
  }, [source, airPlaying, subtitleId]);

  // ----- controls -----

  const totalDuration = duration || source?.play.duration_secs || 0;

  // Playing here, or on the Chromecast.
  castPlaying.current = remote ? !paused : null;
  const isPlaying = () => {
    const video = videoRef.current;
    return castPlaying.current !== null ? castPlaying.current : !!video && !video.paused;
  };

  function scheduleHide() {
    window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => {
      if (isPlaying()) setOverlay(false);
    }, HIDE_AFTER_MS);
  }

  function showOverlay(autoHide = true) {
    setOverlay(true);
    if (autoHide) scheduleHide();
    else window.clearTimeout(hideTimer.current);
  }

  const castCommand = (command: Promise<CastStatus>) => {
    command.then((status) => remote && castHandler.current(remote, status)).catch((err: Error) => showNotice(err.message));
  };

  // Once the episode has ended (Up next waits for an answer), Play starts
  // the next one: playing the ended video would start this one again.
  const playNextAfterEnd = () => {
    const video = videoRef.current;
    return !remote && !!video && video.ended && upNext.playNext();
  };

  const playNow = () => {
    if (remote) {
      setPaused(false);
      castCommand(caster(remote).control('play'));
    } else if (!playNextAfterEnd()) {
      videoRef.current?.play().catch(() => undefined);
    }
  };

  const pauseNow = () => {
    if (remote) {
      setPaused(true);
      castCommand(caster(remote).control('pause'));
    } else {
      videoRef.current?.pause();
    }
  };

  const togglePlay = () => {
    const video = videoRef.current;
    if (!video) return;
    if (remote) {
      if (paused) playNow();
      else pauseNow();
    } else if (video.paused) {
      if (playNextAfterEnd()) return;
      video.play().catch(() => undefined);
    } else video.pause();
    showOverlay();
  };

  const seekTo = (target: number) => {
    skippedToEnd.current = false;
    if (remote) {
      remoteTime.current = target;
      castCommand(caster(remote).seek(target));
      return;
    }
    const video = videoRef.current;
    if (video) seekVideo(video, target);
  };

  // Repeated presses add up; the seek happens once the presses stop.
  const seekBy = (delta: number) => {
    const video = videoRef.current;
    if (!video) return;
    const base = pendingSeekRef.current ?? (remote ? remoteTime.current : position(video));
    const target = Math.max(0, Math.min(totalDuration > 0 ? totalDuration - 1 : Infinity, base + delta));
    pendingSeekRef.current = target;
    setPendingSeek(target);
    showOverlay();
    window.clearTimeout(seekTimer.current);
    seekTimer.current = window.setTimeout(() => {
      seekTo(target);
      setTime(target);
      pendingSeekRef.current = null;
      setPendingSeek(null);
    }, 600);
  };

  const cancelPendingSeek = () => {
    window.clearTimeout(seekTimer.current);
    pendingSeekRef.current = null;
    setPendingSeek(null);
  };

  // Back to the beginning, still playing (or paused).
  const toStart = () => {
    cancelPendingSeek();
    seekTo(0);
    setTime(0);
    showOverlay();
  };

  // Skip to the end: the video counts as watched to the end, and the next
  // episode starts, or the player closes as at the end. A Chromecast plays
  // the last second instead and its end goes on from there; the server
  // saves that it was watched.
  const toEnd = () => {
    cancelPendingSeek();
    if (remote) {
      if (totalDuration <= 0) return;
      const end = Math.max(0, totalDuration - 1);
      seekTo(end);
      setTime(end);
      skippedToEnd.current = true;
      showOverlay();
      return;
    }
    skippedToEnd.current = true;
    const video = videoRef.current;
    if (video) video.pause();
    report(true);
    if (!upNext.playNext()) goBack();
  };

  const stop = () => {
    report(true);
    goBack();
  };

  // Back first hides the controls, then leaves.
  const dialogOpen = audioDialog || subtitleDialog || onlineDialog || castDialog || timingDialog;

  const markers = source ? source.play.markers : undefined;
  // The next episode, offered near the end (or when the credits start) and
  // started by itself.
  const upNext = useUpNext({
    itemId: id,
    next: item?.next_episode,
    time,
    duration: totalDuration,
    credits: markers ? markers.find((m) => m.kind === 'credits') : null,
    controlsShown: overlay,
    hideControls: () => setOverlay(false),
    hidden: dialogOpen || !!error,
    leave: stop,
  });
  // Skip intro.
  const skip = useSkip({
    markers,
    time,
    controlsShown: overlay,
    hidden: dialogOpen || !!error || upNext.active,
    seek: (to) => {
      seekTo(to);
      setTime(to);
    },
  });

  // Hide the controls again after a choice that didn't restart playback.
  useEffect(() => {
    if (!dialogOpen && isPlaying()) scheduleHide();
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
      // Esc leaves full screen first (most browsers keep that key to
      // themselves while full screen anyway).
      if (code === KEY.ESCAPE && isFullscreen()) {
        consume();
        exitFullscreen();
        return;
      }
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
          playNow();
          return;
        case KEY.PAUSE:
          consume();
          pauseNow();
          return;
        case KEY.PLAY_PAUSE:
        case KEY.TIZEN_PLAY_PAUSE:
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
        case KEY.PREVIOUS_TRACK:
        case KEY.TIZEN_PREVIOUS_TRACK:
          consume();
          toStart();
          return;
        case KEY.NEXT_TRACK:
        case KEY.TIZEN_NEXT_TRACK:
          consume();
          toEnd();
          return;
        case KEY.SUBTITLES:
        case KEY.TIZEN_CAPTION:
        case KEY.C:
          consume();
          if (source) {
            showOverlay(false);
            setSubtitleDialog(true);
          }
          return;
        case KEY.F:
          if (!canFullscreen || event.ctrlKey || event.metaKey || event.altKey) break;
          consume();
          toggleFullscreen();
          return;
      }
      const dir = directionOf(event);
      if (!overlay) {
        // The up-next card takes Left, Right and OK; the Skip button OK.
        if (upNext.active && (dir === 'left' || dir === 'right' || code === KEY.ENTER)) return;
        if (skip.active && code === KEY.ENTER) return;
        if (dir === 'left' || dir === 'right') {
          consume();
          seekBy(dir === 'left' ? -SEEK_STEP : SEEK_STEP);
          return;
        }
        if (dir || code === KEY.ENTER) {
          consume();
          if (code === KEY.ENTER) togglePlay();
          showOverlay();
          // Up next keeps the focus, so OK still plays the next episode.
          if (upNext.active) return;
          window.requestAnimationFrame(() => {
            const button = document.querySelector<HTMLElement>('.player-controls [data-autofocus]');
            if (button) focusElement(button);
          });
          return;
        }
      }
      showOverlay(isPlaying());
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [overlay, paused, dialogOpen, pendingSeek, totalDuration, source, upNext.active, skip.active]);

  // Focus the play button when the controls first appear, unless Up next
  // has the focus: OK then still plays the next episode, as on the card.
  useEffect(() => {
    if (!overlay) return;
    const active = document.activeElement;
    if (active && active.closest('.player-controls, .up-next')) return;
    const button = document.querySelector<HTMLElement>('.player-controls [data-autofocus]');
    if (button) focusElement(button);
  }, [overlay, source]);

  const switchAudio = (index: number) => {
    setAudioDialog(false);
    if (remote) {
      castTo(remote, remoteTime.current, { ...playOptions(), audio_stream: index }).catch(() => undefined);
      return;
    }
    const video = videoRef.current;
    startSession(video ? position(video) : 0, { audio_stream: index, subtitle: subtitleRef.current || 'none' });
  };

  // The Chromecast shows the subtitles itself; the server switches them.
  const castSubtitle = (track: SubtitleTrack | null) => {
    if (!remote) return;
    subtitleRef.current = track ? track.id : null;
    setSubtitleId(subtitleRef.current);
    castCommand(caster(remote).subtitle(track ? track.id : 'none'));
  };

  const chooseSubtitle = (track: SubtitleTrack | null) => {
    setSubtitleDialog(false);
    if (!source) return;
    api.setPreferences({ subtitle_language: preferenceFor(track) }).catch(() => undefined);
    if (remote) {
      castSubtitle(track);
      return;
    }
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
      if (remote) {
        castSubtitle(track);
        return;
      }
      if (airPlayingRef.current) {
        // It isn't in the playlist the Apple TV has.
        const video = videoRef.current;
        startSession(video ? position(video) : source ? source.start : 0, {
          ...playOptions(),
          subtitle: track.id,
        });
        return;
      }
      subtitleRef.current = track.id;
      setSubtitleId(track.id);
    }
  };

  // ----- subtitle timing -----

  const saveTiming = (trackId: string, timing: SubtitleTiming) => {
    if (!source) return;
    const sessionId = source.play.session_id;
    window.clearTimeout(timingSaveTimer.current);
    timingSaveTimer.current = window.setTimeout(() => {
      api
        .setSubtitleTiming(id, { session_id: sessionId, track: trackId, offset: timing.offset, speed: timing.speed })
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
  const toEndLabel = item && item.next_episode ? 'Next episode' : 'Skip to the end';
  const subtitleShown = subtitleId ? tracks.find((t) => t.id === subtitleId) : undefined;

  return (
    <div
      class={`player${overlay ? ' show-controls' : ''}`}
      // Arrow keys stay in the player: in its controls and Up next while
      // they show (dialogs and Up next on its own have scopes of their own).
      data-nav-scope
      onMouseMove={() => showOverlay(!paused)}
      onClick={(e) => {
        if ((e.target as HTMLElement).tagName === 'VIDEO') togglePlay();
      }}
      // As in most players. Its two clicks paused and played again.
      onDblClick={(e) => {
        if (canFullscreen && (e.target as HTMLElement).tagName === 'VIDEO') toggleFullscreen();
      }}
    >
      <video ref={videoRef} class="player-video" playsInline preload="auto" {...{ 'x-webkit-airplay': 'allow' }} />
      {assScript && videoRef.current && !error && !remote && !airPlaying && !browserCasting && (
        <AssSubtitles
          script={assScript}
          video={videoRef.current}
          clock={subtitleTime}
          storage={pictureSize}
        />
      )}
      {remote && <CastScreen name={remote.name} state={castStatus ? castStatus.state : 'loading'} item={item} />}
      {airPlaying && !remote && <CastScreen name="AirPlay" state={paused ? 'paused' : null} item={item} />}
      {browserCasting && (
        <CastScreen
          name="your TV"
          state={browserCast === 'connecting' ? 'loading' : paused ? 'paused' : null}
          item={item}
          note={
            // Image subtitles are burned into the video; text ones are drawn here.
            subtitleShown && subtitleShown.format === 'text'
              ? `${browserName()} can't send the subtitles along. To see them on the TV, cast from Chrome.`
              : undefined
          }
        />
      )}
      {notice && (
        <div class="player-notice" role="status">
          <span>{notice}</span>
        </div>
      )}
      {(activeCues.length > 0 || subtitleNotice || timingNotice) && !error && !remote && !airPlaying && !browserCasting && (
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
      {skip.button}
      {!error && (
        <div class="player-overlay">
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
                } else if (e.keyCode === KEY.ENTER) {
                  // OK plays or pauses. Left to the remote, it became a
                  // click at x = 0, which went back to the beginning.
                  e.preventDefault();
                  togglePlay();
                }
              }}
              onClick={(e) => {
                const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
                const ratio = ((e as MouseEvent).clientX - rect.left) / rect.width;
                if (totalDuration) seekTo(ratio * totalDuration);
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
              <div class="player-transport">
                <button class="icon-btn focusable" aria-label="Back to the beginning" title="Back to the beginning" onClick={toStart}>
                  {Icon.toStart}
                </button>
                <button class="icon-btn focusable" aria-label="Back 10 seconds" onClick={() => seekBy(-SEEK_STEP)}>
                  {Icon.back10}
                </button>
                <button class="icon-btn icon-btn-large focusable" data-autofocus aria-label={paused ? 'Play' : 'Pause'} onClick={togglePlay}>
                  {paused ? Icon.play : Icon.pause}
                </button>
                <button class="icon-btn focusable" aria-label="Forward 10 seconds" onClick={() => seekBy(SEEK_STEP)}>
                  {Icon.fwd10}
                </button>
                <button class="icon-btn focusable" aria-label={toEndLabel} title={toEndLabel} onClick={toEnd}>
                  {Icon.toEnd}
                </button>
              </div>
              <div class="player-tools">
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
                {source &&
                  ((castDevices && castDevices.enabled && castDevices.devices.length > 0) ||
                    airPlayAvailable ||
                    chromecasts ||
                    browserCastAvailable ||
                    browserCasting ||
                    remote) && (
                  <button
                    class={`icon-btn focusable${remote || airPlaying || browserCasting ? ' icon-btn-on' : ''}`}
                    aria-label={
                      remote ? `Playing on ${remote.name}` : browserCasting ? 'Playing on your TV' : 'Play on another screen'
                    }
                    title="Cast"
                    onClick={openCast}
                  >
                    {Icon.cast}
                  </button>
                )}
                {canFullscreen && (
                  <button
                    class="icon-btn focusable"
                    aria-label={fullscreen ? 'Exit full screen' : 'Full screen'}
                    title={fullscreen ? 'Exit full screen' : 'Full screen'}
                    onClick={toggleFullscreen}
                  >
                    {fullscreen ? Icon.fullscreenExit : Icon.fullscreen}
                  </button>
                )}
              </div>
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
          onTiming={
            // A Chromecast or an Apple TV gets the timing with the video.
            remote || airPlaying
              ? undefined
              : () => {
                  setSubtitleDialog(false);
                  setSyncState({ busy: false, message: null });
                  setTimingDialog(true);
                }
          }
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
      {castDialog && (
        <CastDialog
          devices={castDevices}
          casting={remote}
          airPlay={airPlayAvailable}
          // The browser only sends a video playing here.
          chrome={chromecasts || (browserCastAvailable && !remote)}
          onLocal={playHere}
          onDevice={castToDevice}
          onAirPlay={airPlay}
          onChrome={chromecasts ? castWithChrome : castWithBrowser}
          onClose={() => setCastDialog(false)}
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

/** Whether the video has loaded `time` and a little after it. */
function loadedAt(video: HTMLVideoElement, time: number): boolean {
  const ranges = video.buffered;
  for (let i = 0; i < ranges.length; i++) {
    if (ranges.start(i) <= time && time < ranges.end(i) - 0.25) return true;
  }
  return false;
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
  /** Opens the timing of the shown text track; not offered while casting or AirPlaying. */
  onTiming?: () => void;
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
        {onTiming && shown && shown.format === 'text' && (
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

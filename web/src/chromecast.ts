// Casting from Chrome itself, with Google's Cast SDK (the Web Sender), for
// when Watchip can't reach the viewer's Chromecasts: a server out on the
// internet doesn't see the devices in a viewer's home, but the viewer's
// Chrome does. Chrome finds the Chromecast and has Google's Default Media
// Receiver on it load the stream from Watchip's public HTTPS address.
//
// Unlike the server's casts, such a cast belongs to this page: it saves the
// watch progress while the page stays open (and once more as it closes),
// and ends the playback session when the cast ends.
//
// Chrome only offers the SDK on HTTPS pages. It is Google's and loaded from
// Google when the player opens in Chrome over HTTPS; it isn't part of
// Watchip.

import {
  type Capabilities,
  type CastPlayOptions,
  type CastState,
  type CastStatus,
  type ItemDetail,
  type PlayResponse,
  api,
  getServerUrl,
  imageUrl,
  sendProgressBeacon,
} from './api';
import { languageName } from './format';

const SDK_URL = 'https://www.gstatic.com/cv/js/sender/v1/cast_sender.js?loadCastFramework=1';
const STORE_KEY = 'watchip.chromecast';
/** How often the watch progress is saved while a cast plays. */
const SAVE_EVERY_MS = 10000;
/** When the device fails on the original file or a copied stream within
    this long, it gets a fully encoded stream instead. */
const FALLBACK_WINDOW_MS = 120000;
/** Status right after loading can still be about what played before. */
const SETTLE_MS = 3000;
/** How long to wait for Chrome to rejoin a cast after the page reloads. */
const RESUME_WAIT_MS = 4000;

/** The cast target id of Chrome's casts (the device is Chrome's choice). */
export const CHROME_TARGET_ID = 'chrome';

/**
 * What the Default Media Receiver plays, as the server's own casts ask for
 * (`cast::capabilities`): H.264 or VP8 up to 1080p, and HLS with H.264 and
 * AAC in MPEG-TS.
 */
export const CHROMECAST_CAPABILITIES: Capabilities = {
  containers: ['mp4', 'webm'],
  video_codecs: ['h264', 'vp8'],
  audio_codecs: ['aac', 'mp3', 'opus', 'vorbis', 'flac'],
  max_width: 1920,
  max_height: 1080,
  hls_video_codecs: ['h264'],
  hls_audio_codecs: ['aac'],
};

// ----- the parts of the SDK used here -----

type Enum = Record<string, string>;
type Fail = (error: unknown) => void;

interface SdkMediaInfo {
  contentId: string;
  contentUrl?: string;
  streamType?: string;
  duration?: number | null;
  metadata?: object;
  tracks?: SdkTrack[];
  textTrackStyle?: object;
  hlsSegmentFormat?: string;
  hlsVideoSegmentFormat?: string;
  customData?: object;
}

interface SdkTrack {
  trackContentId?: string;
  trackContentType?: string;
  subtype?: string;
  name?: string;
  language?: string;
}

interface SdkLoadRequest {
  autoplay: boolean;
  currentTime: number;
  activeTrackIds: number[];
}

interface SdkMedia {
  media: SdkMediaInfo | null;
  playerState: string;
  idleReason: string | null;
  getEstimatedTime(): number;
  addUpdateListener(listener: (alive: boolean) => void): void;
  removeUpdateListener(listener: (alive: boolean) => void): void;
  play(request: null, ok: () => void, fail: Fail): void;
  pause(request: null, ok: () => void, fail: Fail): void;
  stop(request: null, ok: () => void, fail: Fail): void;
  seek(request: object, ok: () => void, fail: Fail): void;
  editTracksInfo(request: object, ok: () => void, fail: Fail): void;
}

interface SdkSession {
  getCastDevice(): { friendlyName: string };
  getMediaSession(): SdkMedia | null;
  loadMedia(request: SdkLoadRequest): Promise<unknown>;
  endSession(stopCasting: boolean): void;
}

interface SdkEvent {
  castState?: string;
  sessionState?: string;
  session?: SdkSession;
}

interface SdkContext {
  setOptions(options: { receiverApplicationId: string; autoJoinPolicy: string }): void;
  getCastState(): string;
  getCurrentSession(): SdkSession | null;
  requestSession(): Promise<unknown>;
  addEventListener(type: string, handler: (event: SdkEvent) => void): void;
}

interface Sdk {
  framework: {
    CastContext: { getInstance(): SdkContext };
    CastContextEventType: Enum;
    CastState: Enum;
    SessionState: Enum;
  };
  chrome: {
    AutoJoinPolicy: Enum;
    Image: new (url: string) => object;
    media: {
      DEFAULT_MEDIA_RECEIVER_APP_ID: string;
      MediaInfo: new (contentId: string, contentType: string) => SdkMediaInfo;
      LoadRequest: new (media: SdkMediaInfo) => SdkLoadRequest;
      Track: new (trackId: number, type: string) => SdkTrack;
      TextTrackStyle: new () => Record<string, unknown>;
      MovieMediaMetadata: new () => Record<string, unknown>;
      TvShowMediaMetadata: new () => Record<string, unknown>;
      EditTracksInfoRequest: new (activeTrackIds: number[]) => object;
      SeekRequest: new () => { currentTime: number };
      TrackType: Enum;
      TextTrackType: Enum;
      TextTrackEdgeType: Enum;
      StreamType: Enum;
      HlsSegmentFormat: Enum;
      HlsVideoSegmentFormat: Enum;
      PlayerState: Enum;
      IdleReason: Enum;
    };
  };
}

interface SdkWindow {
  __onGCastApiAvailable?: (available: boolean) => void;
  cast?: { framework?: Sdk['framework'] };
  chrome?: { cast?: Sdk['chrome'] };
}

let sdk: Sdk | null = null;
let loading: Promise<boolean> | null = null;
let devicesAround = false;
const watchers: Array<(around: boolean) => void> = [];
/** Whether Chrome's list of Chromecasts is open from pickChromecast(). */
let picking = false;
const startedElsewhere: Array<(name: string) => void> = [];

/** The address the Chromecast loads streams from: the one this page uses. */
function origin(): string {
  return getServerUrl() || window.location.origin;
}

/**
 * Whether Chrome may be able to cast from this page: Chrome or a browser
 * built on it (not a TV's), on a page and server reached over HTTPS.
 */
export function chromeCastPossible(): boolean {
  const ua = navigator.userAgent;
  return (
    window.location.protocol === 'https:' &&
    origin().indexOf('https:') === 0 &&
    /\bChrome\/\d/.test(ua) &&
    !/Web0S|webOS|Tizen|SmartTV|CrKey|; wv\)/i.test(ua)
  );
}

/** Loads the SDK once. Resolves to whether Chrome can cast. */
export function loadChromeCast(): Promise<boolean> {
  if (!chromeCastPossible()) return Promise.resolve(false);
  if (!loading) {
    loading = new Promise<boolean>((resolve) => {
      const w = window as unknown as SdkWindow;
      w.__onGCastApiAvailable = (available) => {
        const framework = w.cast && w.cast.framework;
        const chrome = w.chrome && w.chrome.cast;
        if (!available || !framework || !chrome) {
          resolve(false);
          return;
        }
        try {
          sdk = { framework, chrome };
          setUp(sdk);
          resolve(true);
        } catch {
          sdk = null;
          resolve(false);
        }
      };
      const script = document.createElement('script');
      script.src = SDK_URL;
      script.async = true;
      script.onerror = () => resolve(false);
      document.head.appendChild(script);
    });
  }
  return loading;
}

/**
 * Follows casts started from the browser's own Cast menu rather than from
 * Watchip's cast button: the SDK offers the page there, and Chrome then
 * connects a Chromecast that has nothing to play yet. The listener gets
 * the device's name. Returns a function that stops following.
 */
export function watchCastsStartedElsewhere(listener: (name: string) => void): () => void {
  startedElsewhere.push(listener);
  return () => {
    const i = startedElsewhere.indexOf(listener);
    if (i >= 0) startedElsewhere.splice(i, 1);
  };
}

/**
 * Follows whether Chrome sees any Chromecast (or casts to one). Returns a
 * function that stops following.
 */
export function watchChromecasts(watcher: (around: boolean) => void): () => void {
  watchers.push(watcher);
  watcher(devicesAround);
  return () => {
    const i = watchers.indexOf(watcher);
    if (i >= 0) watchers.splice(i, 1);
  };
}

function context(s: Sdk): SdkContext {
  return s.framework.CastContext.getInstance();
}

function setUp(s: Sdk) {
  const ctx = context(s);
  ctx.setOptions({
    receiverApplicationId: s.chrome.media.DEFAULT_MEDIA_RECEIVER_APP_ID,
    // A reloaded page rejoins the cast it started.
    autoJoinPolicy: s.chrome.AutoJoinPolicy.ORIGIN_SCOPED,
  });
  const events = s.framework.CastContextEventType;
  const onCastState = () => {
    const around = ctx.getCastState() !== s.framework.CastState.NO_DEVICES_AVAILABLE;
    if (around === devicesAround) return;
    devicesAround = around;
    watchers.slice().forEach((watcher) => watcher(around));
  };
  ctx.addEventListener(events.CAST_STATE_CHANGED, onCastState);
  ctx.addEventListener(events.SESSION_STATE_CHANGED, (event) => {
    const states = s.framework.SessionState;
    if (event.sessionState === states.SESSION_RESUMED && event.session) {
      resume(event.session);
    } else if (event.sessionState === states.SESSION_STARTED && event.session && !picking) {
      const session = event.session;
      // After whatever else this event sets off (pickChromecast resolving).
      window.setTimeout(() => {
        if (picking || context(s).getCurrentSession() !== session) return;
        if (active && !active.ended && active.session === session) return;
        const name = session.getCastDevice().friendlyName;
        startedElsewhere.slice().forEach((listener) => listener(name));
      }, 0);
    } else if (event.sessionState === states.SESSION_ENDED && active && !active.ended) {
      finish(active, 'interrupted', `Casting to ${active.name} ended`);
    }
  });
  onCastState();
  const current = ctx.getCurrentSession();
  if (current) resume(current);
  window.addEventListener('pagehide', () => {
    if (!active || active.ended) return;
    check(active);
    if (active.position > 0) sendProgressBeacon(active.itemId, active.position, active.duration);
  });
}

/**
 * Opens Chrome's list of Chromecasts; call it from a click. Resolves to the
 * chosen device's name, or null when none was chosen.
 */
export function pickChromecast(): Promise<string | null> {
  if (!sdk) return Promise.resolve(null);
  const ctx = context(sdk);
  picking = true;
  return ctx.requestSession().then(
    (error) => {
      picking = false;
      const session = ctx.getCurrentSession();
      return !error && session ? session.getCastDevice().friendlyName : null;
    },
    () => {
      picking = false;
      return null;
    },
  );
}

// ----- the cast -----

interface Track {
  /** The id the device knows it by. */
  castId: number;
  /** Watchip's track id. */
  trackId: string;
}

/** What outlives a reload of the page. */
interface Saved {
  itemId: number;
  play: PlayResponse;
  url: string;
  tracks: Track[];
  subtitle: string | null;
  encoded: boolean;
  forced: boolean;
}

interface Cast extends Saved {
  name: string;
  session: SdkSession;
  media: SdkMedia | null;
  listener: ((alive: boolean) => void) | null;
  loadedAt: number;
  position: number;
  duration: number | null;
  savedPosition: number;
  ended: { state: CastState; message?: string } | null;
}

let active: Cast | null = null;
let saveTimer: number | undefined;

function save(cast: Saved | null) {
  try {
    if (cast) {
      const saved: Saved = {
        itemId: cast.itemId,
        play: cast.play,
        url: cast.url,
        tracks: cast.tracks,
        subtitle: cast.subtitle,
        encoded: cast.encoded,
        forced: cast.forced,
      };
      window.sessionStorage.setItem(STORE_KEY, JSON.stringify(saved));
    } else {
      window.sessionStorage.removeItem(STORE_KEY);
    }
  } catch {
    // Storage may be unavailable; a reload then loses the cast.
  }
}

function saved(): Saved | null {
  try {
    const text = window.sessionStorage.getItem(STORE_KEY);
    const value = text ? (JSON.parse(text) as Saved) : null;
    return value && typeof value.url === 'string' && value.play ? value : null;
  } catch {
    return null;
  }
}

/** Picks up the cast this tab started, when Chrome rejoins it after a reload. */
function resume(session: SdkSession) {
  if (active) return;
  const cast = saved();
  if (!cast) return;
  const media = session.getMediaSession();
  if (!media || !media.media || media.media.contentId !== cast.url) {
    // The device plays something else now.
    save(null);
    return;
  }
  const position = media.getEstimatedTime();
  start({
    ...cast,
    name: session.getCastDevice().friendlyName,
    session,
    media,
    listener: null,
    loadedAt: Date.now() - SETTLE_MS,
    position,
    duration: cast.play.duration_secs,
    savedPosition: position,
    ended: null,
  });
}

/** Makes a loaded cast the one followed and saved. */
function start(cast: Cast) {
  active = cast;
  if (cast.media) {
    const listener = () => check(cast);
    cast.media.addUpdateListener(listener);
    cast.listener = listener;
  }
  save(cast);
  window.clearInterval(saveTimer);
  saveTimer = window.setInterval(() => {
    // The device only reports changes: ask where it is now.
    check(cast);
    saveProgress(cast);
  }, SAVE_EVERY_MS);
}

/** Stops following a cast (it ended, or something else replaced it). */
function detach(cast: Cast) {
  if (cast.media && cast.listener) cast.media.removeUpdateListener(cast.listener);
  cast.listener = null;
  if (active === cast) window.clearInterval(saveTimer);
}

function saveProgress(cast: Cast, force = false) {
  if (cast.position <= 0 || (!force && Math.abs(cast.position - cast.savedPosition) < 1)) return;
  cast.savedPosition = cast.position;
  api.progress(cast.itemId, cast.position, cast.duration).catch(() => undefined);
}

/** Ends a cast: saves the progress and stops its playback session. */
function finish(cast: Cast, state: CastState, message?: string) {
  if (cast.ended) return;
  cast.ended = { state, message };
  if (state === 'finished' && cast.duration) cast.position = cast.duration;
  detach(cast);
  saveProgress(cast, true);
  api.stopPlayback(cast.play.session_id).catch(() => undefined);
  if (active === cast) save(null);
}

/** Replaced by another load: only the progress and the session end. */
function retire(cast: Cast) {
  detach(cast);
  cast.ended = { state: 'stopped' };
  saveProgress(cast, true);
  api.stopPlayback(cast.play.session_id).catch(() => undefined);
}

/** Follows the device's status: position, and how the cast ends. */
function check(cast: Cast) {
  const s = sdk;
  const media = cast.media;
  if (!s || cast.ended || !media) return;
  const settled = Date.now() - cast.loadedAt >= SETTLE_MS;
  const now = cast.session.getMediaSession();
  if (settled && now && now.media && now.media.contentId !== cast.url) {
    finish(cast, 'interrupted', `Something else is playing on ${cast.name}`);
    return;
  }
  const states = s.chrome.media.PlayerState;
  if (media.playerState !== states.IDLE) {
    cast.position = media.getEstimatedTime();
    const duration = media.media && media.media.duration;
    if (duration && duration > 0) cast.duration = duration;
    return;
  }
  if (!settled) return;
  const reasons = s.chrome.media.IdleReason;
  switch (media.idleReason) {
    case reasons.FINISHED:
      finish(cast, 'finished');
      break;
    case reasons.ERROR:
      if (!cast.encoded && !cast.forced && Date.now() - cast.loadedAt < FALLBACK_WINDOW_MS) {
        // Like the server's casts: try again with everything encoded.
        detach(cast);
        cast.ended = { state: 'loading' };
        load(cast.session, cast.itemId, {
          file_id: cast.play.file.id,
          audio_stream: cast.play.selected_audio === null ? undefined : cast.play.selected_audio,
          subtitle: cast.subtitle || 'none',
          start_secs: cast.position,
          force: true,
        }).then(
          (next) => {
            retire(cast);
            if (active === cast) start(next);
          },
          () => {
            cast.ended = null;
            finish(cast, 'failed', `${cast.name} couldn't play this video`);
          },
        );
      } else {
        finish(cast, 'failed', `${cast.name} couldn't play this video`);
      }
      break;
    case reasons.CANCELLED:
      finish(cast, 'interrupted', `Playback was stopped on ${cast.name}`);
      break;
    case reasons.INTERRUPTED:
      finish(cast, 'interrupted', `Something else is playing on ${cast.name}`);
      break;
    default:
    // Still loading.
  }
}

function view(cast: Cast): CastStatus {
  let state: CastState = 'loading';
  if (cast.ended) {
    state = cast.ended.state;
  } else if (cast.media && sdk) {
    const states = sdk.chrome.media.PlayerState;
    if (cast.media.playerState === states.PLAYING) state = 'playing';
    else if (cast.media.playerState === states.PAUSED) state = 'paused';
    else if (cast.media.playerState === states.BUFFERING) state = 'buffering';
  }
  return {
    device: { id: CHROME_TARGET_ID, name: cast.name, address: '', manual: false },
    item_id: cast.itemId,
    user_id: 0,
    state,
    message: cast.ended ? cast.ended.message : undefined,
    position_secs: cast.position,
    duration_secs: cast.duration,
    subtitle: cast.subtitle,
    audio_stream: cast.play.selected_audio,
    play: { ...cast.play, subtitle: cast.subtitle },
  };
}

// ----- loading a video -----

const items: Record<number, Promise<ItemDetail | null>> = {};

function item(id: number): Promise<ItemDetail | null> {
  if (!items[id]) items[id] = api.item(id).catch(() => null);
  return items[id];
}

/** The text tracks, which the device shows itself, as WebVTT. */
function textTracks(play: PlayResponse): Track[] {
  return play.subtitles
    .filter((track) => track.format === 'text')
    .map((track, i) => ({ castId: i + 1, trackId: track.id }));
}

/** A text track's WebVTT, with its cues moved by the track's timing. */
function trackUrl(play: PlayResponse, trackId: string): string {
  let url = `${origin()}/api/play/${play.session_id}/subtitles/${encodeURIComponent(trackId)}.vtt`;
  const track = play.subtitles.filter((t) => t.id === trackId)[0];
  const timing = track && track.timing;
  if (timing && (Math.abs(timing.offset) >= 0.0005 || Math.abs(timing.speed - 1) > 1e-9)) {
    url += `?offset=${timing.offset}&speed=${timing.speed}`;
  }
  return url;
}

/** Reads an embedded track out of the video before the device asks for it. */
function prepare(play: PlayResponse, trackId: string | null) {
  if (!trackId || !textTracks(play).some((t) => t.trackId === trackId)) return;
  fetch(trackUrl(play, trackId)).catch(() => undefined);
}

function mediaInfo(s: Sdk, play: PlayResponse, url: string, detail: ItemDetail | null, tracks: Track[]): SdkMediaInfo {
  const m = s.chrome.media;
  const hls = play.method === 'hls';
  const info = new m.MediaInfo(url, hls ? 'application/x-mpegURL' : play.file.container === 'webm' ? 'video/webm' : 'video/mp4');
  info.contentUrl = url;
  info.streamType = m.StreamType.BUFFERED;
  if (play.duration_secs) info.duration = play.duration_secs;
  if (hls) {
    // Watchip's segments for a Chromecast are MPEG-TS with H.264.
    info.hlsSegmentFormat = m.HlsSegmentFormat.TS;
    info.hlsVideoSegmentFormat = m.HlsVideoSegmentFormat.MPEG2_TS;
  }
  const image = (path: string | null | undefined, size: string) => {
    const relative = imageUrl(path, size);
    return relative ? new s.chrome.Image(relative.indexOf('http') === 0 ? relative : origin() + relative) : null;
  };
  if (detail) {
    const images = (detail.kind === 'episode'
      ? [image(detail.still_path, 'w780'), image(detail.backdrop_path, 'w1280')]
      : [image(detail.backdrop_path, 'w1280'), image(detail.poster_path, 'w500')]
    ).filter((i): i is object => !!i);
    let metadata: Record<string, unknown>;
    if (detail.kind === 'episode') {
      metadata = new m.TvShowMediaMetadata();
      metadata.seriesTitle = detail.show_title || '';
      if (detail.season_number !== null) metadata.season = detail.season_number;
      if (detail.episode_number !== null) metadata.episode = detail.episode_number;
      if (detail.release_date) metadata.originalAirdate = detail.release_date;
    } else {
      metadata = new m.MovieMediaMetadata();
      if (detail.year) metadata.subtitle = String(detail.year);
      if (detail.release_date) metadata.releaseDate = detail.release_date;
    }
    metadata.title = detail.title;
    metadata.images = images;
    info.metadata = metadata;
  }
  if (tracks.length) {
    info.tracks = tracks.map((t, i) => {
      const source = play.subtitles.filter((s) => s.id === t.trackId)[0];
      const track = new m.Track(t.castId, m.TrackType.TEXT);
      track.trackContentId = trackUrl(play, t.trackId);
      track.trackContentType = 'text/vtt';
      track.subtype = source && source.hearing_impaired ? m.TextTrackType.CAPTIONS : m.TextTrackType.SUBTITLES;
      track.name =
        (source && source.title) || (source && source.language && languageName(source.language)) || `Subtitles ${i + 1}`;
      if (source && source.language) track.language = source.language;
      return track;
    });
    // Like the web client draws them: white with a shadow.
    const style = new m.TextTrackStyle();
    style.backgroundColor = '#00000000';
    style.foregroundColor = '#FFFFFFFF';
    style.edgeType = m.TextTrackEdgeType.DROP_SHADOW;
    style.edgeColor = '#000000CC';
    style.fontScale = 1;
    info.textTrackStyle = style;
  }
  info.customData = { watchip: { item_id: detail ? detail.id : null, session_id: play.session_id } };
  return info;
}

interface LoadOptions {
  file_id?: number;
  audio_stream?: number;
  subtitle?: string;
  start_secs: number;
  force: boolean;
}

/**
 * Starts a playback session for the device and loads it there. When the
 * device can't load the original file or a copied stream, it gets a fully
 * encoded one instead.
 */
async function load(session: SdkSession, itemId: number, options: LoadOptions): Promise<Cast> {
  const s = sdk;
  if (!s) throw new Error("Chrome can't cast from this page");
  const name = session.getCastDevice().friendlyName;
  const detail = await item(itemId);
  let force = options.force;
  for (;;) {
    const play = await api.play(itemId, {
      capabilities: CHROMECAST_CAPABILITIES,
      file_id: options.file_id,
      audio_stream: options.audio_stream,
      subtitle: options.subtitle,
      force_transcode: force,
    });
    const encoded = play.method === 'hls' && !play.copy_video && !play.copy_audio;
    const url = origin() + play.url;
    const tracks = textTracks(play);
    const request = new s.chrome.media.LoadRequest(mediaInfo(s, play, url, detail, tracks));
    request.autoplay = true;
    request.currentTime = options.start_secs;
    request.activeTrackIds = tracks.filter((t) => t.trackId === play.subtitle).map((t) => t.castId);
    prepare(play, play.subtitle);
    let failed = false;
    try {
      // Rejected with an error code; some versions resolve with one.
      failed = !!(await session.loadMedia(request));
    } catch {
      failed = true;
    }
    if (failed) {
      api.stopPlayback(play.session_id).catch(() => undefined);
      if (!encoded && !force && context(s).getCurrentSession() === session) {
        force = true;
        continue;
      }
      throw new Error(`${name} couldn't play this video`);
    }
    return {
      itemId,
      play,
      url,
      tracks,
      subtitle: play.subtitle,
      encoded,
      forced: force,
      name,
      session,
      media: session.getMediaSession(),
      listener: null,
      loadedAt: Date.now(),
      position: options.start_secs,
      duration: play.duration_secs,
      savedPosition: options.start_secs,
      ended: null,
    };
  }
}

function waitForSession(ms: number): Promise<SdkSession | null> {
  const s = sdk;
  if (!s) return Promise.resolve(null);
  const started = Date.now();
  return new Promise((resolve) => {
    const poll = () => {
      const session = context(s).getCurrentSession();
      if (session || Date.now() - started >= ms) resolve(session);
      else window.setTimeout(poll, 200);
    };
    poll();
  });
}

/** The connected Chromecast, after Chrome rejoins it if the page reloaded. */
async function connected(): Promise<SdkSession> {
  if (!(await loadChromeCast()) || !sdk) throw new Error("Chrome can't cast from this page");
  let session = context(sdk).getCurrentSession();
  if (!session && saved()) {
    session = await waitForSession(RESUME_WAIT_MS);
    // A cast that ended while the page was closed.
    if (!session) save(null);
  }
  if (!session) throw new Error('Chrome is not connected to a Chromecast');
  return session;
}

function command(run: (ok: () => void, fail: Fail) => void): Promise<void> {
  return new Promise((resolve, reject) =>
    run(resolve, (error) => {
      const description = error && typeof error === 'object' ? (error as { description?: string }).description : null;
      reject(new Error(description || 'The Chromecast didn\u2019t respond'));
    }),
  );
}

function current(): Cast {
  if (!active || active.ended || !active.media) throw new Error('Nothing is being cast from this page');
  return active;
}

/** Casts from Chrome, with the same calls as the server's casts. */
export const chromeCaster = {
  async status(): Promise<CastStatus | null> {
    if (!active && saved()) await connected().catch(() => null);
    if (!active) return null;
    check(active);
    return view(active);
  },

  async play(options: CastPlayOptions): Promise<CastStatus> {
    const session = await connected();
    const previous = active && !active.ended ? active : null;
    if (previous) detach(previous);
    let cast: Cast;
    try {
      cast = await load(session, options.item_id, {
        file_id: options.file_id,
        audio_stream: options.audio_stream,
        subtitle: options.subtitle,
        start_secs: options.start_secs || 0,
        force: false,
      });
    } catch (err) {
      if (previous) finish(previous, 'interrupted', `Playback on ${previous.name} stopped`);
      throw err;
    }
    if (previous) retire(previous);
    start(cast);
    return view(cast);
  },

  async control(action: 'play' | 'pause' | 'stop'): Promise<CastStatus> {
    const cast = current();
    const media = cast.media as SdkMedia;
    if (action === 'stop') {
      cast.position = media.getEstimatedTime() || cast.position;
      finish(cast, 'stopped');
      media.stop(null, () => undefined, () => undefined);
      cast.session.endSession(true);
      return view(cast);
    }
    await command((ok, fail) => (action === 'play' ? media.play(null, ok, fail) : media.pause(null, ok, fail)));
    check(cast);
    return view(cast);
  },

  async seek(position: number): Promise<CastStatus> {
    const cast = current();
    const s = sdk as Sdk;
    const request = new s.chrome.media.SeekRequest();
    request.currentTime = position;
    await command((ok, fail) => (cast.media as SdkMedia).seek(request, ok, fail));
    cast.position = position;
    return view(cast);
  },

  /** Shows other subtitles: a text track loaded with the video switches on
      the device; image subtitles (burned in) need the video loaded again. */
  async subtitle(trackId: string): Promise<CastStatus> {
    const cast = current();
    const s = sdk as Sdk;
    const wanted = trackId && trackId !== 'none' ? trackId : null;
    const loaded = wanted ? cast.tracks.filter((t) => t.trackId === wanted)[0] : null;
    const burnedIn = !!cast.subtitle && !cast.tracks.some((t) => t.trackId === cast.subtitle);
    if (!burnedIn && (!wanted || loaded)) {
      prepare(cast.play, wanted);
      const request = new s.chrome.media.EditTracksInfoRequest(loaded ? [loaded.castId] : []);
      await command((ok, fail) => (cast.media as SdkMedia).editTracksInfo(request, ok, fail));
      cast.subtitle = wanted;
      save(cast);
      return view(cast);
    }
    cast.position = (cast.media as SdkMedia).getEstimatedTime() || cast.position;
    detach(cast);
    let next: Cast;
    try {
      next = await load(cast.session, cast.itemId, {
        file_id: cast.play.file.id,
        audio_stream: cast.play.selected_audio === null ? undefined : cast.play.selected_audio,
        subtitle: trackId,
        start_secs: cast.position,
        force: cast.forced,
      });
    } catch (err) {
      finish(cast, 'failed', (err as Error).message);
      throw err;
    }
    retire(cast);
    start(next);
    return view(next);
  },
};

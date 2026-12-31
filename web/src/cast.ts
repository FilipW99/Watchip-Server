// Casting from the player: to Chromecasts, which the server finds and
// controls (so it works in any browser, over plain http), or which Chrome
// finds and casts to itself when the page is opened over HTTPS (for a
// server that isn't on the viewer's network; see chromecast.ts), or which
// the browser plays the video element on itself where Chrome's way isn't
// available (Edge; see "Remote playback" below), and to Apple TVs with
// AirPlay, which only Safari offers.

import {
  type CastAction,
  type CastPlayOptions,
  type Capabilities,
  type CastState,
  type CastStatus,
  type PlayResponse,
  api,
  getServerUrl,
} from './api';
import { CHROME_TARGET_ID, chromeCaster } from './chromecast';
import { isTv } from './platform';

export interface CastTarget {
  id: string;
  name: string;
  /** Cast by Chrome itself (Google's Cast SDK) rather than by the server. */
  chrome?: boolean;
}

/** A Chromecast Chrome casts to, by its name. */
export function chromeTarget(name: string): CastTarget {
  return { id: CHROME_TARGET_ID, name, chrome: true };
}

/** Plays on a cast target and controls it, through the server or Chrome. */
export interface Caster {
  status(): Promise<CastStatus | null>;
  play(options: CastPlayOptions): Promise<CastStatus>;
  control(action: CastAction): Promise<CastStatus>;
  seek(position: number): Promise<CastStatus>;
  /** A subtitle track id, or 'none'. */
  subtitle(trackId: string): Promise<CastStatus>;
}

export function caster(target: CastTarget): Caster {
  if (target.chrome) return chromeCaster;
  return {
    status: () => api.castStatus(target.id),
    play: (options) => api.castPlay(target.id, options),
    control: (action) => api.castControl(target.id, action),
    seek: (position) => api.castSeek(target.id, position),
    subtitle: (trackId) => api.castSubtitle(target.id, trackId),
  };
}

const TARGET_KEY = 'watchip.cast';

/**
 * The device this tab is casting to. While it's set, whatever the user
 * plays goes to that device too, like a phone connected to a TV.
 */
export function castTarget(): CastTarget | null {
  try {
    const saved = window.sessionStorage.getItem(TARGET_KEY);
    const target = saved ? (JSON.parse(saved) as CastTarget) : null;
    if (!target || typeof target.id !== 'string' || typeof target.name !== 'string') return null;
    return target.chrome ? chromeTarget(target.name) : { id: target.id, name: target.name };
  } catch {
    return null;
  }
}

export function setCastTarget(target: CastTarget | null) {
  try {
    if (target) {
      const saved: CastTarget = { id: target.id, name: target.name, chrome: target.chrome || undefined };
      window.sessionStorage.setItem(TARGET_KEY, JSON.stringify(saved));
    } else {
      window.sessionStorage.removeItem(TARGET_KEY);
    }
  } catch {
    // Storage may be unavailable; casting then lasts as long as the player.
  }
}

/** The address this page reaches the server at; the device likely can too. */
export function serverOrigin(): string {
  return getServerUrl() || window.location.origin;
}

/**
 * Whether this page was opened over HTTPS at an address on the internet,
 * not one on a home network: Watchip then likely runs on a hosted server,
 * on another network than the viewers' Chromecasts.
 */
export function publicHttps(): boolean {
  let url: URL;
  try {
    url = new URL(serverOrigin());
  } catch {
    return false;
  }
  return url.protocol === 'https:' && !privateHost(url.hostname);
}

/** Whether a host name or address can only be on a local network. */
export function privateHost(host: string): boolean {
  const name = host.toLowerCase().replace(/^\[|\]$/g, '').replace(/\.$/, '');
  // Single-label names ("nas", "localhost") and local-only domains.
  if (name.indexOf('.') < 0 && name.indexOf(':') < 0) return true;
  if (/\.(local|localhost|lan|home|internal|localdomain|home\.arpa)$/.test(name)) return true;
  const v4 = /^(\d+)\.(\d+)\.\d+\.\d+$/.exec(name);
  if (v4) {
    const a = Number(v4[1]);
    const b = Number(v4[2]);
    return (
      a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254)
    );
  }
  // IPv6: loopback, unique local (fc00::/7) and link-local (fe80::/10).
  return name === '::1' || /^f[cd][0-9a-f]{0,2}:/.test(name) || /^fe[89ab][0-9a-f]?:/.test(name);
}

/** Whether a cast is over (it can't be controlled any more). */
export function castEnded(state: CastState): boolean {
  return state === 'finished' || state === 'stopped' || state === 'interrupted' || state === 'failed';
}

// ----- AirPlay (Safari on Macs, iPhones and iPads) -----

interface AirPlayVideo extends HTMLVideoElement {
  webkitShowPlaybackTargetPicker?: () => void;
  webkitCurrentPlaybackTargetIsWireless?: boolean;
}

/** Whether this browser can AirPlay a video element. */
export function airPlaySupported(): boolean {
  return typeof (window as unknown as { WebKitPlaybackTargetAvailabilityEvent?: unknown })
    .WebKitPlaybackTargetAvailabilityEvent !== 'undefined';
}

export function showAirPlayPicker(video: HTMLVideoElement) {
  const picker = (video as AirPlayVideo).webkitShowPlaybackTargetPicker;
  if (picker) picker.call(video);
}

export function isAirPlaying(video: HTMLVideoElement): boolean {
  return !!(video as AirPlayVideo).webkitCurrentPlaybackTargetIsWireless;
}

/**
 * What every Apple TV plays from a URL, which is how AirPlay hands a video
 * over: H.264 in MP4, or HLS with H.264 and AAC. (Apple TV HD has no HEVC,
 * and none plays WebM, VP9 or AV1, which Safari on a Mac may.)
 */
export const AIRPLAY_CAPABILITIES: Capabilities = {
  containers: ['mp4'],
  video_codecs: ['h264'],
  audio_codecs: ['aac', 'mp3', 'ac3', 'eac3', 'alac', 'flac'],
  max_width: 3840,
  hls_video_codecs: ['h264'],
  hls_audio_codecs: ['aac'],
};

/** Whether an Apple TV plays the session as Safari got it. */
export function airPlayCompatible(play: PlayResponse): boolean {
  // Safari gets the same H.264 and AAC HLS an Apple TV takes, except for
  // copied HEVC, which an Apple TV HD can't play.
  if (play.method === 'hls') return !play.copy_video || play.file.video_codec === 'h264';
  const caps = AIRPLAY_CAPABILITIES;
  const file = play.file;
  const container = file.container === 'mov' ? 'mp4' : file.container;
  const audio = play.audio_streams.filter((s) => s.index === play.selected_audio)[0];
  const audioCodec = audio ? audio.codec : file.audio_codec;
  return (
    !!container &&
    caps.containers.indexOf(container) >= 0 &&
    (!file.video_codec || caps.video_codecs.indexOf(file.video_codec) >= 0) &&
    (!audioCodec || caps.audio_codecs.indexOf(audioCodec) >= 0)
  );
}

/** Whether the video has subtitles an Apple TV can show (text ones). */
export function hasTextSubtitles(play: PlayResponse): boolean {
  return play.subtitles.some((track) => track.format === 'text');
}

/**
 * What to ask the server for while AirPlaying. Text subtitles only reach
 * the Apple TV in an HLS playlist (as WebVTT renditions), so a video with
 * any is always streamed as HLS then; its video is copied when the Apple
 * TV plays it as it is.
 */
export function airPlayRequest(withSubtitles: boolean): {
  capabilities: Capabilities;
  hls_subtitles: boolean;
} {
  return {
    capabilities: withSubtitles ? { ...AIRPLAY_CAPABILITIES, containers: [] } : AIRPLAY_CAPABILITIES,
    hls_subtitles: true,
  };
}

// ----- Remote playback (the browser casts the video element itself) -----
//
// Chrome-based browsers can send a single <video> to a Chromecast on their
// own (the Remote Playback API). The page keeps playing the element, which
// the browser forwards to the device: the player's own controls drive it,
// and the video stops showing here. Watchip uses it where Chrome's kind of
// cast isn't available: in Edge, which shows pages no Chromecasts for
// Google's Cast SDK (sites' own cast buttons are missing there), and in
// Chrome on a plain-http page. The device only gets the picture and sound,
// not the subtitles the player draws.

export type RemotePlaybackState = 'connecting' | 'connected' | 'disconnected';

export interface RemotePlaybackLike extends EventTarget {
  readonly state: RemotePlaybackState;
  watchAvailability(callback: (available: boolean) => void): Promise<number>;
  cancelWatchAvailability(id?: number): Promise<void>;
  prompt(): Promise<void>;
}

/**
 * The browser's remote playback of a video, where it offers that: not on
 * TVs, and not in Safari, where it means AirPlay (handled above).
 */
export function remotePlayback(video: HTMLVideoElement): RemotePlaybackLike | null {
  if (isTv() || airPlaySupported()) return null;
  const remote = (video as HTMLVideoElement & { remote?: RemotePlaybackLike }).remote;
  return remote && typeof remote.prompt === 'function' && typeof remote.watchAvailability === 'function'
    ? remote
    : null;
}

const BROWSER_CAST_KEY = 'watchip.browserCast';

/**
 * Remembers that the browser was casting when the player closed (for the
 * next episode, say). The browser can't carry on with a new video by
 * itself: casting again takes a click.
 */
export function setBrowserCasting(casting: boolean) {
  try {
    if (casting) window.sessionStorage.setItem(BROWSER_CAST_KEY, '1');
    else window.sessionStorage.removeItem(BROWSER_CAST_KEY);
  } catch {
    // Storage may be unavailable.
  }
}

/** Whether the browser was casting when the last player closed; forgets it. */
export function takeBrowserCasting(): boolean {
  try {
    const was = window.sessionStorage.getItem(BROWSER_CAST_KEY) === '1';
    window.sessionStorage.removeItem(BROWSER_CAST_KEY);
    return was;
  } catch {
    return false;
  }
}

/** The browser's name, for messages about what it can't do. */
export function browserName(): string {
  const ua = navigator.userAgent;
  if (/\bEdg(e|A|iOS)?\//.test(ua)) return 'Edge';
  if (/\bOPR\//.test(ua)) return 'Opera';
  if (/\bChrome\//.test(ua)) return 'Chrome';
  return 'This browser';
}

// Casting from the player: to Chromecasts, which the server finds and
// controls (so it works in any browser, over plain http), and to Apple TVs
// with AirPlay, which only Safari offers.

import { type Capabilities, type CastState, type PlayResponse, getServerUrl } from './api';

export interface CastTarget {
  id: string;
  name: string;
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
    return target && typeof target.id === 'string' && typeof target.name === 'string' ? target : null;
  } catch {
    return null;
  }
}

export function setCastTarget(target: CastTarget | null) {
  try {
    if (target) window.sessionStorage.setItem(TARGET_KEY, JSON.stringify({ id: target.id, name: target.name }));
    else window.sessionStorage.removeItem(TARGET_KEY);
  } catch {
    // Storage may be unavailable; casting then lasts as long as the player.
  }
}

/** The address this page reaches the server at; the device likely can too. */
export function serverOrigin(): string {
  return getServerUrl() || window.location.origin;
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

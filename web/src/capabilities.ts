// What this browser or TV can play without transcoding. Codec names match
// the server's (ffprobe) names.

import type { Capabilities } from './api';

let cached: Capabilities | null = null;

export function detectCapabilities(): Capabilities {
  if (cached) return cached;
  const video = document.createElement('video');
  const can = (type: string) => {
    try {
      return video.canPlayType(type).replace('no', '') !== '';
    } catch {
      return false;
    }
  };

  const containers: string[] = [];
  if (can('video/mp4')) containers.push('mp4');
  if (can('video/webm')) containers.push('webm');
  if (can('video/x-matroska') || can('video/mkv')) containers.push('mkv');
  if (can('video/mp2t')) containers.push('ts');

  const videoCodecs: string[] = [];
  if (can('video/mp4; codecs="avc1.640029"')) videoCodecs.push('h264');
  if (can('video/mp4; codecs="hvc1.1.6.L150.90"') || can('video/mp4; codecs="hev1.1.6.L150.90"')) {
    videoCodecs.push('hevc');
  }
  if (can('video/webm; codecs="vp9"') || can('video/mp4; codecs="vp09.00.40.08"')) videoCodecs.push('vp9');
  if (can('video/webm; codecs="vp8"')) videoCodecs.push('vp8');
  if (can('video/mp4; codecs="av01.0.08M.08"')) videoCodecs.push('av1');

  const audioCodecs: string[] = [];
  if (can('audio/mp4; codecs="mp4a.40.2"')) audioCodecs.push('aac');
  if (can('audio/mpeg')) audioCodecs.push('mp3');
  if (can('audio/webm; codecs="opus"') || can('audio/ogg; codecs="opus"')) audioCodecs.push('opus');
  if (can('audio/webm; codecs="vorbis"') || can('audio/ogg; codecs="vorbis"')) audioCodecs.push('vorbis');
  if (can('audio/flac') || can('audio/mp4; codecs="flac"')) audioCodecs.push('flac');
  if (can('audio/mp4; codecs="ac-3"')) audioCodecs.push('ac3');
  if (can('audio/mp4; codecs="ec-3"')) audioCodecs.push('eac3');

  // What the server may copy into HLS instead of encoding. hls.js (the
  // light build) reads H.264 and AAC from MPEG-TS segments and hands them to
  // Media Source; the server puts HEVC into fragmented MP4 segments, which
  // hls.js passes on as they are, so HEVC works where Media Source plays it.
  // Safari and TVs play HLS themselves and take the same.
  const hlsVideo: string[] = [];
  const hlsAudio: string[] = [];
  if (usesNativeHls()) {
    if (videoCodecs.indexOf('h264') >= 0) hlsVideo.push('h264');
    if (videoCodecs.indexOf('hevc') >= 0) hlsVideo.push('hevc');
    if (audioCodecs.indexOf('aac') >= 0) hlsAudio.push('aac');
  } else {
    if (mediaSource('video/mp4; codecs="avc1.640028"')) hlsVideo.push('h264');
    if (mediaSource('video/mp4; codecs="hvc1.1.6.L120.90"')) hlsVideo.push('hevc');
    if (mediaSource('audio/mp4; codecs="mp4a.40.2"')) hlsAudio.push('aac');
  }

  cached = {
    containers,
    video_codecs: videoCodecs,
    audio_codecs: audioCodecs,
    hls_video_codecs: hlsVideo,
    hls_audio_codecs: hlsAudio,
  };
  return cached;
}

function mediaSource(type: string): boolean {
  const source = (window as unknown as { MediaSource?: typeof MediaSource }).MediaSource;
  try {
    return !!source && typeof source.isTypeSupported === 'function' && source.isTypeSupported(type);
  } catch {
    return false;
  }
}

/** Whether HLS can be played natively (Safari, TVs). */
export function supportsNativeHls(): boolean {
  const video = document.createElement('video');
  return video.canPlayType('application/vnd.apple.mpegurl') !== '';
}

/**
 * Whether the player hands HLS to the browser instead of using hls.js, which
 * it always does in browsers based on Chrome or Firefox.
 */
export function usesNativeHls(): boolean {
  return supportsNativeHls() && !/Chrome|Firefox/.test(navigator.userAgent);
}

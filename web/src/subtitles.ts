// WebVTT subtitles, drawn by the player itself rather than with <track>:
// they look the same in every browser and on TVs, are sized for viewing
// from across the room, and load from another origin (the packaged TV app)
// without CORS setup on the <video> element.

import type { SubtitleTiming, SubtitleTrack } from './api';
import { languageName } from './format';

export interface Run {
  text: string;
  italic: boolean;
  bold: boolean;
  underline: boolean;
}

export interface Cue {
  start: number;
  end: number;
  /** Lines of styled text. */
  lines: Run[][];
}

const TIMESTAMP = /^(?:(\d+):)?(\d{1,2}):(\d{2})[.,](\d{1,3})$/;

function parseTime(text: string): number | null {
  const match = TIMESTAMP.exec(text.trim());
  if (!match) return null;
  const [, h, m, s, ms] = match;
  return (h ? parseInt(h, 10) * 3600 : 0) + parseInt(m, 10) * 60 + parseInt(s, 10) + parseInt(ms, 10) / Math.pow(10, ms.length);
}

const ENTITIES: Record<string, string> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: '\u00a0',
  lrm: '\u200e',
  rlm: '\u200f',
};

function decodeEntities(text: string): string {
  return text.replace(/&(?:([a-z]+)|#(\d+)|#x([0-9a-f]+));/gi, (whole, name?: string, dec?: string, hex?: string) => {
    if (name) return ENTITIES[name.toLowerCase()] || whole;
    const code = dec ? parseInt(dec, 10) : parseInt(hex || '', 16);
    return code > 0 && code < 0x110000 ? String.fromCodePoint(code) : whole;
  });
}

/** Splits cue text into lines of runs, keeping <i>, <b> and <u>. */
export function parseCueText(text: string): Run[][] {
  const lines: Run[][] = [[]];
  const depth = { i: 0, b: 0, u: 0 };
  const tokens = text.match(/<[^>]*>|[^<]+/g) || [];
  for (const token of tokens) {
    if (token.charAt(0) === '<') {
      const tag = /^<(\/?)([a-z]+)/i.exec(token);
      if (!tag) continue;
      const name = tag[2].toLowerCase() as keyof typeof depth;
      if (name in depth) depth[name] = Math.max(0, depth[name] + (tag[1] ? -1 : 1));
      continue;
    }
    decodeEntities(token)
      .split('\n')
      .forEach((part, index) => {
        if (index > 0) lines.push([]);
        if (part) {
          lines[lines.length - 1].push({ text: part, italic: depth.i > 0, bold: depth.b > 0, underline: depth.u > 0 });
        }
      });
  }
  return lines.filter((line) => line.some((run) => run.text.trim() !== ''));
}

/** Parses a WebVTT file. Cue settings, styles and regions are ignored. */
export function parseVtt(source: string): Cue[] {
  const cues: Cue[] = [];
  const blocks = source.replace(/\r\n?/g, '\n').split(/\n[ \t]*\n/);
  for (const block of blocks) {
    const lines = block.split('\n');
    const timing = lines.findIndex((line) => line.indexOf('-->') !== -1);
    if (timing === -1) continue;
    const [startText, rest] = lines[timing].split('-->');
    const start = parseTime(startText);
    const end = parseTime((rest || '').trim().split(/\s+/)[0] || '');
    if (start === null || end === null || end <= start) continue;
    const text = parseCueText(lines.slice(timing + 1).join('\n'));
    if (text.length) cues.push({ start, end, lines: text });
  }
  return cues;
}

/** Anything shown from `start` to `end` seconds. */
export interface Timed {
  start: number;
  end: number;
}

/** Finds the cues showing at a given time. */
export class CueIndex<T extends Timed = Cue> {
  private cues: T[];
  /** Latest end time among cues[0..=i], to stop looking back early. */
  private maxEnd: number[];

  constructor(cues: T[]) {
    this.cues = cues.slice().sort((a, b) => a.start - b.start);
    this.maxEnd = [];
    let max = -Infinity;
    for (const cue of this.cues) {
      max = Math.max(max, cue.end);
      this.maxEnd.push(max);
    }
  }

  get size(): number {
    return this.cues.length;
  }

  at(time: number): T[] {
    let lo = 0;
    let hi = this.cues.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (this.cues[mid].start <= time) lo = mid + 1;
      else hi = mid;
    }
    const active: T[] = [];
    for (let i = lo - 1; i >= 0 && this.maxEnd[i] > time; i--) {
      if (this.cues[i].end > time) active.push(this.cues[i]);
    }
    return active.reverse();
  }
}

/** Attempts at fetching a track before giving up. */
const FETCH_ATTEMPTS = 3;
/** Waits between fetches while the server is still reading a track (it
 * holds each request a few seconds for news itself). */
const PARTIAL_POLL_MS = [500, 1000, 2000, 3000];

/**
 * Fetches a subtitle track. While the server is still reading it out of
 * the video (202 Accepted), `onText` gets the cues found so far and the
 * track is fetched again until it's complete. `at` is where the viewer is,
 * in seconds: the server reads from there first. Returns a function that
 * stops fetching.
 */
export function loadSubtitleText(
  url: string,
  at: number,
  onText: (text: string, complete: boolean) => void,
  onError: () => void,
): () => void {
  let cancelled = false;
  let timer: number | undefined;
  let failures = 0;
  let polls = 0;
  const target = `${url}${url.indexOf('?') === -1 ? '?' : '&'}at=${Math.max(0, Math.floor(at))}`;
  const load = () => {
    fetch(target)
      .then((response) => {
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const partial = response.status === 202;
        return response.text().then((text) => ({ text, partial }));
      })
      .then(({ text, partial }) => {
        if (cancelled) return;
        failures = 0;
        onText(text, !partial);
        if (partial) {
          timer = window.setTimeout(load, PARTIAL_POLL_MS[Math.min(polls, PARTIAL_POLL_MS.length - 1)]);
          polls++;
        }
      })
      .catch(() => {
        if (cancelled) return;
        failures++;
        if (failures < FETCH_ATTEMPTS) {
          timer = window.setTimeout(load, 2000 * failures);
          return;
        }
        onError();
      });
  };
  load();
  return () => {
    cancelled = true;
    window.clearTimeout(timer);
  };
}

const CODEC_LABELS: Record<string, string> = {
  subrip: 'SRT',
  ass: 'ASS',
  ssa: 'SSA',
  webvtt: 'WebVTT',
  mov_text: 'MP4 text',
  hdmv_pgs_subtitle: 'PGS',
  dvd_subtitle: 'VobSub',
  dvb_subtitle: 'DVB',
  xsub: 'XSUB',
};

export function subtitleLabel(track: SubtitleTrack): string {
  const title = track.title || '';
  const codec = CODEC_LABELS[track.codec] || track.codec.toUpperCase();
  const said = (text: string) => title.toLowerCase().indexOf(text.toLowerCase()) !== -1;
  return [
    languageName(track.language),
    title,
    track.forced && !said('forced') ? 'Forced' : null,
    track.hearing_impaired && !said('sdh') && !said('hearing') ? 'SDH' : null,
    said(codec) ? null : codec,
    track.external ? 'External' : null,
  ]
    .filter(Boolean)
    .join(' · ');
}

/** The language to remember when the user picks a track (null for off). */
export function preferenceFor(track: SubtitleTrack | null): string | null {
  // Forced subtitles are shown anyway, so picking one means "off".
  if (!track || track.forced) return null;
  return track.language || 'und';
}

/** Whether a timing leaves the subtitles as they are in the file. */
export function isUnchanged(timing: SubtitleTiming | null | undefined): boolean {
  return !timing || (Math.abs(timing.offset) < 0.0005 && Math.abs(timing.speed - 1) < 1e-6);
}

function seconds(value: number): string {
  const rounded = Math.round(Math.abs(value) * 10) / 10;
  return `${rounded} ${rounded === 1 ? 'second' : 'seconds'}`;
}

/** How a timing moves the subtitles, in words. */
export function describeTiming(timing: SubtitleTiming | null | undefined): string {
  if (!timing || isUnchanged(timing)) return 'As in the subtitle file';
  const parts: string[] = [];
  if (Math.abs(timing.speed - 1) >= 1e-6) parts.push("matched to the video's frame rate");
  if (Math.abs(timing.offset) >= 0.05) parts.push(`${seconds(timing.offset)} ${timing.offset > 0 ? 'later' : 'earlier'}`);
  if (!parts.length) return 'As in the subtitle file';
  return `Shown ${parts.join(' and ')}`;
}

/** The note shown when subtitles were synced to the speech by themselves. */
export function syncedNotice(timing: SubtitleTiming): string {
  return `Subtitles synced to the speech (${describeTiming(timing).replace(/^Shown /, '')})`;
}

// Formatting helpers.

import type { Item, MediaFile } from './api';

export function formatDuration(totalSecs: number): string {
  const secs = Math.max(0, Math.floor(totalSecs));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  const mm = h > 0 ? String(m).padStart(2, '0') : String(m);
  return `${h > 0 ? `${h}:` : ''}${mm}:${String(s).padStart(2, '0')}`;
}

export function formatRuntime(minutes: number | null | undefined): string | null {
  if (!minutes) return null;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return h > 0 ? `${h} h ${m} min` : `${m} min`;
}

export function episodeCode(item: Item): string | null {
  if (item.season_number == null || item.episode_number == null) return null;
  return `S${item.season_number} · E${item.episode_number}`;
}

/** "S1 E2 · Title" for episodes, the title otherwise. */
export function displayTitle(item: Item): string {
  return item.title;
}

export function subtitleFor(item: Item): string | null {
  switch (item.kind) {
    case 'episode': {
      const code = episodeCode(item);
      return [item.show_title, code].filter(Boolean).join(' · ') || null;
    }
    case 'season':
      return item.show_title || null;
    case 'show':
      return item.year ? String(item.year) : null;
    default:
      return item.year ? String(item.year) : null;
  }
}

export function progressFraction(item: Item): number | null {
  const watch = item.watch;
  if (!watch || watch.watched || watch.position_secs <= 0) return null;
  const duration = watch.duration_secs || (item.runtime_minutes ? item.runtime_minutes * 60 : 0);
  if (!duration) return null;
  return Math.min(1, watch.position_secs / duration);
}

export function resolutionLabel(file: MediaFile): string | null {
  const h = file.height;
  if (!h) return null;
  if (h >= 2000) return '4K';
  if (h >= 1000) return '1080p';
  if (h >= 700) return '720p';
  if (h >= 560) return '576p';
  return `${h}p`;
}

export function fileSummary(file: MediaFile): string {
  const parts = [
    resolutionLabel(file),
    file.video_codec ? file.video_codec.toUpperCase() : null,
    file.audio_codec ? `${file.audio_codec.toUpperCase()}${file.audio_channels ? ` ${channelLabel(file.audio_channels)}` : ''}` : null,
    file.container ? file.container.toUpperCase() : null,
  ];
  return parts.filter(Boolean).join(' · ');
}

function channelLabel(channels: number): string {
  if (channels === 1) return 'mono';
  if (channels === 2) return 'stereo';
  if (channels === 6) return '5.1';
  if (channels === 8) return '7.1';
  return `${channels}ch`;
}

const LANGUAGE_NAMES: Record<string, string> = {
  eng: 'English', swe: 'Swedish', nor: 'Norwegian', dan: 'Danish', fin: 'Finnish', ice: 'Icelandic',
  ger: 'German', fre: 'French', spa: 'Spanish', ita: 'Italian', por: 'Portuguese', dut: 'Dutch',
  pol: 'Polish', cze: 'Czech', slo: 'Slovak', slv: 'Slovenian', hrv: 'Croatian', srp: 'Serbian',
  bos: 'Bosnian', hun: 'Hungarian', rum: 'Romanian', bul: 'Bulgarian', gre: 'Greek', tur: 'Turkish',
  rus: 'Russian', ukr: 'Ukrainian', est: 'Estonian', lav: 'Latvian', lit: 'Lithuanian', ara: 'Arabic',
  heb: 'Hebrew', per: 'Persian', hin: 'Hindi', tha: 'Thai', vie: 'Vietnamese', ind: 'Indonesian',
  may: 'Malay', chi: 'Chinese', jpn: 'Japanese', kor: 'Korean', cat: 'Catalan', baq: 'Basque',
  glg: 'Galician', gle: 'Irish', wel: 'Welsh', alb: 'Albanian', mac: 'Macedonian', tam: 'Tamil',
  tel: 'Telugu', ben: 'Bengali', urd: 'Urdu', tgl: 'Tagalog', lat: 'Latin',
};

/** ISO 639-2/T spellings (used by MP4 files) of the codes above. */
const LANGUAGE_ALIASES: Record<string, string> = {
  deu: 'German', fra: 'French', nld: 'Dutch', zho: 'Chinese', ces: 'Czech', slk: 'Slovak', ron: 'Romanian',
  ell: 'Greek', fas: 'Persian', isl: 'Icelandic', msa: 'Malay', eus: 'Basque', cym: 'Welsh', sqi: 'Albanian',
  mkd: 'Macedonian', nob: 'Norwegian', nno: 'Norwegian',
};

/** Languages offered for automatic subtitle downloads, by English name. */
export const SUBTITLE_LANGUAGES: string[] = Object.keys(LANGUAGE_NAMES).sort((a, b) =>
  LANGUAGE_NAMES[a].localeCompare(LANGUAGE_NAMES[b]),
);

export function languageName(code: string | undefined | null): string {
  if (!code) return 'Unknown';
  return LANGUAGE_NAMES[code] || LANGUAGE_ALIASES[code] || code;
}

/** "22 Dec 2026" style date, in the viewer's language, from Unix seconds. */
export function formatDate(unixSecs: number): string {
  return new Date(unixSecs * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
}

/** "5 minutes ago", from Unix seconds. */
export function timeAgo(unixSecs: number): string {
  const secs = Math.max(0, Date.now() / 1000 - unixSecs);
  if (secs < 60) return 'just now';
  const plural = (n: number, unit: string) => `${n} ${unit}${n === 1 ? '' : 's'} ago`;
  if (secs < 3600) return plural(Math.floor(secs / 60), 'minute');
  if (secs < 86400) return plural(Math.floor(secs / 3600), 'hour');
  return plural(Math.floor(secs / 86400), 'day');
}

/** "12.3 MB". */
export function formatBytes(bytes: number): string {
  if (bytes < 1e6) return `${Math.round(bytes / 1e3)} kB`;
  return `${(bytes / 1e6).toFixed(1)} MB`;
}

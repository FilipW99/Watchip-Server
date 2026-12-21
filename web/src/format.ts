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

export function languageName(code: string | undefined): string {
  if (!code) return 'Unknown';
  const names: Record<string, string> = {
    eng: 'English', swe: 'Swedish', nor: 'Norwegian', dan: 'Danish', fin: 'Finnish', ger: 'German',
    deu: 'German', fre: 'French', fra: 'French', spa: 'Spanish', ita: 'Italian', jpn: 'Japanese',
    kor: 'Korean', chi: 'Chinese', zho: 'Chinese', rus: 'Russian', por: 'Portuguese', dut: 'Dutch',
    nld: 'Dutch', pol: 'Polish',
  };
  return names[code] || code;
}

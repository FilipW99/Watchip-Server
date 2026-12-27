// Watchip API client and types.
//
// The client talks to the server it was loaded from, unless a server URL was
// saved (the packaged TV app loads from the device, not from the server).

import { deviceName } from './platform';

export interface User {
  id: number;
  username: string;
  is_admin: boolean;
  created_at: number;
}

export interface ServerInfo {
  /** "watchip"; missing on servers older than 0.4.0. */
  product?: string;
  /** Stays the same across restarts and address changes. */
  id?: string;
  name: string;
  version: string;
  /** Raised for API changes that break apps. */
  api_version?: number;
  setup_required: boolean;
}

export type LibraryKind = 'movies' | 'shows';

export interface Library {
  id: number;
  name: string;
  kind: LibraryKind;
  created_at: number;
  last_scan_at: number | null;
  paths: string[];
  task: { phase: 'scanning' | 'metadata'; started_at: number } | null;
  /** How each folder is watched for changes; empty when it isn't. */
  watch: FolderWatch[];
  /** Video files the scans found but couldn't place (servers since 1.0.3). */
  skipped_files?: number;
}

/** A video file a library scan found but couldn't place. */
export interface SkippedFile {
  path: string;
  /** Why, in words. */
  reason: string;
  found_at: number;
}

export interface FolderWatch {
  path: string;
  /** The folder exists and can be read. */
  available: boolean;
  /** The operating system reports changes in it. */
  events: boolean;
  /** Checked for changes this often instead (or as well). */
  poll_seconds: number | null;
  filesystem: string | null;
  /** On a network share, or shared into a virtual machine. */
  remote: boolean;
  /** Why changes aren't reported. */
  problem: string | null;
}

export type ItemKind = 'movie' | 'show' | 'season' | 'episode';

export interface WatchState {
  item_id: number;
  position_secs: number;
  duration_secs: number | null;
  watched: boolean;
  play_count: number;
  last_watched_at: number;
}

export interface Item {
  id: number;
  library_id: number;
  kind: ItemKind;
  parent_id: number | null;
  title: string;
  original_title: string | null;
  year: number | null;
  season_number: number | null;
  episode_number: number | null;
  overview: string | null;
  tagline: string | null;
  genres: string[];
  rating: number | null;
  runtime_minutes: number | null;
  release_date: string | null;
  poster_path: string | null;
  backdrop_path: string | null;
  still_path: string | null;
  tmdb_id: number | null;
  imdb_id: string | null;
  metadata_status: 'pending' | 'matched' | 'unmatched' | 'error' | 'locked';
  added_at: number;
  watch: WatchState | null;
  show_id?: number;
  show_title?: string;
  episodes?: { total: number; watched: number };
}

export interface StreamInfo {
  index: number;
  kind: string;
  codec: string | null;
  profile?: string;
  language?: string;
  title?: string;
  default: boolean;
  forced: boolean;
  channels?: number;
  width?: number;
  height?: number;
}

export interface SubtitleTrack {
  id: string;
  codec: string;
  /** Text tracks come as WebVTT; image tracks are burned into the video. */
  format: 'text' | 'image';
  language?: string;
  title?: string;
  default: boolean;
  forced: boolean;
  hearing_impaired: boolean;
  external: boolean;
  url?: string;
  /** How the cues are moved to match the video, when they are. */
  timing?: SubtitleTiming;
}

/** A cue written for time t is shown at speed * t + offset seconds. */
export interface SubtitleTiming {
  offset: number;
  speed: number;
  /** Set in the player rather than found by syncing to the speech. */
  manual: boolean;
  /** What syncing to the speech found, once it has run. */
  sync?: 'synced' | 'in_sync' | 'unsure';
}

export interface SubtitleSync {
  /** The track's timing now; null when it is as in the file. */
  timing: SubtitleTiming | null;
  result: 'synced' | 'in_sync' | 'unsure' | 'skipped';
}

export interface MediaFile {
  id: number;
  path: string;
  file_name: string;
  size: number;
  container: string | null;
  duration_secs: number | null;
  video_codec: string | null;
  width: number | null;
  height: number | null;
  audio_codec: string | null;
  audio_channels: number | null;
  streams: StreamInfo[];
  probe_error: string | null;
}

export interface ItemDetail extends Item {
  files: MediaFile[];
  children: Item[];
  on_deck?: Item;
  /** For episodes: the one to play after it. */
  next_episode?: Item;
}

export interface Home {
  continue_watching: Item[];
  libraries: { library: Library; recently_added: Item[] }[];
}

export interface ItemsPage {
  items: Item[];
  total: number;
  offset: number;
}

export interface Capabilities {
  containers: string[];
  video_codecs: string[];
  audio_codecs: string[];
  max_width?: number;
  max_height?: number;
  /** Codecs the HLS player takes from MPEG-TS segments, so they can be copied. */
  hls_video_codecs?: string[];
  hls_audio_codecs?: string[];
}

export interface PlayResponse {
  session_id: string;
  method: 'direct' | 'hls';
  url: string;
  duration_secs: number | null;
  resume_secs: number | null;
  reasons: string[];
  /** HLS with the video copied as it is: only the container changes. */
  copy_video: boolean;
  /** HLS with the audio copied as it is too. */
  copy_audio: boolean;
  file: MediaFile;
  audio_streams: StreamInfo[];
  selected_audio: number | null;
  subtitles: SubtitleTrack[];
  /** The subtitle track to show, if any. */
  subtitle: string | null;
  /** Whether subtitles can be searched for online. */
  online_subtitles: boolean;
  /** The intro and end credits, where the server has found them. */
  markers?: Marker[];
}

/** An intro or the end credits, in seconds from the start of the video. */
export interface Marker {
  kind: 'intro' | 'credits';
  start_secs: number;
  end_secs: number;
  /**
   * Credits that run to the end of the video (give or take a logo): the
   * next episode is offered from their start. Other credits get a Skip
   * button.
   */
  at_end: boolean;
  source: 'chapters' | 'audio' | 'video';
}

export type SubtitleProvider = 'opensubtitles' | 'subdl';

/** A subtitle found online. */
export interface SubtitleCandidate {
  provider: SubtitleProvider;
  id: string;
  language: string;
  release: string | null;
  hearing_impaired: boolean;
  forced: boolean;
  /** Made for this exact file. */
  hash_match: boolean;
  machine_translated: boolean;
  downloads: number | null;
  score: number;
}

export interface OnlineSubtitleSearch {
  language: string;
  languages: string[];
  providers: { key: SubtitleProvider; name: string }[];
  results: SubtitleCandidate[];
  errors: string[];
}

export interface SubtitleDownload {
  track_id: string | null;
  subtitles: SubtitleTrack[] | null;
}

/** Where a cast is: loading to playing, or how it ended. */
export type CastState =
  | 'loading'
  | 'buffering'
  | 'playing'
  | 'paused'
  | 'finished'
  | 'stopped'
  | 'interrupted'
  | 'failed';

export interface CastDevice {
  id: string;
  name: string;
  model?: string;
  address: string;
  /** Added by address under Settings. */
  manual: boolean;
  /** What Watchip plays there now. */
  playing?: { item_id: number; user_id: number; state: CastState };
}

export interface CastDevices {
  enabled: boolean;
  devices: CastDevice[];
  /** Whether the server looks for Chromecasts on its network. */
  discovery: 'running' | 'off' | 'failed';
  discovery_error?: string;
  /** The server runs in Docker, which hides Chromecasts without host networking. */
  docker: boolean;
}

export interface CastStatus {
  device: CastDevice;
  item_id: number;
  user_id: number;
  state: CastState;
  /** For interrupted and failed casts: what happened. */
  message?: string;
  position_secs: number;
  duration_secs: number | null;
  subtitle: string | null;
  audio_stream: number | null;
  /** The playback session the device streams from. */
  play: PlayResponse;
}

export interface CastPlayOptions {
  item_id: number;
  file_id?: number;
  audio_stream?: number;
  /** A subtitle track id or 'none'; left out, the user's language decides. */
  subtitle?: string;
  start_secs?: number;
  /** The address this page reaches the server at, which the device likely can too. */
  origin?: string;
}

export type CastAction = 'play' | 'pause' | 'stop';

export interface PlayOptions {
  force_transcode?: boolean;
  /** List text subtitles in the HLS playlist, for an Apple TV over AirPlay. */
  hls_subtitles?: boolean;
  audio_stream?: number;
  /** A subtitle track id, or 'none'. Left out, the server picks. */
  subtitle?: string;
  file_id?: number;
}

/** A code a TV shows to be signed in from another device. */
export interface SignInCode {
  code: string;
  /** Asks the server whether the code was entered; never shown. */
  secret: string;
  /** Seconds until the code expires. */
  expires_in: number;
  /** Seconds between polls. */
  interval: number;
}

export type SignInCodePoll =
  | { status: 'pending' }
  | { status: 'expired' }
  | { status: 'approved'; token: string; user: User };

export interface Preferences {
  subtitle_language: string | null;
  /** Start the next episode by itself when one ends. */
  autoplay_next: boolean;
}

export interface Settings {
  server_name: string;
  tmdb_api_key_set: boolean;
  tmdb_api_key_from_config: boolean;
  metadata_language: string;
  subtitles: SubtitleSettings;
  cast: CastSettings;
}

/** A Chromecast added by address. */
export interface ManualCastDevice {
  address: string;
  name?: string;
}

export interface CastSettings {
  /** False when the server's configuration file turns casting off. */
  enabled: boolean;
  /** The address Chromecasts load videos from, when the configuration sets it. */
  server_url: string | null;
  devices: ManualCastDevice[];
}

export interface SubtitleSettings {
  opensubtitles_available: boolean;
  opensubtitles_username: string | null;
  opensubtitles_status: string | null;
  subdl_api_key_set: boolean;
  subdl_builtin: boolean;
  auto_languages: string[];
}

export interface SettingsUpdate {
  tmdb_api_key?: string;
  metadata_language?: string;
  opensubtitles_username?: string;
  opensubtitles_password?: string;
  subdl_api_key?: string;
  auto_subtitle_languages?: string[];
  cast_devices?: ManualCastDevice[];
}

/** How the server was installed, which decides how it's updated. */
export type InstallationKind = 'archive' | 'docker' | 'docker_source' | 'source' | 'package';

export interface UpdateSettings {
  check: boolean;
  automatic: boolean;
  prereleases: boolean;
}

export interface ReleaseInfo {
  version: string;
  name: string;
  /** Markdown, from the release on GitHub. */
  notes: string;
  url: string;
  published_at: number | null;
  prerelease: boolean;
}

export type InstallProgress =
  | { phase: 'idle' }
  | { phase: 'downloading'; version: string; downloaded: number; total: number }
  | { phase: 'installing'; version: string }
  | { phase: 'restarting'; version: string }
  | { phase: 'failed'; version: string; error: string };

export interface UpdateStatus {
  current_version: string;
  installation: InstallationKind;
  package: string | null;
  docker_image: string | null;
  /** Whether the server can install updates itself. */
  can_install: boolean;
  cannot_install: string | null;
  settings: UpdateSettings;
  /** The server's configuration file turns checks off. */
  check_disabled: boolean;
  checking: boolean;
  last_checked: number | null;
  check_error: string | null;
  /** The newest release, even when it's the running version. */
  latest: ReleaseInfo | null;
  update_available: boolean;
  /** When an automatic install may start (Unix seconds). */
  automatic_after: number | null;
  install: InstallProgress;
  last_update: { from: string; to: string; at: number } | null;
}

export interface SystemStatus {
  version: string;
  data_dir: string;
  ffmpeg: { ffmpeg: string; ffprobe: string; version: string; video_encoder: string } | null;
  tasks: { library_id: number; phase: string }[];
  sessions: { id: string; user_id: number; item_id: number; method: string }[];
}

export interface FsListing {
  path: string | null;
  parent: string | null;
  entries: { name: string; path: string }[];
}

export interface MetadataCandidate {
  tmdb_id: number;
  title: string;
  year: number | null;
  overview: string | null;
  poster_path: string | null;
}

const SERVER_KEY = 'watchip.server';
const TOKEN_KEY = 'watchip.token';

function storage(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function store(key: string, value: string | null) {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
  } catch {
    // Storage may be unavailable (private mode); the session just won't persist.
  }
}

let serverUrl = (storage(SERVER_KEY) || '').replace(/\/+$/, '');
let token = storage(TOKEN_KEY);

/** True when the page wasn't served by a Watchip server (e.g. a packaged app). */
export function needsServerUrl(): boolean {
  return !serverUrl && window.location.protocol === 'file:';
}

export function getServerUrl(): string {
  return serverUrl;
}

export function setServerUrl(url: string) {
  serverUrl = url.trim().replace(/\/+$/, '');
  store(SERVER_KEY, serverUrl || null);
}

export function hasToken(): boolean {
  return !!token;
}

export function setToken(value: string | null) {
  token = value;
  store(TOKEN_KEY, value);
}

/** Absolute URL for a server path such as /api/... */
export function serverPath(path: string): string {
  return serverUrl + path;
}

export function imageUrl(path: string | null | undefined, size: string): string | null {
  return path ? serverPath(`/api/images/${size}${path}`) : null;
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

type Listener = () => void;
const unauthorizedListeners: Listener[] = [];

/** Called when the server rejects the saved token. */
export function onUnauthorized(listener: Listener) {
  unauthorizedListeners.push(listener);
}

export async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  if (token) headers['Authorization'] = `Bearer ${token}`;
  let response: Response;
  try {
    response = await fetch(serverPath(path), {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, "Can't reach the Watchip server.");
  }
  let data: unknown = null;
  const text = await response.text();
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }
  if (!response.ok) {
    if (response.status === 401 && token) {
      setToken(null);
      unauthorizedListeners.forEach((listener) => listener());
    }
    const message =
      data && typeof data === 'object' && 'error' in data
        ? String((data as { error: unknown }).error)
        : `Request failed (${response.status})`;
    throw new ApiError(response.status, message);
  }
  return data as T;
}

export const api = {
  server: () => request<ServerInfo>('GET', '/api/server'),
  setup: (username: string, password: string) =>
    request<{ token: string; user: User }>('POST', '/api/setup', { username, password, device_name: deviceName() }),
  login: (username: string, password: string) =>
    request<{ token: string; user: User }>('POST', '/api/auth/login', { username, password, device_name: deviceName() }),
  logout: () => request<unknown>('POST', '/api/auth/logout'),
  createSignInCode: () => request<SignInCode>('POST', '/api/auth/code', { device_name: deviceName() }),
  pollSignInCode: (secret: string) => request<SignInCodePoll>('POST', '/api/auth/code/poll', { secret }),
  /** Signs the device showing `code` in as the current user. */
  approveSignInCode: (code: string) =>
    request<{ device_name: string }>('POST', '/api/auth/code/approve', { code }),
  me: () => request<User>('GET', '/api/auth/me'),
  preferences: () => request<Preferences>('GET', '/api/auth/me/preferences'),
  /** Changes the preferences given; the others stay as they are. */
  setPreferences: (body: Partial<Preferences>) => request<Preferences>('PUT', '/api/auth/me/preferences', body),

  home: () => request<Home>('GET', '/api/home'),
  libraries: () => request<Library[]>('GET', '/api/libraries'),
  library: (id: number) => request<Library>('GET', `/api/libraries/${id}`),
  libraryItems: (id: number, sort: string, offset: number, limit: number) =>
    request<ItemsPage>('GET', `/api/libraries/${id}/items?sort=${sort}&offset=${offset}&limit=${limit}`),
  createLibrary: (name: string, kind: LibraryKind, paths: string[]) =>
    request<Library>('POST', '/api/libraries', { name, kind, paths }),
  updateLibrary: (id: number, name: string, paths: string[]) =>
    request<Library>('PATCH', `/api/libraries/${id}`, { name, paths }),
  deleteLibrary: (id: number) => request<unknown>('DELETE', `/api/libraries/${id}`),
  scanLibrary: (id: number, refreshMetadata: boolean) =>
    request<Library>('POST', `/api/libraries/${id}/scan`, { refresh_metadata: refreshMetadata }),
  skippedFiles: (id: number) => request<SkippedFile[]>('GET', `/api/libraries/${id}/skipped`),

  item: (id: number) => request<ItemDetail>('GET', `/api/items/${id}`),
  children: (id: number) => request<Item[]>('GET', `/api/items/${id}/children`),
  search: (q: string) => request<Item[]>('GET', `/api/search?q=${encodeURIComponent(q)}`),
  setWatched: (id: number, watched: boolean) => request<Item>('PUT', `/api/items/${id}/watched`, { watched }),
  progress: (id: number, position: number, duration: number | null) =>
    request<WatchState>('POST', `/api/items/${id}/progress`, { position_secs: position, duration_secs: duration }),
  metadataSearch: (kind: 'movie' | 'show', q: string) =>
    request<MetadataCandidate[]>('GET', `/api/metadata/search?kind=${kind}&q=${encodeURIComponent(q)}`),
  setMatch: (id: number, tmdbId: number) => request<unknown>('PUT', `/api/items/${id}/match`, { tmdb_id: tmdbId }),

  play: (id: number, body: PlayOptions & { capabilities: Capabilities }) =>
    request<PlayResponse>('POST', `/api/items/${id}/play`, body),
  stopPlayback: (sessionId: string) => request<unknown>('DELETE', `/api/play/${sessionId}`),
  searchSubtitles: (id: number, language: string | null, fileId?: number) =>
    request<OnlineSubtitleSearch>(
      'GET',
      `/api/items/${id}/subtitles/online?${[
        language ? `language=${encodeURIComponent(language)}` : '',
        fileId ? `file_id=${fileId}` : '',
      ]
        .filter(Boolean)
        .join('&')}`,
    ),
  downloadSubtitle: (id: number, body: { candidate: SubtitleCandidate; file_id?: number; session_id?: string }) =>
    request<SubtitleDownload>('POST', `/api/items/${id}/subtitles/online`, body),
  syncSubtitles: (
    id: number,
    body: { session_id: string; track: string; automatic: boolean; audio_stream?: number },
  ) => request<SubtitleSync>('POST', `/api/items/${id}/subtitles/sync`, body),
  setSubtitleTiming: (id: number, body: { session_id: string; track: string; offset: number; speed?: number }) =>
    request<SubtitleTiming>('PUT', `/api/items/${id}/subtitles/timing`, body),

  castDevices: () => request<CastDevices>('GET', '/api/cast/devices'),
  castStatus: (deviceId: string) =>
    request<CastStatus | null>('GET', `/api/cast/devices/${encodeURIComponent(deviceId)}`),
  castPlay: (deviceId: string, body: CastPlayOptions) =>
    request<CastStatus>('POST', `/api/cast/devices/${encodeURIComponent(deviceId)}/play`, body),
  castControl: (deviceId: string, action: CastAction) =>
    request<CastStatus>('POST', `/api/cast/devices/${encodeURIComponent(deviceId)}/control`, { action }),
  castSeek: (deviceId: string, position: number) =>
    request<CastStatus>('POST', `/api/cast/devices/${encodeURIComponent(deviceId)}/control`, {
      action: 'seek',
      position_secs: position,
    }),
  castSubtitle: (deviceId: string, subtitle: string) =>
    request<CastStatus>('PUT', `/api/cast/devices/${encodeURIComponent(deviceId)}/subtitle`, { subtitle }),

  settings: () => request<Settings>('GET', '/api/settings'),
  updateSettings: (body: SettingsUpdate) =>
    request<Settings>('PUT', '/api/settings', body),
  status: () => request<SystemStatus>('GET', '/api/system/status'),
  updateStatus: () => request<UpdateStatus>('GET', '/api/system/update'),
  setUpdateSettings: (body: Partial<UpdateSettings>) => request<UpdateStatus>('PUT', '/api/system/update', body),
  checkForUpdates: () => request<UpdateStatus>('POST', '/api/system/update/check'),
  installUpdate: (version: string) => request<UpdateStatus>('POST', '/api/system/update/install', { version }),
  browse: (path: string | null) =>
    request<FsListing>('GET', path ? `/api/fs?path=${encodeURIComponent(path)}` : '/api/fs'),
  users: () => request<User[]>('GET', '/api/users'),
  createUser: (username: string, password: string, isAdmin: boolean) =>
    request<User>('POST', '/api/users', { username, password, is_admin: isAdmin }),
  deleteUser: (id: number) => request<unknown>('DELETE', `/api/users/${id}`),
  changePassword: (id: number, password: string, currentPassword?: string) =>
    request<unknown>('PUT', `/api/users/${id}/password`, { password, current_password: currentPassword }),
};

/**
 * Sends a request that should arrive even if the page is closing. Chromium
 * before 81 (the engine in 2020 and 2021 LG and Samsung TVs) refuses
 * keepalive requests that need a CORS preflight, as these do (a token, a
 * DELETE), so then it goes again as an ordinary request: that still arrives
 * when the player is left within the app.
 */
function beacon(path: string, init: RequestInit) {
  const send = (keepalive: boolean) => fetch(serverPath(path), { ...init, keepalive });
  try {
    send(true).catch(() => send(false).catch(() => undefined));
  } catch {
    // Best effort.
  }
}

/** Sends a progress report that survives the page closing. */
export function sendProgressBeacon(id: number, position: number, duration: number | null) {
  if (!token) return;
  beacon(`/api/items/${id}/progress`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}` },
    body: JSON.stringify({ position_secs: position, duration_secs: duration }),
  });
}

export function stopPlaybackBeacon(sessionId: string) {
  beacon(`/api/play/${sessionId}`, { method: 'DELETE' });
}

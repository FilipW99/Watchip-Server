// Finding and checking Watchip servers from the TV apps, following
// docs/connecting.md: what to try for an address someone typed, how to
// tell a Watchip server from anything else, and which servers the TV knows.

/** What `GET /api/server` says. */
export interface ServerInfo {
  product?: string;
  id?: string;
  name: string;
  version: string;
  api_version?: number;
  setup_required: boolean;
}

/** The API versions this app understands. */
const API_VERSIONS = [1];
const DEFAULT_PORT = 8460;

/** A server the TV has connected to before. */
export interface SavedServer {
  id: string;
  name: string;
  version: string;
  /** Addresses that worked, the last good one first. */
  urls: string[];
  last_used: number;
}

export type Probe =
  | { kind: 'watchip'; base: string; info: ServerInfo }
  /** Watchip from before apps could check it (0.3.0 and older). */
  | { kind: 'old'; base: string; version: string }
  | { kind: 'other'; base: string }
  | { kind: 'unreachable'; base: string };

export type Check =
  | { ok: true; base: string; info: ServerInfo }
  | { ok: false; error: string };

/**
 * The addresses to try for what someone typed, best first; null when it
 * isn't an address at all.
 */
export function candidates(input: string): string[] | null {
  const text = input.trim().replace(/\/+$/, '');
  if (!text || /\s/.test(text) || /^[a-z]+:\/*$/i.test(text)) return null;
  if (/^https?:\/\//i.test(text)) {
    return validUrl(text) ? [text] : null;
  }
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) return null;
  let url: URL;
  try {
    url = new URL(`http://${text}`);
  } catch {
    return null;
  }
  if (!url.hostname) return null;
  const path = url.pathname === '/' ? '' : url.pathname.replace(/\/+$/, '');
  const hasPort = /^(\[[^\]]*\]|[^/:]*):\d+/.test(text);
  if (hasPort) {
    const host = `${url.hostname}:${portOf(text)}`;
    return [`https://${host}${path}`, `http://${host}${path}`];
  }
  return [`https://${url.hostname}${path}`, `http://${url.hostname}:${DEFAULT_PORT}${path}`, `http://${url.hostname}${path}`];
}

function portOf(text: string): string {
  const match = /^(?:\[[^\]]*\]|[^/:]*):(\d+)/.exec(text);
  return match ? match[1] : '';
}

function validUrl(text: string): boolean {
  try {
    return !!new URL(text).hostname;
  } catch {
    return false;
  }
}

/** The host part of an address, for messages. */
export function hostOf(base: string): string {
  return base.replace(/^https?:\/\//i, '').replace(/\/.*$/, '');
}

/** Fetches with a time limit (AbortController is in Chromium 66 and later). */
function fetchWithin(url: string, ms: number): Promise<Response> {
  const controller = typeof AbortController === 'function' ? new AbortController() : null;
  return new Promise<Response>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      if (controller) controller.abort();
      reject(new Error('timed out'));
    }, ms);
    fetch(url, { signal: controller ? controller.signal : undefined, cache: 'no-store' }).then(
      (response) => {
        window.clearTimeout(timer);
        resolve(response);
      },
      (err) => {
        window.clearTimeout(timer);
        reject(err);
      },
    );
  });
}

/** Asks `base` whether it's a Watchip server. */
export async function probe(base: string, ms = 5000): Promise<Probe> {
  let response: Response;
  try {
    response = await fetchWithin(`${base}/api/server`, ms);
  } catch {
    // Refused, timed out, a certificate the TV doesn't trust, or a server
    // that doesn't allow other origins: a web page can't tell these apart.
    return { kind: 'unreachable', base };
  }
  // A reverse proxy may move http to https: keep where it ended up.
  const final = response.url && /\/api\/server$/.test(response.url) ? response.url.replace(/\/api\/server$/, '') : base;
  if (!response.ok) return { kind: 'other', base: final };
  let data: unknown;
  try {
    data = await response.json();
  } catch {
    return { kind: 'other', base: final };
  }
  if (!data || typeof data !== 'object') return { kind: 'other', base: final };
  const info = data as ServerInfo;
  if (info.product === 'watchip' && typeof info.id === 'string') return { kind: 'watchip', base: final, info };
  if (typeof info.version === 'string' && typeof info.setup_required === 'boolean') {
    return { kind: 'old', base: final, version: info.version };
  }
  return { kind: 'other', base: final };
}

/** Checks an address someone typed, trying the usual ways of reaching Watchip. */
export async function checkAddress(input: string): Promise<Check> {
  const list = candidates(input);
  if (!list) return { ok: false, error: "That isn't an address. Try something like 192.168.1.20:8460." };
  // All at once; an earlier candidate that answers wins over a later one.
  const probes = list.map((base) => probe(base));
  const results: Probe[] = [];
  for (const pending of probes) {
    const result = await pending;
    if (result.kind === 'watchip') return accept(result.base, result.info);
    results.push(result);
  }
  return { ok: false, error: explain(results, hostOf(list[0])) };
}

/** Whether this app can use a Watchip server that answered. */
export function accept(base: string, info: ServerInfo): Check {
  if (API_VERSIONS.indexOf(info.api_version || 0) < 0) {
    return {
      ok: false,
      error: `${info.name} runs a newer Watchip (${info.version}) than this app understands. Update the app.`,
    };
  }
  return { ok: true, base, info };
}

function explain(results: Probe[], host: string): string {
  for (const result of results) {
    if (result.kind === 'old') {
      return `${host} runs Watchip ${result.version}. Update the server to use the TV app.`;
    }
  }
  if (results.some((result) => result.kind === 'other')) {
    return `${host} answered, but it isn't a Watchip server. Watchip uses port ${DEFAULT_PORT} unless it was changed.`;
  }
  return `Couldn't reach ${host}. Check the address and that Watchip is running.`;
}

// ----- servers the TV knows -----

const SAVED_KEY = 'watchip.tv.servers';

export function loadSaved(): SavedServer[] {
  try {
    const list = JSON.parse(window.localStorage.getItem(SAVED_KEY) || '[]') as SavedServer[];
    return Array.isArray(list) ? list.filter((s) => s && s.id && Array.isArray(s.urls)) : [];
  } catch {
    return [];
  }
}

function store(list: SavedServer[]) {
  try {
    window.localStorage.setItem(SAVED_KEY, JSON.stringify(list));
  } catch {
    // Without storage the TV just asks again next time.
  }
}

/** Remembers a server at `base`, as the last one used. */
export function remember(base: string, info: ServerInfo): SavedServer[] {
  const list = loadSaved();
  let entry = list.filter((s) => s.id === info.id)[0];
  if (!entry) {
    entry = { id: info.id as string, name: info.name, version: info.version, urls: [], last_used: 0 };
    list.push(entry);
  }
  entry.name = info.name;
  entry.version = info.version;
  entry.urls = [base].concat(entry.urls.filter((url) => url !== base)).slice(0, 5);
  entry.last_used = Date.now();
  list.sort((a, b) => b.last_used - a.last_used);
  store(list);
  return list;
}

export function forget(id: string): SavedServer[] {
  const list = loadSaved().filter((s) => s.id !== id);
  store(list);
  return list;
}

/** Finds a saved server again: the first of its addresses where it answers. */
export async function reach(server: SavedServer): Promise<Check> {
  const probes = server.urls.map((url) => probe(url));
  let answered: Probe | null = null;
  for (const pending of probes) {
    const result = await pending;
    if (result.kind === 'watchip' && result.info.id === server.id) return accept(result.base, result.info);
    if (result.kind === 'old' || result.kind === 'watchip') answered = answered || result;
  }
  if (answered && answered.kind === 'old') {
    return { ok: false, error: `${server.name} runs Watchip ${answered.version}. Update the server to use the TV app.` };
  }
  return { ok: false, error: `Couldn't reach ${server.name} at ${hostOf(server.urls[0] || '')}.` };
}

// ----- looking around the home network -----

/**
 * Asks every address on the TV's own network (the /24 around `ip`) for a
 * Watchip server on the default port, 32 at a time, and reports each one
 * found. Docker's default network hides the server's DNS-SD announcement,
 * and TV web apps can't use DNS-SD anyway, so this is how TVs find servers.
 */
export function sweep(ip: string, found: (base: string, info: ServerInfo) => void): { done: Promise<void>; stop: () => void } {
  const match = /^(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(ip);
  let stopped = false;
  if (!match) return { done: Promise.resolve(), stop: () => undefined };
  const prefix = `${match[1]}.${match[2]}.${match[3]}.`;
  const hosts: string[] = [];
  for (let n = 1; n <= 254; n++) hosts.push(`${prefix}${n}`);
  let next = 0;
  const worker = async () => {
    while (!stopped && next < hosts.length) {
      const base = `http://${hosts[next++]}:${DEFAULT_PORT}`;
      const result = await probe(base, 1500);
      if (!stopped && result.kind === 'watchip') found(result.base, result.info);
    }
  };
  const workers: Promise<void>[] = [];
  for (let i = 0; i < 32; i++) workers.push(worker());
  return {
    done: Promise.all(workers).then(() => undefined),
    stop: () => {
      stopped = true;
    },
  };
}

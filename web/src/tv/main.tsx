// The LG and Samsung TV apps. They hold only this server picker: once a
// server is chosen, its own web client is loaded full screen in a frame, so
// the client always matches the server's version. The client tells the app
// (with postMessage) when it has loaded, when Back should leave the app,
// and when someone wants another server; see web/src/shell.ts.

import '../polyfills';

import { type ComponentChildren, render } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';

import { Button, Spinner, TextField } from '../components/ui';
import { AuthFrame } from '../pages/Auth';
import { initNavigation, pushBackHandler, restoreFocus } from '../nav';
import '../styles.css';
import './tv.css';
import { exitApp, localAddress, platform, registerKeys } from './device';
import {
  type Check,
  type SavedServer,
  type ServerInfo,
  accept,
  checkAddress,
  forget,
  hostOf,
  loadSaved,
  probe,
  remember,
  sweep,
} from './servers';

/** How long the server's client gets to say it has loaded. */
const LOAD_TIMEOUT_MS = 30000;

type Screen =
  | { kind: 'starting'; name: string }
  | { kind: 'pick' }
  | { kind: 'address' }
  | { kind: 'connecting'; name: string }
  | { kind: 'failed'; error: string; retry: () => void }
  | { kind: 'frame'; base: string; server: SavedServer };

interface Found {
  base: string;
  info: ServerInfo;
}

/** Tries addresses in order and takes the first Watchip server there (with `id`, if given). */
async function firstReachable(bases: string[], id?: string): Promise<Check> {
  const probes = bases.map((base) => probe(base));
  let error: string | null = null;
  for (const pending of probes) {
    const result = await pending;
    if (result.kind === 'watchip' && (!id || result.info.id === id)) return accept(result.base, result.info);
    if (result.kind === 'old' && !error) {
      error = `${hostOf(result.base)} runs Watchip ${result.version}. Update the server to use the TV app.`;
    }
  }
  return { ok: false, error: error || `Couldn't reach ${hostOf(bases[0] || '')}. Check that Watchip is running.` };
}

function App() {
  const [saved, setSaved] = useState<SavedServer[]>(loadSaved);
  const [screen, setScreen] = useState<Screen>(() =>
    saved.length ? { kind: 'starting', name: saved[0].name } : { kind: 'pick' },
  );
  const [found, setFound] = useState<Found[]>([]);
  const [searching, setSearching] = useState<'idle' | 'running' | 'done' | 'no-address'>('idle');
  const foundRef = useRef<Found[]>([]);

  const open = (base: string, info: ServerInfo) => {
    const list = remember(base, info);
    setSaved(list);
    setScreen({ kind: 'frame', base, server: list[0] });
  };

  const connect = async (name: string, bases: string[], id?: string) => {
    setScreen({ kind: 'connecting', name });
    const check = await firstReachable(bases, id);
    if (check.ok) open(check.base, check.info);
    else setScreen({ kind: 'failed', error: check.error, retry: () => connect(name, bases, id) });
  };

  const connectSaved = (server: SavedServer) => {
    // A saved server found at a new address (its IP changed) is tried there too.
    const elsewhere = foundRef.current.filter((f) => f.info.id === server.id).map((f) => f.base);
    connect(server.name, server.urls.concat(elsewhere.filter((b) => server.urls.indexOf(b) < 0)), server.id);
  };

  // On start: back to the server used last time.
  useEffect(() => {
    registerKeys();
    if (saved.length) connectSaved(saved[0]);
  }, []);

  // Look around the home network once the picker is needed.
  const needsPicker = screen.kind === 'pick' || screen.kind === 'failed' || screen.kind === 'address';
  useEffect(() => {
    if (!needsPicker || searching !== 'idle') return;
    setSearching('running');
    // The sweep runs to the end even if a server is picked meanwhile; it's
    // a few hundred small requests, and the results are there for next time.
    localAddress().then((ip) => {
      if (!ip) {
        setSearching('no-address');
        return;
      }
      sweep(ip, (base, info) => {
        if (foundRef.current.some((f) => f.info.id === info.id)) return;
        foundRef.current = foundRef.current.concat([{ base, info }]);
        setFound(foundRef.current);
      }).done.then(() => setSearching('done'));
    });
  }, [needsPicker]);

  // A saved server that couldn't be reached but turns up at a new address:
  // go there.
  useEffect(() => {
    if (screen.kind !== 'failed' || !saved.length) return;
    const last = saved[0];
    const moved = found.filter((f) => f.info.id === last.id)[0];
    if (moved && last.urls.indexOf(moved.base) < 0) connect(last.name, [moved.base], last.id);
  }, [found, screen.kind]);

  // Back: out of the address form, otherwise out of the app.
  useEffect(() => {
    if (screen.kind === 'frame') return undefined;
    return pushBackHandler(() => {
      if (screen.kind === 'address' || screen.kind === 'failed') setScreen({ kind: 'pick' });
      else if (screen.kind !== 'connecting' && screen.kind !== 'starting') exitApp();
      return true;
    });
  }, [screen.kind]);

  useEffect(() => {
    if (screen.kind !== 'frame') window.requestAnimationFrame(() => restoreFocus(`tv-${screen.kind}`));
  }, [screen.kind]);

  // The first server found while someone waits on "Enter an address" takes
  // the focus: it's most likely the one they want.
  const firstFound = found.length > 0;
  useEffect(() => {
    if (!firstFound || screen.kind !== 'pick') return;
    const active = document.activeElement;
    if (!active || active === document.body || active.getAttribute('data-focus-key') === 'tv-address') {
      window.requestAnimationFrame(() => restoreFocus('tv-pick'));
    }
  }, [firstFound]);

  switch (screen.kind) {
    case 'starting':
    case 'connecting':
      return <Spinner label={`Connecting to ${screen.name}…`} />;
    case 'frame':
      return (
        <ServerFrame
          base={screen.base}
          onExit={exitApp}
          onChangeServer={() => setScreen({ kind: 'pick' })}
          onFailed={(error) =>
            setScreen({ kind: 'failed', error, retry: () => connectSaved(screen.server) })
          }
        />
      );
    case 'address':
      return (
        <Frame>
          <AddressForm
            onCancel={() => setScreen({ kind: 'pick' })}
            onConnected={(check) => open(check.base, check.info)}
          />
        </Frame>
      );
    case 'failed':
      return (
        <Frame>
          <h1>Can't connect</h1>
          <p class="form-error">{screen.error}</p>
          <div class="tv-actions" data-nav-group="tv-failed">
            <Button primary autofocus onClick={screen.retry}>
              Try again
            </Button>
            <Button onClick={() => setScreen({ kind: 'pick' })}>Choose another server</Button>
          </div>
        </Frame>
      );
  }

  const others = found.filter((f) => !saved.some((s) => s.id === f.info.id));
  return (
    <Frame>
      <h1>Choose a Watchip server</h1>
      {saved.length > 0 && (
        <section class="tv-section">
          <h2>Your servers</h2>
          {saved.map((server, index) => (
            <div class="tv-server-row" data-nav-group={`saved-${server.id}`} key={server.id}>
              <ServerButton
                name={server.name}
                detail={`${hostOf(server.urls[0] || '')} · Watchip ${server.version}`}
                autofocus={index === 0}
                onClick={() => connectSaved(server)}
              />
              <Button onClick={() => setSaved(forget(server.id))}>Forget</Button>
            </div>
          ))}
        </section>
      )}
      <section class="tv-section">
        <h2>On your network</h2>
        {others.map((f, index) => (
          <div class="tv-server-row" key={f.info.id}>
            <ServerButton
              name={f.info.name}
              detail={`${hostOf(f.base)} · Watchip ${f.info.version}`}
              autofocus={!saved.length && index === 0}
              onClick={() => connect(f.info.name, [f.base], f.info.id)}
            />
          </div>
        ))}
        <p class="muted tv-note">{searchNote(searching, others.length, found.length - others.length)}</p>
      </section>
      <div class="tv-actions">
        <Button
          primary={!saved.length && !others.length}
          autofocus={!saved.length && !others.length}
          focusKey="tv-address"
          onClick={() => setScreen({ kind: 'address' })}
        >
          Enter an address
        </Button>
      </div>
    </Frame>
  );
}

function searchNote(state: 'idle' | 'running' | 'done' | 'no-address', others: number, known: number): string {
  if (state === 'running' || state === 'idle') return 'Looking for Watchip servers on your network…';
  if (state === 'no-address') return "This TV didn't say which network it's on. Enter your server's address instead.";
  if (others) return 'Servers on port 8460 show up here. Others can be added by address.';
  if (known) return 'No other Watchip servers on port 8460 of this network.';
  return "No Watchip servers found on port 8460 of this network. Enter your server's address instead.";
}

function Frame({ children }: { children: ComponentChildren }) {
  return <AuthFrame wide>{children}</AuthFrame>;
}

function ServerButton({ name, detail, autofocus, onClick }: {
  name: string;
  detail: string;
  autofocus?: boolean;
  onClick: () => void;
}) {
  return (
    <button type="button" class="tv-server focusable" data-autofocus={autofocus ? '' : undefined} onClick={onClick}>
      <strong>{name}</strong>
      <span class="muted">{detail}</span>
    </button>
  );
}

function AddressForm({ onCancel, onConnected }: { onCancel: () => void; onConnected: (check: Check & { ok: true }) => void }) {
  const [address, setAddress] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const check = await checkAddress(address);
    setBusy(false);
    if (check.ok) onConnected(check);
    else setError(check.error);
  };

  return (
    // No browser checks: "192.168.1.20:8460" is fine without http://.
    <form class="form" onSubmit={submit} noValidate>
      <h1>Enter your server's address</h1>
      <p class="muted">
        The address you open Watchip at in a browser, such as 192.168.1.20:8460 at home or watchip.example.com.
      </p>
      <TextField label="Server address" type="url" value={address} onInput={setAddress} autofocus />
      {error && <p class="form-error">{error}</p>}
      <div class="tv-actions" data-nav-group="tv-address">
        <Button type="submit" primary disabled={busy || !address.trim()}>
          {busy ? 'Connecting…' : 'Connect'}
        </Button>
        <Button onClick={onCancel}>Cancel</Button>
      </div>
    </form>
  );
}

/** The server's own web client, full screen. */
function ServerFrame({ base, onExit, onChangeServer, onFailed }: {
  base: string;
  onExit: () => void;
  onChangeServer: () => void;
  onFailed: (error: string) => void;
}) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    const frame = ref.current;
    if (!frame) return undefined;
    const origin = base.replace(/^(https?:\/\/[^/]+).*$/, '$1');
    const timer = window.setTimeout(
      () => onFailed(`Watchip didn't load from ${hostOf(base)}.`),
      LOAD_TIMEOUT_MS,
    );
    const focusFrame = () => {
      frame.focus();
      if (frame.contentWindow) frame.contentWindow.focus();
    };
    const listener = (event: MessageEvent) => {
      if (event.source !== frame.contentWindow || event.origin !== origin) return;
      const type = event.data && (event.data as { watchip?: string }).watchip;
      if (type === 'ready') {
        window.clearTimeout(timer);
        setLoaded(true);
        focusFrame();
      } else if (type === 'exit') {
        onExit();
      } else if (type === 'change-server') {
        onChangeServer();
      }
    };
    window.addEventListener('message', listener);
    frame.addEventListener('load', focusFrame);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('message', listener);
      frame.removeEventListener('load', focusFrame);
    };
  }, [base]);

  return (
    <>
      {!loaded && <Spinner label="Loading Watchip…" />}
      <iframe
        ref={ref}
        class={`tv-frame${loaded ? '' : ' tv-frame-loading'}`}
        src={`${base}/?app=${platform()}`}
        allow="autoplay; fullscreen; encrypted-media; picture-in-picture"
        title="Watchip"
      />
    </>
  );
}

initNavigation();
render(<App />, document.getElementById('app')!);

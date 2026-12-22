import { useEffect, useRef, useState } from 'preact/hooks';

import {
  type Library,
  type ServerInfo,
  type User,
  api,
  hasToken,
  needsServerUrl,
  onUnauthorized,
  setServerUrl,
  setToken,
} from './api';
import { useInterval } from './hooks';
import { TopBar } from './components/TopBar';
import { Button, ErrorMessage, Spinner } from './components/ui';
import { ConnectPage, LoginPage, SetupPage } from './pages/Auth';
import { HomePage } from './pages/Home';
import { ItemPage } from './pages/Item';
import { LibraryPage } from './pages/Library';
import { LinkPage } from './pages/Link';
import { PlayerPage } from './pages/Player';
import { SearchPage } from './pages/Search';
import { SettingsPage } from './pages/Settings';
import { navigate, useRoute } from './router';
import { tellTvApp, tvApp } from './shell';

type Phase = 'loading' | 'connect' | 'setup' | 'login' | 'ready' | 'offline';

export function App() {
  const route = useRoute();
  const [phase, setPhase] = useState<Phase>('loading');
  const [server, setServer] = useState<ServerInfo | null>(null);
  const [user, setUser] = useState<User | null>(null);
  const [libraries, setLibraries] = useState<Library[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [updateAvailable, setUpdateAvailable] = useState(false);
  const bootVersion = useRef<string | null>(null);

  const boot = async () => {
    setPhase('loading');
    if (needsServerUrl()) {
      setPhase('connect');
      return;
    }
    try {
      const info = await api.server();
      setServer(info);
      bootVersion.current = info.version;
      if (info.setup_required) {
        setPhase('setup');
        return;
      }
      if (!hasToken()) {
        setPhase('login');
        return;
      }
      setUser(await api.me());
      setPhase('ready');
    } catch (err) {
      if (!hasToken() && server) {
        setPhase('login');
        return;
      }
      setError((err as Error).message);
      setPhase(hasToken() ? 'offline' : 'login');
    }
  };

  useEffect(() => {
    boot();
    onUnauthorized(() => {
      setUser(null);
      setPhase('login');
    });
  }, []);

  const loadLibraries = () => api.libraries().then(setLibraries).catch(() => undefined);
  useEffect(() => {
    if (phase === 'ready') loadLibraries();
  }, [phase]);

  // Admins see a dot on Settings when a new version is out.
  const isAdmin = phase === 'ready' && !!user && user.is_admin;
  const loadUpdateStatus = () => {
    if (isAdmin) {
      api
        .updateStatus()
        .then((status) => setUpdateAvailable(status.update_available))
        .catch(() => undefined);
    }
  };
  useEffect(loadUpdateStatus, [isAdmin]);
  useInterval(loadUpdateStatus, isAdmin ? 60 * 60 * 1000 : null);

  // After the server is updated, load the matching web client, except in
  // the middle of a video. (The TV apps load the client from the server
  // too, so this reaches them; only a client opened from a file can't.)
  useInterval(
    () => {
      if (window.location.protocol === 'file:' || window.location.hash.indexOf('#/play/') === 0) return;
      api
        .server()
        .then((info) => {
          if (bootVersion.current && info.version !== bootVersion.current) window.location.reload();
        })
        .catch(() => undefined);
    },
    phase === 'ready' ? 5 * 60 * 1000 : null,
  );

  const signedIn = (u: User) => {
    setUser(u);
    setPhase('ready');
    // Someone who opened /link to sign a TV in carries on there.
    if (window.location.hash.indexOf('#/link') !== 0) navigate('/', true);
  };

  const signOut = async () => {
    await api.logout().catch(() => undefined);
    setToken(null);
    setUser(null);
    setPhase('login');
  };

  switch (phase) {
    case 'loading':
      return <Spinner />;
    case 'connect':
      return <ConnectPage onDone={boot} />;
    case 'setup':
      return <SetupPage onDone={signedIn} />;
    case 'login':
      return (
        <LoginPage
          serverName={server?.name || 'Watchip'}
          onDone={signedIn}
          onChangeServer={
            tvApp
              ? () => tellTvApp('change-server')
              : window.location.protocol === 'file:'
                ? () => {
                    setServerUrl('');
                    setPhase('connect');
                  }
                : undefined
          }
        />
      );
    case 'offline':
      return (
        <>
          <ErrorMessage message={error || "Can't reach the server."} onRetry={boot} />
          {tvApp && (
            <div class="offline-actions">
              <Button onClick={() => tellTvApp('change-server')}>Choose another server</Button>
            </div>
          )}
        </>
      );
  }
  if (!user) return null;

  const [section, idText] = route.parts;
  const id = Number(idText);

  // The player takes over the whole screen.
  if (section === 'play' && id) {
    const t = route.query.get('t');
    return <PlayerPage key={`${id}`} id={id} start={t !== null ? Number(t) : null} />;
  }

  let page;
  let active = 'home';
  if (section === 'library' && id) {
    page = <LibraryPage key={id} id={id} />;
    active = `library-${id}`;
  } else if (section === 'item' && id) {
    page = <ItemPage key={id} id={id} isAdmin={user.is_admin} />;
    active = '';
  } else if (section === 'link') {
    page = <LinkPage user={user} initialCode={route.query.get('code') || ''} />;
    active = '';
  } else if (section === 'search') {
    page = <SearchPage />;
    active = 'search';
  } else if (section === 'settings') {
    page = (
      <SettingsPage
        user={user}
        onSignOut={signOut}
        onChangeServer={tvApp ? () => tellTvApp('change-server') : undefined}
        onLibrariesChanged={loadLibraries}
        onUpdateStatus={(status) => setUpdateAvailable(status.update_available)}
      />
    );
    active = 'settings';
  } else {
    page = <HomePage isAdmin={user.is_admin} />;
  }

  return (
    <div class="shell">
      <TopBar libraries={libraries} user={user} active={active} updateAvailable={updateAvailable} />
      <main class="content">{page}</main>
    </div>
  );
}

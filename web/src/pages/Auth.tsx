// First-run setup, sign-in and choosing a server.

import type { ComponentChildren } from 'preact';
import { useEffect, useState } from 'preact/hooks';

import { ApiError, type SignInCode, type User, api, getServerUrl, setServerUrl, setToken } from '../api';
import { QrCode } from '../components/QrCode';
import { Button, TextField } from '../components/ui';
import { usePageFocus } from '../hooks';
import { restoreFocus } from '../nav';
import { isTv } from '../platform';

/** The centred card with the logo that sign-in pages (and the TV apps' server picker) use. */
export function AuthFrame({ title, intro, wide, children }: {
  title?: string;
  intro?: string;
  wide?: boolean;
  children: ComponentChildren;
}) {
  return (
    <div class="auth-page">
      <div class={`auth-card${wide ? ' auth-card-wide' : ''}`}>
        <div class="brand brand-large">
          <span class="brand-mark">▶</span>
          <span class="brand-name">Watchip</span>
        </div>
        {title && <h1>{title}</h1>}
        {intro && <p class="muted">{intro}</p>}
        {children}
      </div>
    </div>
  );
}

export function SetupPage({ onDone }: { onDone: (user: User) => void }) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  usePageFocus('setup', true);

  const submit = async (e: Event) => {
    e.preventDefault();
    if (password !== confirm) {
      setError("The passwords don't match.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.setup(username, password);
      setToken(result.token);
      onDone(result.user);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <AuthFrame
      title="Welcome"
      intro="Create the administrator account for this server. You'll use it to add libraries and other users."
    >
      <form onSubmit={submit} class="form">
        <TextField label="Username" value={username} onInput={setUsername} autofocus autocomplete="username" />
        <TextField label="Password" type="password" value={password} onInput={setPassword} autocomplete="new-password" />
        <TextField label="Confirm password" type="password" value={confirm} onInput={setConfirm} autocomplete="new-password" />
        {error && <p class="form-error">{error}</p>}
        <Button type="submit" primary disabled={busy}>
          Create account
        </Button>
      </form>
    </AuthFrame>
  );
}

export function LoginPage({ serverName, onDone, onChangeServer }: {
  serverName: string;
  onDone: (user: User) => void;
  onChangeServer?: () => void;
}) {
  // TVs start with a code to enter on a phone; typing a password with a
  // remote is the fallback. Elsewhere it's the other way round.
  const [mode, setMode] = useState<'code' | 'password'>(isTv() ? 'code' : 'password');
  // Servers before 0.4.0 can't sign in with a code.
  const [codes, setCodes] = useState(true);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  usePageFocus('login', true);
  useEffect(() => {
    window.requestAnimationFrame(() => restoreFocus('login'));
  }, [mode]);

  const submit = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const result = await api.login(username, password);
      setToken(result.token);
      onDone(result.user);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  if (mode === 'code' && codes) {
    return (
      <AuthFrame title={`Sign in to ${serverName}`} wide>
        <CodeSignIn
          onDone={onDone}
          onUnavailable={() => {
            setCodes(false);
            setMode('password');
          }}
        />
        <div class="auth-actions" data-nav-group="login-actions">
          <Button onClick={() => setMode('password')} autofocus>
            Sign in with a password
          </Button>
          {onChangeServer && <Button onClick={onChangeServer}>Change server</Button>}
        </div>
      </AuthFrame>
    );
  }

  return (
    <AuthFrame title={`Sign in to ${serverName}`}>
      <form onSubmit={submit} class="form">
        <TextField label="Username" value={username} onInput={setUsername} autofocus autocomplete="username" />
        <TextField label="Password" type="password" value={password} onInput={setPassword} autocomplete="current-password" />
        {error && <p class="form-error">{error}</p>}
        <Button type="submit" primary disabled={busy}>
          Sign in
        </Button>
        {codes && <Button onClick={() => setMode('code')}>Sign in with a code</Button>}
        {onChangeServer && <Button onClick={onChangeServer}>Change server</Button>}
      </form>
    </AuthFrame>
  );
}

/** Where people enter sign-in codes: this server's /link page. */
function linkAddress(): string {
  const base = getServerUrl() || window.location.origin + window.location.pathname.replace(/\/[^/]*$/, '');
  return `${base}/link`;
}

/** Shows a code to enter on another device, and waits until it has been. */
function CodeSignIn({ onDone, onUnavailable }: { onDone: (user: User) => void; onUnavailable: () => void }) {
  const [code, setCode] = useState<SignInCode | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    let timer = 0;
    const start = async () => {
      let current: SignInCode;
      try {
        current = await api.createSignInCode();
      } catch (err) {
        if (cancelled) return;
        if (err instanceof ApiError && (err.status === 404 || err.status === 405)) {
          onUnavailable();
          return;
        }
        setError((err as Error).message);
        timer = window.setTimeout(start, 10000);
        return;
      }
      if (cancelled) return;
      setCode(current);
      setError(null);
      const expires = Date.now() + current.expires_in * 1000;
      const poll = async () => {
        if (cancelled) return;
        try {
          const result = await api.pollSignInCode(current.secret);
          if (cancelled) return;
          if (result.status === 'approved') {
            setToken(result.token);
            onDone(result.user);
            return;
          }
          if (result.status === 'expired') {
            start();
            return;
          }
        } catch {
          // A blip on the network: keep asking until the code expires.
        }
        if (Date.now() > expires) {
          start();
          return;
        }
        timer = window.setTimeout(poll, current.interval * 1000);
      };
      timer = window.setTimeout(poll, current.interval * 1000);
    };
    start();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, []);

  const address = linkAddress();
  if (!code) {
    return <p class={error ? 'form-error' : 'muted'}>{error || 'Getting a sign-in code…'}</p>;
  }
  return (
    <div class="code-sign-in">
      <div class="code-steps">
        <p>On your phone or computer, go to</p>
        <p class="code-address">{address.replace(/^https?:\/\//, '')}</p>
        <p>and enter this code:</p>
        <p class="code-value" aria-label={code.code.split('').join(' ')}>
          {code.code.slice(0, 3)}
          <span class="code-gap" />
          {code.code.slice(3)}
        </p>
        <p class="muted">Or scan the square with your phone's camera.</p>
      </div>
      <QrCode text={`${address}?code=${code.code}`} label="Sign-in link" />
    </div>
  );
}

export function ConnectPage({ onDone }: { onDone: () => void }) {
  const [url, setUrl] = useState(getServerUrl() || 'http://');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  usePageFocus('connect', true);

  const submit = async (e: Event) => {
    e.preventDefault();
    let value = url.trim();
    if (!/^https?:\/\//.test(value)) value = `http://${value}`;
    setBusy(true);
    setError(null);
    const previous = getServerUrl();
    setServerUrl(value);
    try {
      await api.server();
      onDone();
    } catch (err) {
      setServerUrl(previous);
      setError(err instanceof ApiError && err.status === 0 ? `Couldn't reach ${value}.` : (err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <AuthFrame title="Connect to your server" intro="Enter the address of your Watchip server, for example http://192.168.1.20:8460.">
      <form onSubmit={submit} class="form">
        <TextField label="Server address" type="url" value={url} onInput={setUrl} autofocus />
        {error && <p class="form-error">{error}</p>}
        <Button type="submit" primary disabled={busy}>
          Connect
        </Button>
      </form>
    </AuthFrame>
  );
}

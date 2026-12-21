// First-run setup, sign-in and choosing a server.

import type { ComponentChildren } from 'preact';
import { useState } from 'preact/hooks';

import { ApiError, type User, api, getServerUrl, setServerUrl, setToken } from '../api';
import { Button, TextField } from '../components/ui';
import { usePageFocus } from '../hooks';

function AuthFrame({ title, intro, children }: { title: string; intro?: string; children: ComponentChildren }) {
  return (
    <div class="auth-page">
      <div class="auth-card">
        <div class="brand brand-large">
          <span class="brand-mark">▶</span>
          <span class="brand-name">Watchip</span>
        </div>
        <h1>{title}</h1>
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
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  usePageFocus('login', true);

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

  return (
    <AuthFrame title={`Sign in to ${serverName}`}>
      <form onSubmit={submit} class="form">
        <TextField label="Username" value={username} onInput={setUsername} autofocus autocomplete="username" />
        <TextField label="Password" type="password" value={password} onInput={setPassword} autocomplete="current-password" />
        {error && <p class="form-error">{error}</p>}
        <Button type="submit" primary disabled={busy}>
          Sign in
        </Button>
        {onChangeServer && <Button onClick={onChangeServer}>Change server</Button>}
      </form>
    </AuthFrame>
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

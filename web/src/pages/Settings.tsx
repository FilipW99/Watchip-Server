// Server settings (admins) and account settings (everyone).

import { useState } from 'preact/hooks';

import { type FsListing, type Library, type LibraryKind, type User, api } from '../api';
import { Button, Dialog, ErrorMessage, Spinner, TextField } from '../components/ui';
import { SUBTITLE_LANGUAGES, languageName } from '../format';
import { useAsync, useInterval, usePageFocus } from '../hooks';

const SOURCE_URL = 'https://github.com/FilipW99/Watchip-Server';

export function SettingsPage({ user, onSignOut, onLibrariesChanged }: {
  user: User;
  onSignOut: () => void;
  onLibrariesChanged: () => void;
}) {
  usePageFocus('settings', true);
  return (
    <div class="settings">
      <h1>{user.is_admin ? 'Settings' : 'Account'}</h1>
      {user.is_admin && <LibrariesSection onChanged={onLibrariesChanged} />}
      {user.is_admin && <MetadataSection />}
      {user.is_admin && <SubtitlesSection />}
      {user.is_admin && <UsersSection self={user} />}
      <PlaybackSection />
      <AccountSection user={user} onSignOut={onSignOut} />
      {user.is_admin && <StatusSection />}
      <section class="settings-section">
        <h2>About</h2>
        <p class="muted">
          Watchip is free software under the GNU Affero General Public License v3.0. Source code:{' '}
          <a class="text-link focusable" href={SOURCE_URL} target="_blank" rel="noopener noreferrer">
            {SOURCE_URL.replace('https://', '')}
          </a>
        </p>
        <p class="muted">
          Watchip uses metadata and images from TMDB. This product uses the TMDB API but is not endorsed or certified
          by TMDB.
        </p>
      </section>
    </div>
  );
}

// ----- libraries -----

function LibrariesSection({ onChanged }: { onChanged: () => void }) {
  const { data, error, reload } = useAsync(() => api.libraries(), []);
  const [editing, setEditing] = useState<Library | 'new' | null>(null);
  const scanning = !!data && data.some((l) => l.task);
  useInterval(reload, scanning ? 2000 : null);

  const scan = async (library: Library, refresh: boolean) => {
    await api.scanLibrary(library.id, refresh).catch(() => undefined);
    reload();
  };

  return (
    <section class="settings-section">
      <h2>Libraries</h2>
      {error && <ErrorMessage message={error} onRetry={reload} />}
      {data && data.length === 0 && <p class="muted">No libraries yet. Add a folder with movies or shows.</p>}
      {data?.map((library) => (
        <div class="setting-row" key={library.id}>
          <div class="setting-text">
            <strong>{library.name}</strong>
            <span class="muted">
              {library.kind === 'movies' ? 'Movies' : 'Shows'} · {library.paths.join(', ')}
            </span>
            {library.task && (
              <span class="status-pill">{library.task.phase === 'scanning' ? 'Scanning files…' : 'Fetching metadata…'}</span>
            )}
          </div>
          <div class="setting-actions" data-nav-group={`library-${library.id}`}>
            <Button onClick={() => scan(library, false)} disabled={!!library.task}>
              Scan
            </Button>
            <Button onClick={() => scan(library, true)} disabled={!!library.task}>
              Refresh metadata
            </Button>
            <Button onClick={() => setEditing(library)}>Edit</Button>
          </div>
        </div>
      ))}
      <Button primary onClick={() => setEditing('new')} focusKey="add-library">
        Add library
      </Button>
      {editing && (
        <LibraryDialog
          library={editing === 'new' ? null : editing}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            reload();
            onChanged();
          }}
        />
      )}
    </section>
  );
}

function LibraryDialog({ library, onClose, onSaved }: { library: Library | null; onClose: () => void; onSaved: () => void }) {
  const [name, setName] = useState(library?.name || '');
  const [kind, setKind] = useState<LibraryKind>(library?.kind || 'movies');
  const [paths, setPaths] = useState<string[]>(library?.paths.length ? library.paths : ['']);
  const [browsing, setBrowsing] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

  const save = async (e: Event) => {
    e.preventDefault();
    setError(null);
    const cleaned = paths.map((p) => p.trim()).filter(Boolean);
    try {
      if (library) await api.updateLibrary(library.id, name, cleaned);
      else await api.createLibrary(name || (kind === 'movies' ? 'Movies' : 'Shows'), kind, cleaned);
      onSaved();
    } catch (err) {
      setError((err as Error).message);
    }
  };

  const remove = async () => {
    if (!library) return;
    try {
      await api.deleteLibrary(library.id);
      onSaved();
    } catch (err) {
      setError((err as Error).message);
    }
  };

  if (browsing !== null) {
    return (
      <FolderBrowser
        start={paths[browsing] || null}
        onCancel={() => setBrowsing(null)}
        onPick={(path) => {
          setPaths(paths.map((p, i) => (i === browsing ? path : p)));
          setBrowsing(null);
        }}
      />
    );
  }

  return (
    <Dialog title={library ? 'Edit library' : 'Add library'} onClose={onClose}>
      <form class="form" onSubmit={save}>
        {!library && (
          <div class="chips" data-nav-group="kind">
            {(['movies', 'shows'] as LibraryKind[]).map((k) => (
              <button
                type="button"
                key={k}
                class={`chip focusable${kind === k ? ' active' : ''}`}
                data-autofocus={kind === k ? '' : undefined}
                onClick={() => setKind(k)}
              >
                {k === 'movies' ? 'Movies' : 'Shows'}
              </button>
            ))}
          </div>
        )}
        <TextField label="Name" value={name} onInput={setName} placeholder={kind === 'movies' ? 'Movies' : 'Shows'} />
        {paths.map((path, index) => (
          <div class="path-row" key={index}>
            <TextField
              label={index === 0 ? 'Folders' : ''}
              value={path}
              onInput={(value) => setPaths(paths.map((p, i) => (i === index ? value : p)))}
              placeholder="/path/to/media"
            />
            <Button onClick={() => setBrowsing(index)}>Browse</Button>
            {paths.length > 1 && <Button onClick={() => setPaths(paths.filter((_, i) => i !== index))}>Remove</Button>}
          </div>
        ))}
        <Button onClick={() => setPaths(paths.concat(['']))}>Add another folder</Button>
        {error && <p class="form-error">{error}</p>}
        <div class="dialog-actions">
          <Button type="submit" primary>
            {library ? 'Save' : 'Add library'}
          </Button>
          <Button onClick={onClose}>Cancel</Button>
          {library &&
            (confirmDelete ? (
              <Button danger onClick={remove}>
                Delete “{library.name}”?
              </Button>
            ) : (
              <Button danger onClick={() => setConfirmDelete(true)}>
                Delete library
              </Button>
            ))}
        </div>
        {library && confirmDelete && (
          <p class="muted">Deleting a library removes it from Watchip. Your files are not touched.</p>
        )}
      </form>
    </Dialog>
  );
}

function FolderBrowser({ start, onPick, onCancel }: { start: string | null; onPick: (path: string) => void; onCancel: () => void }) {
  const [path, setPath] = useState<string | null>(start);
  const listing = useAsync<FsListing>(() => api.browse(path), [path]);

  return (
    <Dialog title="Choose a folder" onClose={onCancel}>
      <p class="muted folder-path">{listing.data?.path || 'Starting points'}</p>
      {listing.error && <p class="form-error">{listing.error}</p>}
      <div class="folder-list vscroll">
        {listing.loading && !listing.data && <Spinner />}
        {listing.data?.parent && (
          <button class="option focusable" onClick={() => setPath(listing.data!.parent)}>
            ⬑ Up
          </button>
        )}
        {listing.data?.entries.map((entry, index) => (
          <button
            key={entry.path}
            class="option focusable"
            data-autofocus={index === 0 ? '' : undefined}
            onClick={() => setPath(entry.path)}
          >
            📁 {entry.name}
          </button>
        ))}
        {listing.data && listing.data.entries.length === 0 && <p class="muted">No subfolders.</p>}
      </div>
      <div class="dialog-actions">
        <Button primary disabled={!listing.data?.path} onClick={() => listing.data?.path && onPick(listing.data.path)}>
          Use this folder
        </Button>
        <Button onClick={onCancel}>Cancel</Button>
      </div>
    </Dialog>
  );
}

// ----- metadata -----

function MetadataSection() {
  const { data, reload } = useAsync(() => api.settings(), []);
  const [key, setKey] = useState('');
  const [language, setLanguage] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const save = async (e: Event) => {
    e.preventDefault();
    setError(null);
    setMessage(null);
    try {
      await api.updateSettings({
        tmdb_api_key: key.trim() ? key.trim() : undefined,
        metadata_language: language ?? undefined,
      });
      setKey('');
      setMessage('Saved. Scan or refresh a library to fetch metadata.');
      reload();
    } catch (err) {
      setError((err as Error).message);
    }
  };

  if (!data) return null;
  return (
    <section class="settings-section">
      <h2>Metadata</h2>
      <p class="muted">
        Titles, posters and descriptions come from The Movie Database (TMDB). Create a free API key at
        themoviedb.org under Settings → API, then paste it here.
      </p>
      <form class="form" onSubmit={save}>
        {data.tmdb_api_key_from_config ? (
          <p>The TMDB API key is set in the server's configuration.</p>
        ) : (
          <TextField
            label={data.tmdb_api_key_set ? 'TMDB API key (saved; enter a new one to replace it)' : 'TMDB API key'}
            type="password"
            value={key}
            onInput={setKey}
            autocomplete="off"
          />
        )}
        <TextField label="Metadata language" value={language ?? data.metadata_language} onInput={setLanguage} placeholder="en-US" />
        {error && <p class="form-error">{error}</p>}
        {message && <p class="form-ok">{message}</p>}
        <Button type="submit" primary>
          Save
        </Button>
      </form>
    </section>
  );
}

// ----- subtitles -----

/** Offered first for automatic downloads. */
const COMMON_LANGUAGES = ['eng', 'swe', 'nor', 'dan', 'fin', 'ger', 'fre', 'spa', 'ita', 'dut'];

function SubtitlesSection() {
  const { data, reload } = useAsync(() => api.settings(), []);
  const [username, setUsername] = useState<string | null>(null);
  const [password, setPassword] = useState('');
  const [subdlKey, setSubdlKey] = useState('');
  const [languages, setLanguages] = useState<string[] | null>(null);
  const [allLanguages, setAllLanguages] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (!data) return null;
  const settings = data.subtitles;
  const selected = languages || settings.auto_languages;

  const update = async (body: Parameters<typeof api.updateSettings>[0], done: string) => {
    setError(null);
    setMessage(null);
    try {
      await api.updateSettings(body);
      setMessage(done);
      reload();
      return true;
    } catch (err) {
      setError((err as Error).message);
      return false;
    }
  };

  const signIn = async (e: Event) => {
    e.preventDefault();
    const name = (username === null ? settings.opensubtitles_username || '' : username).trim();
    if (await update({ opensubtitles_username: name, opensubtitles_password: password }, 'Signed in to OpenSubtitles.')) {
      setPassword('');
    }
  };

  const saveSubdl = async (e: Event) => {
    e.preventDefault();
    if (await update({ subdl_api_key: subdlKey.trim() }, subdlKey.trim() ? 'SubDL key saved.' : 'SubDL key removed.')) {
      setSubdlKey('');
    }
  };

  const toggle = (code: string) => {
    const next = selected.indexOf(code) === -1 ? selected.concat([code]) : selected.filter((c) => c !== code);
    setLanguages(next);
    update(
      { auto_subtitle_languages: next },
      next.length ? 'Missing subtitles will be downloaded automatically.' : 'Automatic downloads are off.',
    );
  };

  const choices = allLanguages
    ? SUBTITLE_LANGUAGES
    : COMMON_LANGUAGES.concat(selected.filter((code) => COMMON_LANGUAGES.indexOf(code) === -1));

  return (
    <section class="settings-section">
      <h2>Subtitles</h2>
      <p class="muted">
        Watchip can find subtitles online: in the player, choose Subtitles, then Search online. It can also download
        them by itself for every video that lacks them in the languages you pick below, after each library scan and
        every few hours.
      </p>

      <h3>Download automatically</h3>
      <div class="chips" data-nav-group="auto-subtitle-languages">
        {choices.map((code) => (
          <button
            type="button"
            key={code}
            class={`chip focusable${selected.indexOf(code) !== -1 ? ' active' : ''}`}
            aria-pressed={selected.indexOf(code) !== -1}
            onClick={() => toggle(code)}
          >
            {selected.indexOf(code) !== -1 ? '✓ ' : ''}
            {languageName(code)}
          </button>
        ))}
        {!allLanguages && (
          <button type="button" class="chip focusable" onClick={() => setAllLanguages(true)}>
            More languages
          </button>
        )}
      </div>
      <p class="muted">
        {selected.length
          ? `Downloading ${selected.map((code) => languageName(code)).join(', ')} subtitles when they're missing.`
          : 'Off. Pick one or more languages to turn it on.'}
      </p>

      <h3>SubDL</h3>
      <form class="form" onSubmit={saveSubdl}>
        <p class="muted">
          {settings.subdl_api_key_set
            ? 'Using your own SubDL API key.'
            : settings.subdl_builtin
              ? 'Ready to use: this copy of Watchip has a SubDL key. You can enter your own key instead.'
              : 'Create a free account at subdl.com and copy the API key from your account panel.'}
        </p>
        <TextField
          label={settings.subdl_api_key_set ? 'SubDL API key (saved; enter a new one to replace it)' : 'SubDL API key'}
          type="password"
          value={subdlKey}
          onInput={setSubdlKey}
          autocomplete="off"
        />
        <div class="dialog-actions" data-nav-group="subdl-actions">
          <Button type="submit" primary>
            Save
          </Button>
          {settings.subdl_api_key_set && (
            <Button onClick={() => update({ subdl_api_key: '' }, 'SubDL key removed.')}>Remove key</Button>
          )}
        </div>
      </form>

      {settings.opensubtitles_available && <h3>OpenSubtitles.com</h3>}
      {settings.opensubtitles_available && (
        <form class="form" onSubmit={signIn}>
          <p class="muted">
            Without an account, Watchip can download 5 subtitles a day. Sign in with a free account for 20 a day (VIP
            accounts get 1,000). Watchip keeps the password in its database so it can sign in again each day.
          </p>
          {settings.opensubtitles_status && <p class="status-line">{settings.opensubtitles_status}</p>}
          <TextField
            label="Username"
            value={username === null ? settings.opensubtitles_username || '' : username}
            onInput={setUsername}
            autocomplete="off"
          />
          <TextField label="Password" type="password" value={password} onInput={setPassword} autocomplete="off" />
          <div class="dialog-actions" data-nav-group="opensubtitles-actions">
            <Button type="submit" primary>
              Sign in
            </Button>
            {settings.opensubtitles_username && (
              <Button onClick={() => update({ opensubtitles_username: '' }, 'Signed out of OpenSubtitles.')}>
                Sign out
              </Button>
            )}
          </div>
        </form>
      )}

      {error && <p class="form-error">{error}</p>}
      {message && <p class="form-ok">{message}</p>}
      {settings.opensubtitles_available && <p class="muted attribution">Subtitles provided by OpenSubtitles.com</p>}
    </section>
  );
}

// ----- users -----

function UsersSection({ self }: { self: User }) {
  const { data, reload } = useAsync(() => api.users(), []);
  const [adding, setAdding] = useState(false);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [isAdmin, setIsAdmin] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const add = async (e: Event) => {
    e.preventDefault();
    setError(null);
    try {
      await api.createUser(username, password, isAdmin);
      setAdding(false);
      setUsername('');
      setPassword('');
      setIsAdmin(false);
      reload();
    } catch (err) {
      setError((err as Error).message);
    }
  };

  const remove = async (user: User) => {
    await api.deleteUser(user.id).catch(() => undefined);
    reload();
  };

  return (
    <section class="settings-section">
      <h2>Users</h2>
      {data?.map((user) => (
        <div class="setting-row" key={user.id}>
          <div class="setting-text">
            <strong>{user.username}</strong>
            <span class="muted">{user.is_admin ? 'Administrator' : 'User'}</span>
          </div>
          {user.id !== self.id && (
            <div class="setting-actions">
              <Button danger onClick={() => remove(user)}>
                Remove
              </Button>
            </div>
          )}
        </div>
      ))}
      <Button onClick={() => setAdding(true)}>Add user</Button>
      {adding && (
        <Dialog title="Add user" onClose={() => setAdding(false)}>
          <form class="form" onSubmit={add}>
            <TextField label="Username" value={username} onInput={setUsername} autofocus autocomplete="off" />
            <TextField label="Password" type="password" value={password} onInput={setPassword} autocomplete="new-password" />
            <button
              type="button"
              class={`chip focusable${isAdmin ? ' active' : ''}`}
              onClick={() => setIsAdmin(!isAdmin)}
            >
              {isAdmin ? '✓ Administrator' : 'Administrator'}
            </button>
            {error && <p class="form-error">{error}</p>}
            <div class="dialog-actions">
              <Button type="submit" primary>
                Add user
              </Button>
              <Button onClick={() => setAdding(false)}>Cancel</Button>
            </div>
          </form>
        </Dialog>
      )}
    </section>
  );
}

// ----- playback (per user) -----

function PlaybackSection() {
  const { data } = useAsync(() => api.preferences(), []);
  const [autoplay, setAutoplay] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (!data) return null;
  const on = autoplay === null ? data.autoplay_next : autoplay;

  const choose = async (value: boolean) => {
    setError(null);
    setAutoplay(value);
    try {
      const saved = await api.setPreferences({ autoplay_next: value });
      setAutoplay(saved.autoplay_next);
    } catch (err) {
      setAutoplay(null);
      setError((err as Error).message);
    }
  };

  return (
    <section class="settings-section">
      <h2>Playback</h2>
      <h3>Play the next episode automatically</h3>
      <div class="chips" data-nav-group="autoplay">
        {[true, false].map((value) => (
          <button
            type="button"
            key={String(value)}
            class={`chip focusable${on === value ? ' active' : ''}`}
            aria-pressed={on === value}
            onClick={() => choose(value)}
          >
            {on === value ? '✓ ' : ''}
            {value ? 'On' : 'Off'}
          </button>
        ))}
      </div>
      <p class="muted">
        {on
          ? 'Near the end of an episode the next one is shown, and it starts when the episode ends. After three ' +
            "episodes in a row without a button press, Watchip asks if you're still watching instead."
          : 'Near the end of an episode the next one is shown, and starts only when you choose Play.'}
      </p>
      {error && <p class="form-error">{error}</p>}
    </section>
  );
}

// ----- account -----

function AccountSection({ user, onSignOut }: { user: User; onSignOut: () => void }) {
  const [changing, setChanging] = useState(false);
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  const change = async (e: Event) => {
    e.preventDefault();
    setError(null);
    try {
      await api.changePassword(user.id, next, current);
      setChanging(false);
      setDone(true);
      setCurrent('');
      setNext('');
    } catch (err) {
      setError((err as Error).message);
    }
  };

  return (
    <section class="settings-section">
      <h2>Your account</h2>
      <p class="muted">Signed in as {user.username}.</p>
      {done && <p class="form-ok">Password changed.</p>}
      <div class="setting-actions" data-nav-group="account">
        <Button onClick={() => setChanging(true)}>Change password</Button>
        <Button onClick={onSignOut}>Sign out</Button>
      </div>
      {changing && (
        <Dialog title="Change password" onClose={() => setChanging(false)}>
          <form class="form" onSubmit={change}>
            <TextField label="Current password" type="password" value={current} onInput={setCurrent} autofocus autocomplete="current-password" />
            <TextField label="New password" type="password" value={next} onInput={setNext} autocomplete="new-password" />
            {error && <p class="form-error">{error}</p>}
            <div class="dialog-actions">
              <Button type="submit" primary>
                Change password
              </Button>
              <Button onClick={() => setChanging(false)}>Cancel</Button>
            </div>
          </form>
        </Dialog>
      )}
    </section>
  );
}

// ----- status -----

function StatusSection() {
  const { data } = useAsync(() => api.status(), []);
  if (!data) return null;
  return (
    <section class="settings-section">
      <h2>Server</h2>
      <dl class="facts">
        <dt>Version</dt>
        <dd>{data.version}</dd>
        <dt>Data folder</dt>
        <dd>{data.data_dir}</dd>
        <dt>ffmpeg</dt>
        <dd>{data.ffmpeg ? `${data.ffmpeg.version} (encoder: ${data.ffmpeg.video_encoder})` : 'Not found. Transcoding is off.'}</dd>
        <dt>Active streams</dt>
        <dd>{data.sessions.length}</dd>
      </dl>
    </section>
  );
}

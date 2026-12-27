// Server settings (admins) and account settings (everyone).

import { useEffect, useRef, useState } from 'preact/hooks';

import {
  type CastDevices,
  type FolderWatch,
  type FsListing,
  type Library,
  type ManualCastDevice,
  type LibraryKind,
  type ReleaseInfo,
  type SkippedFile,
  type UpdateSettings,
  type UpdateStatus,
  type User,
  api,
} from '../api';
import { publicHttps } from '../cast';
import { Button, Dialog, ErrorMessage, Spinner, TextField } from '../components/ui';
import { SUBTITLE_LANGUAGES, formatBytes, formatDate, languageName, timeAgo } from '../format';
import { useAsync, useInterval, usePageFocus } from '../hooks';
import { navigate } from '../router';

const SOURCE_URL = 'https://github.com/FilipW99/Watchip-Server';

export function SettingsPage({ user, onSignOut, onChangeServer, onLibrariesChanged, onUpdateStatus }: {
  user: User;
  onSignOut: () => void;
  /** In the TV apps: back to their list of servers. */
  onChangeServer?: () => void;
  onLibrariesChanged: () => void;
  onUpdateStatus: (status: UpdateStatus) => void;
}) {
  usePageFocus('settings', true);
  return (
    <div class="settings">
      <h1>{user.is_admin ? 'Settings' : 'Account'}</h1>
      {user.is_admin && <LibrariesSection onChanged={onLibrariesChanged} />}
      {user.is_admin && <MetadataSection />}
      {user.is_admin && <SubtitlesSection />}
      {user.is_admin && <UsersSection self={user} />}
      {user.is_admin && <CastingSection />}
      <PlaybackSection />
      <AccountSection user={user} onSignOut={onSignOut} onChangeServer={onChangeServer} />
      {user.is_admin && <UpdatesSection onStatus={onUpdateStatus} />}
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
  const [showSkipped, setShowSkipped] = useState<Library | null>(null);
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
            {watchNote(library) && <span class="muted">{watchNote(library)}</span>}
            {!!library.skipped_files && (
              <span class="muted">
                {library.skipped_files === 1 ? '1 file was' : `${library.skipped_files} files were`} skipped: Watchip
                couldn't tell what {library.skipped_files === 1 ? 'it is' : 'they are'}.
              </span>
            )}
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
            {!!library.skipped_files && <Button onClick={() => setShowSkipped(library)}>Skipped files</Button>}
          </div>
        </div>
      ))}
      <Button primary onClick={() => setEditing('new')} focusKey="add-library">
        Add library
      </Button>
      {showSkipped && <SkippedFilesDialog library={showSkipped} onClose={() => setShowSkipped(null)} />}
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

function every(seconds: number): string {
  if (seconds % 60 === 0) return seconds === 60 ? 'every minute' : `every ${seconds / 60} minutes`;
  return `every ${seconds} seconds`;
}

/** How a folder's changes are found, or why they aren't. */
function folderNote(folder: FolderWatch): string {
  if (!folder.available) return 'not available';
  const polled = folder.poll_seconds ? `checked for changes ${every(folder.poll_seconds)}` : '';
  if (folder.problem) {
    return `can't be watched (${folder.problem}); ${polled ? `${polled} instead` : 'new files show up at the next scan'}`;
  }
  if (folder.remote && polled) {
    return `network share${folder.filesystem ? ` (${folder.filesystem})` : ''}, ${polled}`;
  }
  if (folder.events) return polled ? `watched for changes and ${polled}` : 'watched for changes';
  return polled || 'not watched; new files show up at the next scan';
}

/** One line on how new files are found, for the library list. */
function watchNote(library: Library): string | null {
  const folders = library.watch || [];
  if (!folders.length) return null;
  if (folders.every((f) => f.available && f.events && !f.problem && !f.poll_seconds)) {
    return 'Watched for changes: new files show up within seconds';
  }
  const notes = folders.map((f) => folderNote(f));
  if (folders.length === 1) return notes[0].charAt(0).toUpperCase() + notes[0].slice(1);
  return folders.map((f, i) => `${f.path}: ${notes[i]}`).join(' · ');
}

/** A path shown from inside the library folder that holds it. */
function relativePath(path: string, roots: string[]): string {
  for (const root of roots) {
    const prefix = /[\\/]$/.test(root) ? root : root + (root.indexOf('\\') >= 0 ? '\\' : '/');
    if (path.indexOf(prefix) === 0) return path.slice(prefix.length);
  }
  return path;
}

function SkippedFilesDialog({ library, onClose }: { library: Library; onClose: () => void }) {
  const { data, error, loading } = useAsync<SkippedFile[]>(() => api.skippedFiles(library.id), [library.id]);
  return (
    <Dialog title={`Skipped in “${library.name}”`} onClose={onClose}>
      <p class="muted">
        Scans found these videos but couldn't tell what they are. Rename or move them, then scan the library again.
      </p>
      {error && <p class="form-error">{error}</p>}
      <div class="skipped-list vscroll">
        {loading && !data && <Spinner />}
        {data?.map((file, index) => (
          <div
            key={file.path}
            class="skipped-file focusable"
            tabIndex={0}
            data-autofocus={index === 0 ? '' : undefined}
          >
            <span class="skipped-path">{relativePath(file.path, library.paths)}</span>
            <span class="muted">{file.reason}</span>
          </div>
        ))}
        {data && data.length === 0 && <p class="muted">Nothing was skipped in the last scan.</p>}
      </div>
      <div class="dialog-actions">
        <Button primary onClick={onClose}>
          Close
        </Button>
      </div>
    </Dialog>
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

// ----- casting -----

function CastingSection() {
  const settings = useAsync(() => api.settings(), []);
  const found = useAsync(() => api.castDevices(), []);
  const [adding, setAdding] = useState(false);
  const [address, setAddress] = useState('');
  const [name, setName] = useState('');
  const [error, setError] = useState<string | null>(null);

  if (!settings.data || !found.data) return null;
  const cast = settings.data.cast;
  const devices = found.data;

  const save = async (list: ManualCastDevice[]) => {
    setError(null);
    try {
      await api.updateSettings({ cast_devices: list });
      settings.reload();
      found.reload();
      return true;
    } catch (err) {
      setError((err as Error).message);
      return false;
    }
  };

  const add = async (e: Event) => {
    e.preventDefault();
    const device: ManualCastDevice = { address: address.trim() };
    if (name.trim()) device.name = name.trim();
    if (await save(cast.devices.concat([device]))) {
      setAdding(false);
      setAddress('');
      setName('');
    }
  };

  if (!cast.enabled) {
    return (
      <section class="settings-section">
        <h2>Casting</h2>
        <p class="muted">Casting is turned off in Watchip's configuration file (enabled = false under [cast]).</p>
      </section>
    );
  }

  const discovered = devices.devices.filter((device) => !device.manual);
  const note = discoveryNote(devices, discovered.length);
  return (
    <section class="settings-section">
      <h2>Casting</h2>
      <p class="muted">
        The player's cast button plays videos on Chromecasts and Google TVs. Watchip finds them on its network and
        controls them itself, so it works from any browser and the TV app. When Watchip is opened over HTTPS, Chrome
        also offers the Chromecasts on the viewer's own network and casts to them itself, for when Watchip runs
        somewhere else. In Safari, the same button offers AirPlay to an Apple TV.
      </p>
      <p class="muted">
        {cast.server_url
          ? `Chromecasts load videos from ${cast.server_url}, as the configuration file says.`
          : "Chromecasts load videos from the address you opened Watchip at (or, for localhost, this computer's " +
            'network address). To choose one, set server_url under [cast] in the configuration file.'}
      </p>

      <h3>Found on the network</h3>
      {discovered.map((device) => (
        <div class="setting-row" key={device.id}>
          <div class="setting-text">
            <strong>{device.name}</strong>
            <span class="muted">{device.model ? `${device.model}, ${device.address}` : device.address}</span>
          </div>
        </div>
      ))}
      {note && <p class="muted">{note}</p>}

      <h3>Added by address</h3>
      {cast.devices.map((device, index) => (
        <div class="setting-row" key={device.address}>
          <div class="setting-text">
            <strong>{device.name || device.address}</strong>
            {device.name && <span class="muted">{device.address}</span>}
          </div>
          <div class="setting-actions">
            <Button danger onClick={() => save(cast.devices.filter((_, i) => i !== index))}>
              Remove
            </Button>
          </div>
        </div>
      ))}
      {!cast.devices.length && (
        <p class="muted">
          Add a Chromecast Watchip can't find by itself, by its IP address (see Settings, Network in the Google Home
          app).
        </p>
      )}
      {error && !adding && <p class="form-error">{error}</p>}
      <Button onClick={() => setAdding(true)}>Add Chromecast</Button>
      {adding && (
        <Dialog title="Add Chromecast" onClose={() => setAdding(false)}>
          <form class="form" onSubmit={add}>
            <TextField
              label="IP address (or host name)"
              value={address}
              onInput={setAddress}
              autofocus
              autocomplete="off"
            />
            <TextField label="Name (optional)" value={name} onInput={setName} autocomplete="off" />
            {error && <p class="form-error">{error}</p>}
            <div class="dialog-actions">
              <Button type="submit" primary>
                Add
              </Button>
              <Button onClick={() => setAdding(false)}>Cancel</Button>
            </div>
          </form>
        </Dialog>
      )}
    </section>
  );
}

function discoveryNote(devices: CastDevices, count: number): string {
  if (devices.discovery === 'failed') {
    return `Watchip couldn't look for Chromecasts: ${devices.discovery_error || 'unknown error'}.`;
  }
  if (devices.discovery === 'off') return 'Watchip is not looking for Chromecasts.';
  if (count) return '';
  if (publicHttps()) {
    // Host networking wouldn't help a server out on the internet.
    return (
      'None found. Watchip only finds Chromecasts on its own network, and viewers reach this one over the ' +
      "internet: Chrome casts to the Chromecasts in their homes itself, from the player's Cast button."
    );
  }
  if (devices.docker) {
    return (
      'None found. Watchip runs in Docker, where it only sees Chromecasts if the container uses host networking ' +
      '(network_mode: host). Only do that when this machine is on the same home network as the Chromecasts: host ' +
      'networking also opens port 8460 (plain http, no TLS) to every network the machine is on, unless bind ' +
      '(WATCHIP_BIND) limits it. Or add Chromecasts by address below.'
    );
  }
  return 'None found yet. Chromecasts answer within a few seconds when they are on the same network as Watchip.';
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

function AccountSection({ user, onSignOut, onChangeServer }: {
  user: User;
  onSignOut: () => void;
  onChangeServer?: () => void;
}) {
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
        <Button onClick={() => navigate('/link')}>Sign in a TV with a code</Button>
        <Button onClick={onSignOut}>Sign out</Button>
        {onChangeServer && <Button onClick={onChangeServer}>Change server</Button>}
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

// ----- updates -----

/** How often progress is polled during an install. */
const INSTALL_POLL_MS = 1000;
/** Shown when the server doesn't come back after an update. */
const RESTART_PATIENCE_MS = 90 * 1000;

function UpdatesSection({ onStatus }: { onStatus: (status: UpdateStatus) => void }) {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [slowRestart, setSlowRestart] = useState(false);
  const firstVersion = useRef<string | null>(null);
  const failedPolls = useRef(0);

  const apply = (next: UpdateStatus) => {
    // Watchip restarted with a new version: load its web client.
    if (firstVersion.current === null) firstVersion.current = next.current_version;
    else if (next.current_version !== firstVersion.current) {
      window.location.reload();
      return;
    }
    failedPolls.current = 0;
    setStatus(next);
    onStatus(next);
  };
  const run = async (action: () => Promise<UpdateStatus>) => {
    setError(null);
    try {
      apply(await action());
    } catch (err) {
      setError((err as Error).message);
    }
  };
  useEffect(() => {
    run(api.updateStatus);
  }, []);

  const phase = status ? status.install.phase : 'idle';
  const working = phase === 'downloading' || phase === 'installing';
  // Follow the install, and the restart after it: requests fail while
  // Watchip restarts, then the new version answers.
  useInterval(
    () =>
      api
        .updateStatus()
        .then(apply)
        .catch(() => {
          failedPolls.current += 1;
          if (failedPolls.current * INSTALL_POLL_MS > RESTART_PATIENCE_MS) setSlowRestart(true);
        }),
    working || phase === 'restarting' ? INSTALL_POLL_MS : null,
  );

  if (!status) {
    return error ? (
      <section class="settings-section">
        <h2>Updates</h2>
        <p class="form-error">{error}</p>
      </section>
    ) : null;
  }

  const latest = status.latest;
  const install = status.install;
  const check = async () => {
    setChecking(true);
    await run(api.checkForUpdates);
    setChecking(false);
  };
  const change = (body: Partial<UpdateSettings>) => run(() => api.setUpdateSettings(body));
  const startInstall = (version: string) => run(() => api.installUpdate(version));
  const offerInstall = status.update_available && status.can_install && !working && phase !== 'restarting';

  let headline: string;
  if (install.phase === 'downloading') {
    headline = `Downloading Watchip ${install.version}…`;
    if (install.total) headline += ` ${formatBytes(install.downloaded)} of ${formatBytes(install.total)}`;
  } else if (install.phase === 'installing') {
    headline = `Installing Watchip ${install.version}…`;
  } else if (install.phase === 'restarting') {
    headline = `Restarting with Watchip ${install.version}. This page reloads when it's back.`;
  } else if (status.update_available && latest) {
    headline = `Watchip ${latest.version} is available. This server runs ${status.current_version}.`;
  } else if (latest) {
    headline = `Watchip ${status.current_version} is up to date.`;
  } else {
    headline = `This server runs Watchip ${status.current_version}.`;
  }

  return (
    <section class="settings-section">
      <h2>Updates</h2>
      <p class="status-line">{headline}</p>
      {phase === 'idle' && <CheckedLine status={status} checking={checking} />}
      {install.phase === 'failed' && (
        <p class="form-error">
          Couldn't install Watchip {install.version}: {install.error}. Nothing was changed.
        </p>
      )}
      {slowRestart && (
        <p class="form-error">
          Watchip hasn't come back yet. If it doesn't, start it again by hand. The version you had before is kept
          next to the program as watchip-previous.
        </p>
      )}
      {status.last_update && phase === 'idle' && (
        <p class="muted">
          Updated from {status.last_update.from} on {formatDate(status.last_update.at)}. The version before is kept
          next to the program as watchip-previous, and a copy of the database from before the update is in the
          backups folder in Watchip's data folder.
        </p>
      )}
      {status.update_available && phase === 'idle' && <HowToUpdate status={status} />}

      <div class="setting-actions" data-nav-group="update-actions">
        {offerInstall && latest && (
          <Button primary onClick={() => startInstall(latest.version)}>
            {install.phase === 'failed' ? `Try ${latest.version} again` : `Install ${latest.version} and restart`}
          </Button>
        )}
        {!status.check_disabled && !working && phase !== 'restarting' && (
          <Button onClick={check} disabled={checking}>
            {checking ? 'Checking…' : 'Check now'}
          </Button>
        )}
      </div>
      {error && <p class="form-error">{error}</p>}
      {latest && status.update_available && <ReleaseNotes release={latest} />}

      <h3>Check for updates</h3>
      {status.check_disabled ? (
        <p class="muted">Turned off in the server's configuration file.</p>
      ) : (
        <OnOff
          group="update-check"
          value={status.settings.check}
          onChange={(value) => change({ check: value })}
          on="Twice a day"
          off="Off"
        />
      )}
      <p class="muted">Watchip asks GitHub whether a new release is out. Nothing else is sent.</p>

      {status.installation === 'archive' && status.can_install && (
        <div>
          <h3>Install updates automatically</h3>
          <OnOff
            group="update-automatic"
            value={status.settings.automatic}
            onChange={(value) => change({ automatic: value })}
          />
          <p class="muted">
            {status.settings.automatic
              ? 'A new release is installed a day after it comes out, at a time when nobody is watching. Watchip ' +
                'backs up its database first and restarts, which takes a few seconds.'
              : 'New releases are shown here and installed when you choose.'}
          </p>
        </div>
      )}

      <h3>Pre-releases</h3>
      <OnOff
        group="update-prereleases"
        value={status.settings.prereleases}
        onChange={(value) => change({ prereleases: value })}
        on="Include test versions"
        off="Stable releases only"
      />
    </section>
  );
}

function CheckedLine({ status, checking }: { status: UpdateStatus; checking: boolean }) {
  if (checking) return <p class="muted">Asking GitHub…</p>;
  if (status.check_error) return <p class="form-error">Couldn't check for updates: {status.check_error}.</p>;
  if (status.last_checked) return <p class="muted">Checked {timeAgo(status.last_checked)}.</p>;
  if (status.check_disabled || !status.settings.check) return <p class="muted">Checking for updates is off.</p>;
  return <p class="muted">Not checked yet; Watchip checks a minute after it starts.</p>;
}

/** What the admin does to update, which depends on how Watchip is installed. */
function HowToUpdate({ status }: { status: UpdateStatus }) {
  const version = status.latest ? status.latest.version : '';
  switch (status.installation) {
    case 'archive':
      if (!status.can_install) {
        return (
          <p class="muted">
            Watchip can't update itself here: {status.cannot_install}. Download the new version from GitHub and replace
            the files by hand.
          </p>
        );
      }
      if (!status.settings.automatic) return null;
      return (
        <p class="muted">
          {status.automatic_after && status.automatic_after * 1000 > Date.now()
            ? `Watchip installs it by itself after ${formatDate(status.automatic_after)}, when nobody is watching.`
            : 'Watchip installs it by itself the next time nobody is watching.'}
        </p>
      );
    case 'docker':
      return (
        <div>
          <p class="muted">
            This server runs in Docker, so it can't replace itself: pull the new image and recreate the container. Your
            libraries, users and settings are in the data volume and stay as they are. With Docker Compose, in the
            folder with your compose.yml:
          </p>
          <pre class="command">docker compose pull{'\n'}docker compose up -d</pre>
          <p class="muted">With docker run, pull the image, then remove the container and start it again as before:</p>
          <pre class="command">docker pull {status.docker_image}:latest</pre>
        </div>
      );
    case 'docker_source':
      return (
        <p class="muted">
          This server's Docker image was built from source. Build it again from the v{version} release (or the latest
          main), or switch to the published image, {status.docker_image || 'from GitHub'}, which updates with
          "docker compose pull".
        </p>
      );
    case 'source':
      return (
        <p class="muted">
          This copy of Watchip was built from source. To update, get the source of v{version} and build it again, or
          use a release download, which updates itself.
        </p>
      );
    case 'package':
      return <p class="muted">Watchip was installed with {status.package}. Update it there.</p>;
  }
  return null;
}

/** The release notes, with Markdown reduced to headings, lists and text. */
function ReleaseNotes({ release }: { release: ReleaseInfo }) {
  const MAX_LINES = 25;
  const plain = (text: string) =>
    text
      .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
      .replace(/\*\*([^*]+)\*\*/g, '$1')
      .replace(/`([^`]+)`/g, '$1');
  const lines = release.notes.split('\n').filter((line) => line.trim() !== '');
  const shown = lines.slice(0, MAX_LINES);
  return (
    <div class="release-notes">
      <h3>
        What's new in {release.name}
        {release.published_at ? <span class="muted"> · {formatDate(release.published_at)}</span> : null}
      </h3>
      {shown.map((line, index) => {
        const heading = /^#+\s*(.*)$/.exec(line);
        if (heading) return <h4 key={index}>{plain(heading[1])}</h4>;
        const item = /^\s*[-*]\s+(.*)$/.exec(line);
        if (item) return <p key={index} class="release-note-item">{plain(item[1])}</p>;
        return <p key={index}>{plain(line)}</p>;
      })}
      <p>
        <a class="text-link focusable" href={release.url} target="_blank" rel="noopener noreferrer">
          {lines.length > MAX_LINES ? 'All release notes on GitHub' : 'The release on GitHub'}
        </a>
      </p>
    </div>
  );
}

function OnOff({ group, value, onChange, on = 'On', off = 'Off' }: {
  group: string;
  value: boolean;
  onChange: (value: boolean) => void;
  on?: string;
  off?: string;
}) {
  return (
    <div class="chips" data-nav-group={group}>
      {[true, false].map((option) => (
        <button
          type="button"
          key={String(option)}
          class={`chip focusable${value === option ? ' active' : ''}`}
          aria-pressed={value === option}
          onClick={() => onChange(option)}
        >
          {value === option ? '✓ ' : ''}
          {option ? on : off}
        </button>
      ))}
    </div>
  );
}

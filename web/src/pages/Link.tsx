// Entering a code a TV (or another device) shows, to sign it in as the
// current user. Reached at /link, which TVs tell people to open.

import { useState } from 'preact/hooks';

import { type User, api } from '../api';
import { Button } from '../components/ui';
import { usePageFocus } from '../hooks';
import { navigate } from '../router';

export function LinkPage({ user, initialCode }: { user: User; initialCode: string }) {
  const [code, setCode] = useState(initialCode.toUpperCase());
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [signedIn, setSignedIn] = useState<string | null>(null);
  usePageFocus(signedIn ? 'link-done' : 'link', true);

  const submit = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const result = await api.approveSignInCode(code);
      setSignedIn(result.device_name);
      setCode('');
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div class="settings link-page">
      <h1>Sign in a TV or another device</h1>
      {signedIn ? (
        <>
          <p class="form-ok">
            {signedIn} is signed in as {user.username}.
          </p>
          <div class="setting-actions" data-nav-group="link-done">
            <Button primary onClick={() => navigate('/', true)} autofocus>
              Done
            </Button>
            <Button onClick={() => setSignedIn(null)}>Sign in another device</Button>
          </div>
        </>
      ) : (
        <form class="form" onSubmit={submit}>
          <p class="muted">
            Enter the code the device shows. It will be signed in as {user.username}. Only enter a code shown on a
            screen in front of you: whoever has the device can use your account.
          </p>
          <label class="field">
            <span class="field-label">Code</span>
            <input
              class="input input-large input-code focusable"
              value={code}
              maxLength={9}
              autocomplete="off"
              autocapitalize="characters"
              spellcheck={false}
              data-autofocus
              onInput={(e) => setCode((e.target as HTMLInputElement).value.toUpperCase())}
            />
          </label>
          {error && <p class="form-error">{error}</p>}
          <Button type="submit" primary disabled={busy || code.replace(/[^0-9a-z]/gi, '').length !== 6}>
            Sign in device
          </Button>
        </form>
      )}
    </div>
  );
}

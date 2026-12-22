// The LG and Samsung TV apps load this client from the server in a full
// screen frame (see src/tv/main.tsx) and say so with ?app=webos or
// ?app=tizen. The client tells the app when it has loaded, when Back on the
// home screen should leave the app, and when someone wants another server.

type Message = 'ready' | 'exit' | 'change-server';

function detect(): 'webos' | 'tizen' | null {
  if (window.parent === window) return null;
  const app = new URLSearchParams(window.location.search).get('app');
  return app === 'webos' || app === 'tizen' ? app : null;
}

/** Which TV app this client runs in, if any. */
export const tvApp = detect();

export function tellTvApp(message: Message) {
  if (!tvApp) return;
  try {
    // The app's page has no origin of its own (it's loaded from the TV), so
    // there is no narrower target; the messages carry nothing private.
    window.parent.postMessage({ watchip: message }, '*');
  } catch {
    // Not in a frame after all.
  }
}

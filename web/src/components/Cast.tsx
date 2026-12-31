// The cast picker ("Play on") and what the player shows while a video
// plays on another screen.

import { type CastDevices, type CastState, type Item, imageUrl } from '../api';
import { type CastTarget, publicHttps } from '../cast';
import { Button, Dialog } from './ui';

export function CastDialog({
  devices,
  casting,
  airPlay,
  chrome,
  onLocal,
  onDevice,
  onAirPlay,
  onChrome,
  onClose,
}: {
  devices: CastDevices | null;
  /** The device being cast to, if any. */
  casting: CastTarget | null;
  /** Offer AirPlay (Safari, with an AirPlay device around). */
  airPlay: boolean;
  /** Offer Chrome's own list of Chromecasts (Chrome, on an HTTPS page). */
  chrome: boolean;
  onLocal: () => void;
  onDevice: (id: string, name: string) => void;
  onAirPlay: () => void;
  onChrome: () => void;
  onClose: () => void;
}) {
  const list = devices && devices.enabled ? devices.devices : [];
  // The server's device being cast to.
  const castingId = casting && !casting.chrome ? casting.id : null;
  const fromChrome = casting && casting.chrome ? casting : null;
  return (
    <Dialog title="Play on" onClose={onClose}>
      <div class="option-list">
        <button
          class={`option focusable${casting === null ? ' active' : ''}`}
          data-autofocus={casting === null ? '' : undefined}
          onClick={onLocal}
        >
          {casting === null ? 'This device' : 'This device (stop casting)'}
        </button>
        {fromChrome && (
          <button class="option focusable active" data-autofocus="" onClick={onClose}>
            {fromChrome.name}
          </button>
        )}
        {list.map((device) => (
          <button
            key={device.id}
            class={`option focusable${device.id === castingId ? ' active' : ''}`}
            data-autofocus={device.id === castingId ? '' : undefined}
            onClick={() => onDevice(device.id, device.name)}
          >
            {device.name}
            {device.model && device.model !== device.name && <span class="option-note"> · {device.model}</span>}
          </button>
        ))}
        {chrome && (
          <button class="option focusable" onClick={onChrome}>
            {list.length > 0 || fromChrome ? 'Another Chromecast…' : 'Chromecast…'}
          </button>
        )}
        {airPlay && casting === null && (
          <button class="option focusable" onClick={onAirPlay}>
            AirPlay…
          </button>
        )}
      </div>
      {devices && devices.enabled && list.length === 0 && !chrome && (
        <p class="muted cast-note">{noDevicesNote(devices)}</p>
      )}
      {list.length === 0 && !airPlay && !chrome && (
        <div class="dialog-actions">
          <Button autofocus onClick={onClose}>
            Close
          </Button>
        </div>
      )}
    </Dialog>
  );
}

function noDevicesNote(devices: CastDevices): string {
  const add = 'An admin can add one by its address under Settings, Casting.';
  if (devices.discovery === 'failed') {
    return `Watchip couldn't look for Chromecasts (${devices.discovery_error || 'unknown error'}). ${add}`;
  }
  if (publicHttps()) {
    // A hosted server: the viewer's Chromecasts are on another network.
    return "No Chromecasts found on Watchip's network. Chrome can cast to the ones on yours: open Watchip in Chrome.";
  }
  if (devices.docker) {
    return (
      'No Chromecasts found. Watchip runs in Docker, which keeps it from seeing them unless the container uses ' +
      `host networking. ${add}`
    );
  }
  return `No Chromecasts found on Watchip's network. ${add}`;
}

const STATE_TEXT: Partial<Record<CastState, string>> = {
  loading: 'Loading…',
  buffering: 'Loading…',
  paused: 'Paused',
};

/** Fills the player while the video plays on another screen. */
export function CastScreen({
  name,
  state,
  item,
  note,
}: {
  name: string;
  state: CastState | null;
  item: Item | null;
  /** Something the other screen doesn't get, say. */
  note?: string;
}) {
  const art = item ? imageUrl(item.backdrop_path || item.still_path, 'w1280') : null;
  return (
    <div class="cast-screen" aria-live="polite">
      {art && <img class="cast-screen-art" src={art} alt="" />}
      <div class="cast-screen-text">
        <div class="cast-screen-label">Playing on</div>
        <div class="cast-screen-name">{name}</div>
        {state && STATE_TEXT[state] && <div class="cast-screen-state">{STATE_TEXT[state]}</div>}
        {note && <div class="cast-screen-note">{note}</div>}
      </div>
    </div>
  );
}

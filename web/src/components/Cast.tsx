// The cast picker ("Play on") and what the player shows while a video
// plays on another screen.

import { type CastDevices, type CastState, type Item, imageUrl } from '../api';
import { Button, Dialog } from './ui';

export function CastDialog({
  devices,
  casting,
  airPlay,
  onLocal,
  onDevice,
  onAirPlay,
  onClose,
}: {
  devices: CastDevices | null;
  /** The device being cast to, if any. */
  casting: string | null;
  /** Offer AirPlay (Safari, with an AirPlay device around). */
  airPlay: boolean;
  onLocal: () => void;
  onDevice: (id: string, name: string) => void;
  onAirPlay: () => void;
  onClose: () => void;
}) {
  const list = devices && devices.enabled ? devices.devices : [];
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
        {list.map((device) => (
          <button
            key={device.id}
            class={`option focusable${device.id === casting ? ' active' : ''}`}
            data-autofocus={device.id === casting ? '' : undefined}
            onClick={() => onDevice(device.id, device.name)}
          >
            {device.name}
            {device.model && device.model !== device.name && <span class="option-note"> · {device.model}</span>}
          </button>
        ))}
        {airPlay && casting === null && (
          <button class="option focusable" onClick={onAirPlay}>
            AirPlay…
          </button>
        )}
      </div>
      {devices && devices.enabled && list.length === 0 && <p class="muted cast-note">{noDevicesNote(devices)}</p>}
      {list.length === 0 && !airPlay && (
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
export function CastScreen({ name, state, item }: { name: string; state: CastState | null; item: Item | null }) {
  const art = item ? imageUrl(item.backdrop_path || item.still_path, 'w1280') : null;
  return (
    <div class="cast-screen" aria-live="polite">
      {art && <img class="cast-screen-art" src={art} alt="" />}
      <div class="cast-screen-text">
        <div class="cast-screen-label">Playing on</div>
        <div class="cast-screen-name">{name}</div>
        {state && STATE_TEXT[state] && <div class="cast-screen-state">{STATE_TEXT[state]}</div>}
      </div>
    </div>
  );
}

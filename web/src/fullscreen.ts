// Full screen for the player in a browser.
//
// The whole page goes full screen, not just the player, so dialogs stay
// visible and the next episode (a new player) stays full screen. Chromium
// before 71 and Safari before 16.4 only have the webkit-prefixed calls. An
// iPhone has none for pages (only its own video player, which would drop
// Watchip's subtitles and controls), and the TV apps fill the screen
// already, so neither gets the button.

import { isTv } from './platform';

interface PrefixedDocument {
  webkitFullscreenEnabled?: boolean;
  webkitFullscreenElement?: Element | null;
  webkitExitFullscreen?: () => void;
}

interface PrefixedElement {
  webkitRequestFullscreen?: () => void;
}

function prefixed(): PrefixedDocument {
  return document as unknown as PrefixedDocument;
}

/** Whether this browser can put the page in full screen. */
export function fullscreenSupported(): boolean {
  if (isTv()) return false;
  return !!(document.fullscreenEnabled || prefixed().webkitFullscreenEnabled);
}

/** Whether the page is in full screen (by this, not by the browser's own F11). */
export function isFullscreen(): boolean {
  return !!(document.fullscreenElement || prefixed().webkitFullscreenElement);
}

export function enterFullscreen() {
  const root = document.documentElement;
  try {
    if (root.requestFullscreen) {
      // Refused without a click or key press, or in a frame without
      // allowfullscreen; the button then does nothing.
      const result = root.requestFullscreen();
      if (result) result.catch(() => undefined);
    } else {
      const webkit = (root as unknown as PrefixedElement).webkitRequestFullscreen;
      if (webkit) webkit.call(root);
    }
  } catch {
    // Not allowed here.
  }
}

export function exitFullscreen() {
  if (!isFullscreen()) return;
  try {
    if (document.exitFullscreen) {
      const result = document.exitFullscreen();
      if (result) result.catch(() => undefined);
    } else {
      const webkit = prefixed().webkitExitFullscreen;
      if (webkit) webkit.call(document);
    }
  } catch {
    // Already left.
  }
}

export function toggleFullscreen() {
  if (isFullscreen()) exitFullscreen();
  else enterFullscreen();
}

/** Calls the listener whenever the page enters or leaves full screen. */
export function onFullscreenChange(listener: () => void): () => void {
  document.addEventListener('fullscreenchange', listener);
  document.addEventListener('webkitfullscreenchange', listener);
  return () => {
    document.removeEventListener('fullscreenchange', listener);
    document.removeEventListener('webkitfullscreenchange', listener);
  };
}

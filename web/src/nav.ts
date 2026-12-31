// Spatial (arrow-key) navigation for TV remotes, keyboards and gamepads.
//
// Any element with the `focusable` class takes part. Arrow keys move focus to
// the nearest focusable element in that direction; Enter activates it; Back
// (Escape, Backspace, or the remote's Back button) goes back.
//
// Markup hooks:
//   data-nav-scope    Restricts navigation to this subtree while it exists
//                     (dialogs, the player overlay). The last one wins.
//   data-nav-group    A row or grid that remembers its last focused child, so
//                     moving back into it lands where you left off.
//   data-nav-default  The child of a group to land on the first time in (the
//                     season or episode being shown).
//   data-autofocus    Preferred element to focus when a page opens.
//   data-focus-key    Stable id used to restore focus when returning to a page.

import { goBack } from './router';

export type Direction = 'left' | 'right' | 'up' | 'down';

export const KEY = {
  LEFT: 37,
  UP: 38,
  RIGHT: 39,
  DOWN: 40,
  ENTER: 13,
  ESCAPE: 27,
  BACKSPACE: 8,
  WEBOS_BACK: 461,
  TIZEN_BACK: 10009,
  PLAY: 415,
  PAUSE: 19,
  PLAY_PAUSE: 179,
  STOP: 413,
  REWIND: 412,
  FAST_FORWARD: 417,
  /** Previous / next track (keyboards' media keys, some remotes). */
  PREVIOUS_TRACK: 177,
  NEXT_TRACK: 176,
  SPACE: 32,
  /** Samsung remotes' play/pause key (MediaPlayPause). */
  TIZEN_PLAY_PAUSE: 10252,
  /** Samsung remotes' previous / next track keys (MediaTrackPrevious, MediaTrackNext). */
  TIZEN_PREVIOUS_TRACK: 10232,
  TIZEN_NEXT_TRACK: 10233,
  /** The subtitle (CC) key on TV remotes that have one. */
  SUBTITLES: 460,
  /** Samsung remotes' subtitle key (Caption). */
  TIZEN_CAPTION: 10221,
  C: 67,
  F: 70,
};

const SELECTOR = '.focusable';
const groupMemory = new WeakMap<Element, Element>();
const backHandlers: (() => boolean)[] = [];

/** Registers a Back handler; return true from it to consume the key. */
export function pushBackHandler(handler: () => boolean): () => void {
  backHandlers.push(handler);
  return () => {
    const index = backHandlers.lastIndexOf(handler);
    if (index >= 0) backHandlers.splice(index, 1);
  };
}

export function directionOf(event: KeyboardEvent): Direction | null {
  switch (event.keyCode) {
    case KEY.LEFT:
      return 'left';
    case KEY.RIGHT:
      return 'right';
    case KEY.UP:
      return 'up';
    case KEY.DOWN:
      return 'down';
    default:
      return null;
  }
}

function isTextInput(el: Element | null): el is HTMLInputElement | HTMLTextAreaElement {
  if (!el) return false;
  if (el.tagName === 'TEXTAREA') return true;
  if (el.tagName !== 'INPUT') return false;
  const type = (el as HTMLInputElement).type;
  return ['text', 'password', 'search', 'url', 'email', 'number', 'tel'].indexOf(type) >= 0;
}

/** Left/Right leave a text field only when the caret is already at that end. */
function caretAtEdge(el: HTMLInputElement | HTMLTextAreaElement, dir: Direction): boolean {
  try {
    const start = el.selectionStart;
    const end = el.selectionEnd;
    if (start === null || end === null || start !== end) return false;
    return dir === 'left' ? start === 0 : end === el.value.length;
  } catch {
    // Some input types don't expose a caret.
    return true;
  }
}

export function isBackKey(event: KeyboardEvent): boolean {
  const code = event.keyCode;
  if (code === KEY.WEBOS_BACK || code === KEY.TIZEN_BACK || code === KEY.ESCAPE) return true;
  return code === KEY.BACKSPACE && !isTextInput(document.activeElement);
}

function isVisible(el: HTMLElement): boolean {
  if (el.offsetWidth === 0 && el.offsetHeight === 0) return false;
  const style = window.getComputedStyle(el);
  return style.visibility !== 'hidden' && style.display !== 'none';
}

function isEnabled(el: HTMLElement): boolean {
  return !(el as HTMLButtonElement).disabled && el.getAttribute('aria-disabled') !== 'true';
}

function scopeRoot(): Element {
  const scopes = document.querySelectorAll('[data-nav-scope]');
  return scopes.length ? scopes[scopes.length - 1] : document.body;
}

function candidates(root: Element): HTMLElement[] {
  const list: HTMLElement[] = [];
  const nodes = root.querySelectorAll<HTMLElement>(SELECTOR);
  for (let i = 0; i < nodes.length; i++) {
    const el = nodes[i];
    if (isVisible(el) && isEnabled(el)) list.push(el);
  }
  return list;
}

/** Focuses an element and scrolls it into a comfortable position. */
export function focusElement(el: HTMLElement) {
  try {
    el.focus({ preventScroll: true });
  } catch {
    el.focus();
  }
  const group = el.closest('[data-nav-group]');
  if (group) groupMemory.set(group, el);
  scrollIntoView(el);
}

function scrollIntoView(el: HTMLElement) {
  // Horizontal rows scroll themselves, keeping a little context visible.
  const row = el.closest('.hscroll') as HTMLElement | null;
  if (row) {
    const pad = el.offsetWidth * 0.6;
    const left = el.offsetLeft;
    const right = left + el.offsetWidth;
    if (left - pad < row.scrollLeft) {
      smoothScroll(row, Math.max(0, left - pad), 'x');
    } else if (right + pad > row.scrollLeft + row.clientWidth) {
      smoothScroll(row, right + pad - row.clientWidth, 'x');
    }
  }
  if (el.closest('[data-nav-fixed]')) return;
  // Vertically, keep the focused element away from the screen edges.
  const scroller = el.closest('.vscroll') as HTMLElement | null;
  const rect = el.getBoundingClientRect();
  const viewTop = scroller ? scroller.getBoundingClientRect().top : 0;
  const viewHeight = scroller ? scroller.clientHeight : window.innerHeight;
  const margin = Math.min(viewHeight * 0.2, 160);
  const top = rect.top - viewTop;
  const bottom = top + rect.height;
  let delta = 0;
  if (top < margin + headerHeight(scroller)) delta = top - margin - headerHeight(scroller);
  else if (bottom > viewHeight - margin) delta = bottom - (viewHeight - margin);
  if (delta !== 0) {
    if (scroller) smoothScroll(scroller, scroller.scrollTop + delta, 'y');
    else window.scrollTo({ top: window.pageYOffset + delta, behavior: 'smooth' });
  }
}

function headerHeight(scroller: HTMLElement | null): number {
  if (scroller) return 0;
  const header = document.querySelector('.topbar') as HTMLElement | null;
  return header ? header.offsetHeight : 0;
}

function smoothScroll(el: HTMLElement, to: number, axis: 'x' | 'y') {
  if (typeof el.scrollTo === 'function') {
    el.scrollTo(axis === 'x' ? { left: to, behavior: 'smooth' } : { top: to, behavior: 'smooth' });
  } else if (axis === 'x') {
    el.scrollLeft = to;
  } else {
    el.scrollTop = to;
  }
}

interface Scored {
  el: HTMLElement;
  primary: number;
  secondary: number;
}

/** Picks the element to move to from `from` in direction `dir`. */
export function findNext(from: DOMRect, dir: Direction, list: HTMLElement[], exclude: Element | null): HTMLElement | null {
  const fx = from.left + from.width / 2;
  const fy = from.top + from.height / 2;
  const scored: Scored[] = [];
  for (const el of list) {
    if (el === exclude) continue;
    const r = el.getBoundingClientRect();
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height / 2;
    let primary: number;
    let secondary: number;
    switch (dir) {
      case 'right':
        if (cx <= fx + 1 || r.right <= from.right) continue;
        primary = Math.max(0, r.left - from.right);
        secondary = overlapGap(from.top, from.bottom, r.top, r.bottom, fy, cy);
        break;
      case 'left':
        if (cx >= fx - 1 || r.left >= from.left) continue;
        primary = Math.max(0, from.left - r.right);
        secondary = overlapGap(from.top, from.bottom, r.top, r.bottom, fy, cy);
        break;
      case 'down':
        if (cy <= fy + 1 || r.bottom <= from.bottom) continue;
        primary = Math.max(0, r.top - from.bottom);
        secondary = Math.abs(cx - fx);
        break;
      default:
        if (cy >= fy - 1 || r.top >= from.top) continue;
        primary = Math.max(0, from.top - r.bottom);
        secondary = Math.abs(cx - fx);
        break;
    }
    scored.push({ el, primary, secondary });
  }
  if (!scored.length) return null;
  // Take the nearest "line" in the direction of travel, then the candidate
  // best aligned with the current element within it.
  let minPrimary = Infinity;
  for (const s of scored) minPrimary = Math.min(minPrimary, s.primary);
  const tolerance = Math.max(24, (dir === 'up' || dir === 'down' ? from.height : from.width) * 0.3);
  let best: Scored | null = null;
  for (const s of scored) {
    if (s.primary > minPrimary + tolerance) continue;
    if (!best || s.secondary < best.secondary || (s.secondary === best.secondary && s.primary < best.primary)) {
      best = s;
    }
  }
  return best ? best.el : null;
}

/** Vertical distance between two horizontal bands; 0 when they overlap. */
function overlapGap(aTop: number, aBottom: number, bTop: number, bBottom: number, aCenter: number, bCenter: number): number {
  if (bBottom > aTop && bTop < aBottom) return Math.abs(bCenter - aCenter) * 0.1;
  return Math.min(Math.abs(bTop - aBottom), Math.abs(aTop - bBottom)) + Math.abs(bCenter - aCenter) * 0.1;
}

export function move(dir: Direction): boolean {
  const root = scopeRoot();
  const list = candidates(root);
  const active = document.activeElement as HTMLElement | null;
  const current = active && root.contains(active) && active.matches(SELECTOR) ? active : null;
  if (!current) {
    const first = pickInitial(list);
    if (first) focusElement(first);
    return !!first;
  }
  let next = findNext(current.getBoundingClientRect(), dir, list, current);
  if (!next) return false;
  const targetGroup = next.closest('[data-nav-group]');
  if (targetGroup && targetGroup !== current.closest('[data-nav-group]')) {
    const remembered = groupMemory.get(targetGroup) as HTMLElement | undefined;
    const preferred = targetGroup.querySelector<HTMLElement>('[data-nav-default]');
    if (remembered && targetGroup.contains(remembered) && list.indexOf(remembered) >= 0) {
      next = remembered;
    } else if (preferred && list.indexOf(preferred) >= 0) {
      next = preferred;
    }
  }
  focusElement(next);
  return true;
}

function pickInitial(list: HTMLElement[]): HTMLElement | null {
  for (const el of list) {
    if (el.hasAttribute('data-autofocus')) return el;
  }
  // Prefer the page's content over the navigation bar.
  for (const el of list) {
    if (el.closest('.content')) return el;
  }
  return list[0] || null;
}

// ----- focus restoration between pages -----

const savedFocus: Record<string, string> = {};

/** Remembers the focused element's key for the current route. */
export function saveFocus(routeKey: string) {
  const active = document.activeElement as HTMLElement | null;
  const key = active && active.getAttribute('data-focus-key');
  if (key) savedFocus[routeKey] = key;
}

/** Focuses the remembered element, the autofocus element or the first one. */
export function restoreFocus(routeKey: string) {
  const root = scopeRoot();
  const key = savedFocus[routeKey];
  if (key) {
    const el = root.querySelector<HTMLElement>(`[data-focus-key="${cssEscape(key)}"]`);
    if (el && isVisible(el)) {
      focusElement(el);
      return;
    }
  }
  const first = pickInitial(candidates(root));
  if (first) focusElement(first);
}

function cssEscape(value: string): string {
  return value.replace(/["\\]/g, '\\$&');
}

// ----- global key handling -----

function isEnter(event: KeyboardEvent): boolean {
  return event.keyCode === KEY.ENTER || event.which === KEY.ENTER || event.charCode === KEY.ENTER;
}

/**
 * Makes one press of OK (Enter) act once, on the element it was pressed on.
 *
 * Links open on keydown but buttons on keypress, and a TV remote's OK can
 * deliver its keypress, or repeat while held, after the link it opened has
 * shown the next page and focused that page's Play button. Choosing
 * something in Continue watching then started the player instead of
 * opening the episode's page. So a keypress whose focus moved since the
 * keydown, and the repeats of a held OK, are dropped.
 */
function guardEnterPresses() {
  // When the press still held went down (0 once let go), and where.
  let downAt = 0;
  let pressedOn: Element | null = null;
  const drop = (event: KeyboardEvent) => {
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  // Capture on window runs before every other key handler.
  window.addEventListener(
    'keydown',
    (event) => {
      if (!isEnter(event)) return;
      const now = Date.now();
      // Without a keyup in between, it's the same press repeating. (Not for
      // ever: a keyup can go missing, as when an on-screen keyboard takes it.)
      const repeat = event.repeat || (downAt > 0 && now - downAt < 800);
      downAt = now;
      if (repeat) {
        drop(event);
        return;
      }
      pressedOn = document.activeElement;
    },
    true,
  );
  window.addEventListener(
    'keypress',
    (event) => {
      if (!isEnter(event)) return;
      if (event.repeat || (pressedOn && document.activeElement !== pressedOn)) drop(event);
    },
    true,
  );
  const release = () => {
    downAt = 0;
    pressedOn = null;
  };
  window.addEventListener(
    'keyup',
    (event) => {
      if (isEnter(event)) release();
    },
    true,
  );
  // A key let go while the app wasn't focused never sends its keyup.
  window.addEventListener('blur', release);
}

let initialized = false;

export function initNavigation() {
  if (initialized) return;
  initialized = true;

  guardEnterPresses();

  // Runs after element handlers, so components can handle keys themselves
  // and call preventDefault().
  document.addEventListener('keydown', (event) => {
    if (event.defaultPrevented) return;
    const dir = directionOf(event);
    const active = document.activeElement;
    if (dir) {
      if (isTextInput(active) && (dir === 'left' || dir === 'right') && !caretAtEdge(active, dir)) return;
      if (active && active.tagName === 'SELECT') return;
      event.preventDefault();
      move(dir);
      return;
    }
    if (isBackKey(event)) {
      event.preventDefault();
      for (let i = backHandlers.length - 1; i >= 0; i--) {
        if (backHandlers[i]()) return;
      }
      goBack();
      return;
    }
    if (event.keyCode === KEY.ENTER && active && active.matches(SELECTOR)) {
      const tag = active.tagName;
      if (tag !== 'BUTTON' && tag !== 'A' && tag !== 'INPUT' && tag !== 'SELECT' && tag !== 'TEXTAREA') {
        event.preventDefault();
        (active as HTMLElement).click();
      }
    }
  });

  // A pointer (mouse, LG Magic Remote) moves focus to what it hovers.
  document.addEventListener('mouseover', (event) => {
    const target = event.target as Element | null;
    const el = target && (target.closest(SELECTOR) as HTMLElement | null);
    if (el && el !== document.activeElement && !isTextInput(document.activeElement)) {
      const group = el.closest('[data-nav-group]');
      if (group) groupMemory.set(group, el);
      try {
        el.focus({ preventScroll: true });
      } catch {
        el.focus();
      }
    }
  });
}

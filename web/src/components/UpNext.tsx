// "Up next": near the end of an episode the player offers the next one, and
// starts it by itself when the episode ends (unless the user turned
// autoplay off in Settings). After a few episodes in a row without anyone
// touching the remote, it stops and asks instead, so a sleeping viewer
// doesn't play through a whole season.
//
// Remote, while the player controls are hidden, the card has the focus:
//   OK               play the next episode now
//   Left / Right     move between the card's buttons
//   Back             cancel autoplay and hide the card (once the episode has
//                    ended: leave the player)
//   Up / Down        bring up the player controls, as usual

import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';

import { type Item, api, imageUrl } from '../api';
import { episodeCode } from '../format';
import { focusElement, isBackKey } from '../nav';
import { link, navigate } from '../router';
import { Button, Icon } from './ui';

/** The card appears this many seconds before the end... */
const SHOW_BEFORE_END_SECS = 30;
/** ...or in the last 5% of short videos, so it never covers much of them. */
const SHOW_BEFORE_END_SHARE = 0.05;
/** Episodes started by autoplay in a row before asking "Still watching?". */
const UNATTENDED_LIMIT = 3;

// Kept across players: each episode gets a new player.
const unattended = {
  /** The episode autoplay (or the card) is about to start. */
  next: 0,
  /** Episodes started by autoplay since the last key press or click. */
  count: 0,
};

interface Options {
  itemId: number;
  /** The episode after this one, once known. */
  next: Item | null | undefined;
  time: number;
  duration: number;
  /** Whether the player controls are showing (they have the remote then). */
  controlsShown: boolean;
  hideControls: () => void;
  /** Hides the card, e.g. while a dialog or an error is showing. */
  hidden: boolean;
  /** Leaves the player. */
  leave: () => void;
}

export interface UpNext {
  /** The card, or null. Render it before the player controls. */
  card: JSX.Element | null;
  /** True while the card has the remote: Left, Right and OK go to it. */
  active: boolean;
  /**
   * Call when the video has ended. Starts the next episode or shows the
   * card; false when there's nothing to go on to.
   */
  ended: () => boolean;
}

function play(next: Item) {
  const watch = next.watch;
  const resume = watch && !watch.watched && watch.position_secs > 0 ? watch.position_secs : 0;
  unattended.next = next.id;
  // Replace the finished episode in the history, so Back leaves the player.
  navigate(link.play(next.id, resume).slice(1), true);
}

export function useUpNext(options: Options): UpNext {
  const { next, time, duration, controlsShown, hidden } = options;
  const [autoplay, setAutoplay] = useState(true);
  const [cancelled, setCancelled] = useState(false);
  // The video ended and the card waits for an answer.
  const [waiting, setWaiting] = useState(false);
  const cardRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    // A player the user opened themselves starts a new run.
    if (unattended.next !== options.itemId) unattended.count = 0;
    unattended.next = 0;
    api
      .preferences()
      .then((prefs) => setAutoplay(prefs.autoplay_next))
      .catch(() => undefined);
    const attended = () => {
      unattended.count = 0;
    };
    window.addEventListener('keydown', attended, true);
    window.addEventListener('mousedown', attended, true);
    window.addEventListener('touchstart', attended, true);
    return () => {
      window.removeEventListener('keydown', attended, true);
      window.removeEventListener('mousedown', attended, true);
      window.removeEventListener('touchstart', attended, true);
    };
  }, []);

  const lead = duration > 0 ? Math.min(SHOW_BEFORE_END_SECS, duration * SHOW_BEFORE_END_SHARE) : 0;
  const remaining = Math.max(0, duration - time);
  const nearEnd = lead > 0 && remaining <= lead;

  // Seeking back out of the last seconds undoes Cancel.
  useEffect(() => {
    if (!nearEnd && !waiting) setCancelled(false);
  }, [nearEnd]);

  const shown = !!next && !cancelled && (nearEnd || waiting);
  const visible = shown && !hidden;
  const active = visible && !controlsShown;
  const stillWatching = autoplay && unattended.count >= UNATTENDED_LIMIT;
  const countingDown = autoplay && !stillWatching && !waiting;

  const latest = useRef({ options, cancelled, autoplay, waiting });
  latest.current = { options, cancelled, autoplay, waiting };

  const ended = useRef(() => {
    const current = latest.current;
    const following = current.options.next;
    if (!following || current.cancelled) return false;
    if (current.autoplay && unattended.count < UNATTENDED_LIMIT) {
      unattended.count += 1;
      play(following);
      return true;
    }
    setWaiting(true);
    current.options.hideControls();
    return true;
  }).current;

  // While the controls are hidden, the card has the remote.
  useEffect(() => {
    if (!active) return;
    const card = cardRef.current;
    const focused = document.activeElement;
    if (!card || (focused && card.contains(focused))) return;
    const button = card.querySelector<HTMLElement>('[data-autofocus]');
    if (button) focusElement(button);
  }, [active, waiting]);

  // Back cancels. Listening on the document's capture phase runs this after
  // the player's own key handling and before the app's Back handling.
  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      if (!isBackKey(event) || latest.current.waiting) return;
      event.preventDefault();
      event.stopPropagation();
      setCancelled(true);
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  }, [active]);

  if (!visible || !next) return { card: null, active: false, ended };

  const still = imageUrl(next.still_path, 'w300') || imageUrl(next.backdrop_path, 'w300');
  const code = episodeCode(next);
  let label = 'Up next';
  if (countingDown) {
    const secs = Math.ceil(remaining);
    label = `Next episode in ${secs} ${secs === 1 ? 'second' : 'seconds'}`;
  } else if (stillWatching && waiting) {
    label = 'Still watching?';
  }

  const card = (
    <div class="up-next" ref={cardRef} data-nav-scope role="group" aria-label="Up next">
      <div class="up-next-still wide-ratio">
        {still ? <img src={still} alt="" /> : <div class="card-placeholder" />}
      </div>
      <div class="up-next-body">
        <div class="up-next-label" aria-live="polite">
          {label}
        </div>
        <div class="up-next-title">
          {code && <span class="up-next-code">{code}</span>}
          {next.title}
        </div>
        <div class="up-next-actions">
          <Button primary autofocus icon={Icon.play} onClick={() => play(next)}>
            {countingDown ? 'Play now' : 'Play'}
          </Button>
          {waiting ? (
            <Button onClick={options.leave}>Back</Button>
          ) : (
            <Button onClick={() => setCancelled(true)}>{countingDown ? 'Cancel' : 'Hide'}</Button>
          )}
        </div>
      </div>
    </div>
  );
  return { card, active, ended };
}


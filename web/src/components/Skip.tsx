// "Skip intro" (and "Skip credits" for credits with more of the episode
// after them): a button that shows while the player is in one, and jumps to
// its end.
//
// Remote, while the player controls are hidden, the button has the focus:
//   OK               skip
//   Left / Right     seek, as usual
//   Up / Down        bring up the player controls, as usual

import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';

import type { Marker } from '../api';
import { focusElement } from '../nav';
import { Button, Icon } from './ui';

/** The button goes once this little of the intro is left. */
const HIDE_BEFORE_END_SECS = 1;

interface Options {
  markers: Marker[] | undefined;
  time: number;
  /** Whether the player controls are showing (they have the remote then). */
  controlsShown: boolean;
  /** Hides the button, e.g. while a dialog or an error is showing. */
  hidden: boolean;
  seek: (to: number) => void;
}

export interface Skip {
  button: JSX.Element | null;
  /** True while the button has the remote: OK goes to it. */
  active: boolean;
}

/** The marker the player is in that can be skipped. */
export function skippable(markers: Marker[] | undefined, time: number): Marker | null {
  if (!markers) return null;
  for (const marker of markers) {
    if (marker.kind === 'credits' && marker.at_end) continue;
    if (time >= marker.start_secs && time < marker.end_secs - HIDE_BEFORE_END_SECS) return marker;
  }
  return null;
}

export function useSkip(options: Options): Skip {
  const marker = skippable(options.markers, options.time);
  // A marker skipped stays hidden while the seek takes effect.
  const [skipped, setSkipped] = useState<Marker | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const visible = !!marker && marker !== skipped && !options.hidden;
  const active = visible && !options.controlsShown;

  useEffect(() => {
    if (!marker && skipped) setSkipped(null);
  }, [marker]);

  // While the controls are hidden, the button has the remote.
  useEffect(() => {
    if (!active || !ref.current) return;
    const focused = document.activeElement;
    if (focused && ref.current.contains(focused)) return;
    const button = ref.current.querySelector<HTMLElement>('.focusable');
    if (button) focusElement(button);
  }, [active, marker]);

  if (!visible || !marker) return { button: null, active: false };
  const skip = () => {
    setSkipped(marker);
    options.seek(marker.end_secs);
  };
  const button = (
    <div class="skip-marker" ref={ref}>
      <Button icon={Icon.skip} onClick={skip}>
        {marker.kind === 'intro' ? 'Skip intro' : 'Skip credits'}
      </Button>
    </div>
  );
  return { button, active };
}

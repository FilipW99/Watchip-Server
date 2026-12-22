// Draws ASS/SSA subtitles (parsed by ../ass.ts) over the video with HTML
// and CSS: each event is placed in the script's coordinates scaled to the
// picture, outlines and shadows are rings of text shadows, and fades,
// moves and karaoke update every frame.
//
// Kept cheap for TVs: the DOM only changes when the events on screen do
// (or a karaoke syllable starts); fades and moves only touch opacity and
// position. Unpositioned subtitles that would overlap are moved apart the
// way libass does it, and those at the bottom move up while the player
// controls are showing, like other subtitles.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';

import { type AssColor, type AssEvent, type AssRun, type AssScript, fadeAlpha, movePosition } from '../ass';
import { CueIndex } from '../subtitles';

interface Size {
  width: number;
  height: number;
}

interface Props {
  script: AssScript;
  video: HTMLVideoElement;
  /** The subtitle time, in seconds: normally the video's current time. */
  clock: () => number;
  /** The video file's picture size, for scripts whose outlines follow it. */
  storage: Size | null;
}

/** Where the picture is in the player, and script-to-screen scales. */
interface Layout {
  left: number;
  top: number;
  width: number;
  height: number;
  /** Screen pixels per script pixel. */
  sx: number;
  sy: number;
  /** How much wider than tall glyphs are drawn, as libass does it. */
  stretch: number;
  /** Screen pixels per outline and shadow pixel. */
  borderX: number;
  borderY: number;
}

/** CSS font size per ASS font size: ASS sizes a font by its whole height
 * (ascent plus descent), which for common fonts is about this much more
 * than the em size CSS uses. */
const FONT_EM = 0.88;
const FALLBACK_FONTS = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, 'Helvetica Neue', Arial, sans-serif";

function computeLayout(video: HTMLVideoElement, script: AssScript, storage: Size | null): Layout | null {
  const areaWidth = video.clientWidth;
  const areaHeight = video.clientHeight;
  if (!areaWidth || !areaHeight) return null;
  const videoWidth = video.videoWidth || (storage ? storage.width : areaWidth);
  const videoHeight = video.videoHeight || (storage ? storage.height : areaHeight);
  // The picture, letterboxed into the element (object-fit: contain).
  const fit = Math.min(areaWidth / videoWidth, areaHeight / videoHeight);
  const width = videoWidth * fit;
  const height = videoHeight * fit;
  const sx = width / script.playResX;
  const sy = height / script.playResY;
  // Like VSFilter and libass, glyphs keep the shape they have in the frame
  // the script was made for (its LayoutRes, else the video's stored
  // pixels): a 4:3 script on 16:9 video moves text apart but doesn't widen
  // it, while anamorphic video does widen it.
  const frame = script.layoutRes || storage;
  const stretch = frame ? width / height / (frame.width / frame.height) : 1;
  const byFrame = !script.scaledBorder && frame;
  return {
    left: (areaWidth - width) / 2,
    top: (areaHeight - height) / 2,
    width,
    height,
    sx,
    sy,
    stretch,
    borderX: byFrame ? width / frame.width : sx,
    borderY: byFrame ? height / frame.height : sy,
  };
}

function px(value: number): string {
  return `${Math.round(value * 100) / 100}px`;
}

/** An ASS colour as CSS, optionally ignoring its transparency. */
function cssColor(color: AssColor, opaque = false): string {
  const alpha = opaque ? 1 : (255 - (color >>> 24)) / 255;
  return `rgba(${color & 0xff},${(color >>> 8) & 0xff},${(color >>> 16) & 0xff},${Math.round(alpha * 1000) / 1000})`;
}

function opacityOf(color: AssColor): number {
  return Math.round(((255 - (color >>> 24)) / 255) * 1000) / 1000;
}

function fontStack(font: string): string {
  const name = font.replace(/^@/, '').replace(/["\\]/g, '');
  return name ? `"${name}", ${FALLBACK_FONTS}` : FALLBACK_FONTS;
}

/** Text shadows tracing a ring around the text: an outline of `rx` by `ry`
 * pixels, centred `dx`, `dy` from it. Thick rings get an inner ring too so
 * small letters don't show gaps. */
function ring(rx: number, ry: number, dx: number, dy: number, color: string, blur: number): string[] {
  const radius = Math.max(rx, ry);
  if (radius <= 0) return [`${px(dx)} ${px(dy)} ${px(blur)} ${color}`];
  const shadows: string[] = [];
  const add = (scale: number, count: number) => {
    for (let i = 0; i < count; i++) {
      const angle = (2 * Math.PI * i) / count;
      shadows.push(`${px(dx + Math.cos(angle) * rx * scale)} ${px(dy + Math.sin(angle) * ry * scale)} ${px(blur)} ${color}`);
    }
  };
  const count = radius < 1.5 ? 8 : radius < 4 ? 12 : 16;
  add(1, count);
  if (radius >= 3) add(0.5, count / 2);
  return shadows;
}

/** Karaoke: when a run switches from its secondary to its primary colour,
 * in ms from the event's start. */
function karaokeSwitch(run: AssRun): number {
  const k = run.karaoke;
  if (!k) return -Infinity;
  // \kf sweeps across the syllable; it switches half way here.
  return k.mode === 'kf' ? k.start + k.duration / 2 : k.start;
}

/** How many karaoke syllables of an event have started at `time`. */
function karaokeStep(event: AssEvent, time: number): number {
  let count = 0;
  const elapsed = (time - event.start) * 1000;
  for (const line of event.lines) {
    for (const run of line) {
      if (run.karaoke && karaokeSwitch(run) <= elapsed) count++;
    }
  }
  return count;
}

function hasKaraoke(event: AssEvent): boolean {
  return event.lines.some((line) => line.some((run) => !!run.karaoke));
}

/** The point an event is aligned to, in script pixels, at `ms` into it. */
function anchorOf(event: AssEvent, script: AssScript, ms: number): { x: number; y: number } {
  if (event.move) return movePosition(event.move, ms);
  if (event.pos) return event.pos;
  const h = (event.align - 1) % 3;
  const x = h === 0 ? event.marginL : h === 2 ? script.playResX - event.marginR : (event.marginL + script.playResX - event.marginR) / 2;
  const y = event.align >= 7 ? event.marginV : event.align >= 4 ? script.playResY / 2 : script.playResY - event.marginV;
  return { x, y };
}

function isPositioned(event: AssEvent): boolean {
  return !!(event.pos || event.move);
}

/** Bottom subtitles move up out of the way of the player controls. */
function liftsWithControls(event: AssEvent): boolean {
  return !isPositioned(event) && event.align <= 3;
}

type LayerKind = 'shadow' | 'outline' | 'fill';

function EventView({
  event,
  script,
  layout,
  time,
  register,
}: {
  event: AssEvent;
  script: AssScript;
  layout: Layout;
  time: number;
  register: (id: number, element: HTMLElement | null) => void;
}) {
  const elapsed = (time - event.start) * 1000;
  const first = event.lines.reduce<AssRun | undefined>((found, line) => found || line[0], undefined);
  const firstStyle = first ? first.style : null;
  // Horizontal scale of the whole event: the script's stretch, and \fscx
  // against \fscy of its first run. Everything inside is laid out before it.
  const stretch = layout.stretch * (firstStyle && firstStyle.scaleY > 0 ? firstStyle.scaleX / firstStyle.scaleY : 1) || 1;
  const box = event.borderStyle === 3 || event.borderStyle === 4;
  const anchor = anchorOf(event, script, elapsed);
  const h = (event.align - 1) % 3;
  const v = event.align >= 7 ? 0 : event.align >= 4 ? 50 : 100;
  const hPercent = h === 0 ? 0 : h === 1 ? 50 : 100;
  const textAlign = h === 0 ? 'left' : h === 1 ? 'center' : 'right';
  const wrapWidth = ((script.playResX - event.marginL - event.marginR) * layout.sx) / stretch;

  const layers: LayerKind[] = [];
  const runs = event.lines.reduce<AssRun[]>((all, line) => all.concat(line), []);
  if (runs.some((run) => run.style.shadowX !== 0 || run.style.shadowY !== 0)) layers.push('shadow');
  if (box || runs.some((run) => run.style.borderX > 0 || run.style.borderY > 0)) layers.push('outline');
  layers.push('fill');

  /** ASS lines are as tall as the font size, whatever the font. */
  const lineHeight = (size: number, scaleY: number) => px(size * (scaleY / 100) * layout.sy);

  const runStyle = (run: AssRun, layer: LayerKind): Record<string, string | number> => {
    const s = run.style;
    const css: Record<string, string | number> = {
      fontFamily: fontStack(s.font),
      fontSize: px(s.size * (s.scaleY / 100) * layout.sy * FONT_EM),
      lineHeight: lineHeight(s.size, s.scaleY),
      fontWeight: s.weight,
      fontStyle: s.italic ? 'italic' : 'normal',
    };
    const decoration = [s.underline ? 'underline' : '', s.strike ? 'line-through' : ''].join(' ').trim();
    if (decoration) css.textDecoration = decoration;
    if (s.spacing) css.letterSpacing = px((s.spacing * layout.sx) / stretch);
    const sung = !run.karaoke || karaokeSwitch(run) <= elapsed;
    const bx = (s.borderX * layout.borderX) / stretch;
    const by = s.borderY * layout.borderY;
    const blur = s.blur * layout.borderY;
    if (layer === 'fill') {
      css.color = cssColor(sung ? s.primary : s.secondary);
      return css;
    }
    css.color = 'transparent';
    const dx = (s.shadowX * layout.borderX) / stretch;
    const dy = s.shadowY * layout.borderY;
    if (box) {
      // A box behind each line, in the outline colour, reaching the
      // outline width past the text (a spread shadow, so the text doesn't
      // move), with its own shadow.
      const color = cssColor(layer === 'shadow' ? s.back : s.outline, true);
      css.backgroundColor = color;
      css.boxShadow = `0 0 0 ${px(Math.max(bx, by))} ${color}`;
      css.opacity = opacityOf(layer === 'shadow' ? s.back : s.outline);
      css.WebkitBoxDecorationBreak = 'clone';
      css.boxDecorationBreak = 'clone';
      if (layer === 'shadow') {
        css.position = 'relative';
        css.left = px(dx);
        css.top = px(dy);
      }
      return css;
    }
    // \ko hides the outline until the syllable is sung.
    const outlined = (bx > 0 || by > 0) && (sung || !run.karaoke || run.karaoke.mode !== 'ko');
    if (layer === 'outline') {
      if (!outlined) return css;
      if (s.primary >>> 24 === 0xff) {
        // Hollow text: a ring of shadows would fill the letters in.
        css.WebkitTextStroke = `${px(Math.max(bx, by))} ${cssColor(s.outline, true)}`;
      } else {
        css.textShadow = ring(bx, by, 0, 0, cssColor(s.outline, true), blur).join(',');
      }
      css.opacity = opacityOf(s.outline);
    } else {
      if (dx === 0 && dy === 0) return css;
      css.textShadow = (outlined ? ring(bx, by, dx, dy, cssColor(s.back, true), blur) : ring(0, 0, dx, dy, cssColor(s.back, true), blur)).join(
        ',',
      );
      css.opacity = opacityOf(s.back);
    }
    return css;
  };

  const lineClass = `ass-line ass-line-${textAlign}`;
  const rotation = event.rotation ? `rotate(${-event.rotation}deg)` : '';
  const origin = event.org ? { x: (event.org.x - anchor.x) * layout.sx, y: (event.org.y - anchor.y) * layout.sy } : { x: 0, y: 0 };
  const fade = event.fade ? 1 - fadeAlpha(event.fade, elapsed) / 255 : 1;

  return (
    <div
      ref={(element) => register(event.id, element)}
      class={`ass-event${liftsWithControls(event) ? ' ass-lift' : ''}`}
      style={{
        left: px(layout.left + anchor.x * layout.sx),
        top: px(layout.top + anchor.y * layout.sy),
        zIndex: event.layer,
        opacity: fade,
      }}
    >
      <div
        class="ass-rotate"
        style={rotation ? { transform: rotation, transformOrigin: `${px(origin.x)} ${px(origin.y)}` } : undefined}
      >
        <div
          class={`ass-box ass-wrap-${event.wrapStyle}`}
          data-wrap={wrapWidth}
          style={{
            maxWidth: event.wrapStyle === 2 ? 'none' : px(wrapWidth),
            textAlign,
            transform: `translate(${-hPercent}%, ${-v}%) scaleX(${Math.round(stretch * 1000) / 1000})`,
            transformOrigin: `${hPercent}% ${v}%`,
          }}
        >
          {layers.map((layer) => (
            <div key={layer} class={`ass-layer ass-${layer}`}>
              {event.lines.map((line, i) => (
                <div key={i} class={lineClass}>
                  <span class="ass-text">
                    {line.length ? (
                      line.map((run, j) => (
                        <span key={j} style={runStyle(run, layer)}>
                          {run.text}
                        </span>
                      ))
                    ) : (
                      // An empty line still takes up a line.
                      <span style={{ lineHeight: firstStyle ? lineHeight(firstStyle.size, firstStyle.scaleY) : '0' }}>{'\u00a0'}</span>
                    )}
                  </span>
                </div>
              ))}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

/** Wrap styles 0 and 3 break long lines into lines of about equal length,
 * as libass does, rather than filling the first line and leaving a word on
 * the next. Each line is measured unwrapped and given the width that
 * splits it evenly. */
function balanceLines(boxes: HTMLElement[]) {
  const pending: { box: HTMLElement; lines: HTMLElement[][]; widths: number[]; wrap: number }[] = [];
  for (const box of boxes) {
    if (box.getAttribute('data-balanced') === 'yes') continue;
    box.setAttribute('data-balanced', 'yes');
    const layers = Array.prototype.slice.call(box.children) as HTMLElement[];
    const lines = layers.map((layer) => Array.prototype.slice.call(layer.children) as HTMLElement[]);
    for (const layer of lines) for (const line of layer) line.style.whiteSpace = 'pre';
    pending.push({ box, lines, widths: [], wrap: parseFloat(box.getAttribute('data-wrap') || '0') });
  }
  // Read every width first, then write: one layout for all of them.
  for (const item of pending) {
    const fill = item.lines[item.lines.length - 1];
    item.widths = fill.map((line) => (line.firstElementChild as HTMLElement).offsetWidth);
  }
  for (const item of pending) {
    item.widths.forEach((width, i) => {
      const count = item.wrap > 0 ? Math.ceil(width / item.wrap) : 1;
      // A little extra, as words rarely split the line exactly evenly.
      const target = count > 1 ? Math.min(item.wrap, (width / count) * 1.08 + 1) : 0;
      for (const layer of item.lines) {
        const line = layer[i];
        line.style.whiteSpace = '';
        line.style.maxWidth = target ? px(target) : '';
      }
    });
  }
}

interface Segment {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

/** libass's fit_segment: how far to move a subtitle (up with `direction`
 * -1, down with 1) so it doesn't overlap those already placed. */
function fit(segment: Segment, placed: Segment[], direction: number): number {
  let shift = 0;
  const overlaps = (other: Segment) =>
    !(
      segment.bottom + shift <= other.top ||
      segment.top + shift >= other.bottom ||
      segment.right <= other.left ||
      segment.left >= other.right
    );
  if (direction > 0) {
    for (const other of placed) if (overlaps(other)) shift = other.bottom - segment.top;
  } else {
    for (let i = placed.length - 1; i >= 0; i--) if (overlaps(placed[i])) shift = placed[i].top - segment.bottom;
  }
  return shift;
}

export function AssSubtitles({ script, video, clock, storage }: Props) {
  const index = useMemo(() => new CueIndex<AssEvent>(script.events), [script]);
  const karaoke = useMemo(() => {
    const ids: Record<number, boolean> = {};
    for (const event of script.events) if (hasKaraoke(event)) ids[event.id] = true;
    return ids;
  }, [script]);
  const [layout, setLayout] = useState<Layout | null>(() => computeLayout(video, script, storage));
  const [shown, setShown] = useState<{ events: AssEvent[]; time: number }>({ events: [], time: 0 });
  const rootRef = useRef<HTMLDivElement>(null);
  const elements = useRef<Record<number, HTMLElement>>({});
  /** Collision shifts of subtitles on screen, kept while they stay. */
  const shifts = useRef<Record<number, number>>({});
  const layoutRef = useRef(layout);
  layoutRef.current = layout;
  const shownRef = useRef(shown);
  shownRef.current = shown;

  const register = useMemo(
    () => (id: number, element: HTMLElement | null) => {
      if (element) elements.current[id] = element;
      else delete elements.current[id];
    },
    [],
  );

  useEffect(() => {
    const update = () => {
      shifts.current = {};
      setLayout(computeLayout(video, script, storage));
    };
    update();
    window.addEventListener('resize', update);
    video.addEventListener('loadedmetadata', update);
    video.addEventListener('resize', update);
    return () => {
      window.removeEventListener('resize', update);
      video.removeEventListener('loadedmetadata', update);
      video.removeEventListener('resize', update);
    };
  }, [video, script, storage]);

  // Fades and moves, applied straight to the elements every frame.
  const animate = (time: number) => {
    const current = layoutRef.current;
    if (!current) return;
    for (const event of shownRef.current.events) {
      if (!event.fade && !event.move) continue;
      const element = elements.current[event.id];
      if (!element) continue;
      const elapsed = (time - event.start) * 1000;
      if (event.fade) element.style.opacity = String(1 - fadeAlpha(event.fade, elapsed) / 255);
      if (event.move) {
        const at = movePosition(event.move, elapsed);
        element.style.left = px(current.left + at.x * current.sx);
        element.style.top = px(current.top + at.y * current.sy);
      }
    }
  };

  useEffect(() => {
    let frame = 0;
    let key = '';
    const tick = () => {
      const time = clock();
      const events = index.at(time);
      const next = events.map((event) => (karaoke[event.id] ? `${event.id}:${karaokeStep(event, time)}` : event.id)).join(',');
      if (next !== key) {
        key = next;
        setShown({ events, time });
      } else {
        animate(time);
      }
      frame = window.requestAnimationFrame(tick);
    };
    tick();
    return () => window.cancelAnimationFrame(frame);
  }, [index, karaoke, clock]);

  // After drawing: balance wrapped lines, then move overlapping subtitles
  // apart, keeping the ones already on screen where they are.
  useLayoutEffect(() => {
    const root = rootRef.current;
    if (!root || !layout) return;
    const events = shown.events;
    const boxes: HTMLElement[] = [];
    for (const event of events) {
      const element = elements.current[event.id];
      if (!element || event.wrapStyle === 1 || event.wrapStyle === 2) continue;
      boxes.push(element.firstElementChild!.firstElementChild as HTMLElement);
    }
    balanceLines(boxes);

    const visible: Record<number, boolean> = {};
    for (const event of events) visible[event.id] = true;
    for (const id of Object.keys(shifts.current)) if (!visible[+id]) delete shifts.current[+id];

    // Read every position first...
    const origin = root.getBoundingClientRect();
    const groups: Record<string, { event: AssEvent; segment: Segment; element: HTMLElement }[]> = {};
    for (const event of events) {
      const element = elements.current[event.id];
      if (!element || isPositioned(event)) continue;
      const rect = (element.firstElementChild!.firstElementChild as HTMLElement).getBoundingClientRect();
      const applied = parseFloat(element.style.marginTop || '0') || 0;
      const key = `${event.layer}${liftsWithControls(event) ? 'l' : ''}`;
      (groups[key] = groups[key] || []).push({
        event,
        element,
        segment: {
          top: rect.top - origin.top - applied,
          bottom: rect.bottom - origin.top - applied,
          left: rect.left - origin.left,
          right: rect.right - origin.left,
        },
      });
    }
    // ...then place them.
    for (const key of Object.keys(groups)) {
      const group = groups[key];
      const placed: Segment[] = [];
      const add = (segment: Segment, shift: number) => {
        placed.push({ ...segment, top: segment.top + shift, bottom: segment.bottom + shift });
        placed.sort((a, b) => a.top - b.top);
      };
      for (const item of group) {
        const shift = shifts.current[item.event.id];
        if (shift !== undefined) add(item.segment, shift);
      }
      const fresh = group
        .filter((item) => shifts.current[item.event.id] === undefined)
        .sort((a, b) => a.event.start - b.event.start || a.event.id - b.event.id);
      for (const item of fresh) {
        const shift = fit(item.segment, placed, item.event.align <= 3 ? -1 : 1);
        shifts.current[item.event.id] = shift;
        add(item.segment, shift);
      }
      for (const item of group) {
        const shift = shifts.current[item.event.id] || 0;
        item.element.style.marginTop = shift ? px(shift) : '';
      }
    }
    animate(clock());
  }, [shown, layout]);

  if (!layout) return null;
  const ordered = shown.events.slice().sort((a, b) => a.layer - b.layer || a.id - b.id);
  return (
    <div ref={rootRef} class="ass" aria-hidden="true">
      {ordered.map((event) => (
        <EventView key={`${event.id}-${layout.width}x${layout.height}`} event={event} script={script} layout={layout} time={shown.time} register={register} />
      ))}
    </div>
  );
}

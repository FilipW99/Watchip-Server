// ASS/SSA subtitles: parsing a script into events with their styling, for
// the player to draw (components/AssSubtitles.tsx).
//
// What's kept follows libass, the renderer most players use: styles,
// colours and transparency, outlines and shadows, fonts and sizes,
// alignment and margins, \pos, \move, \org and \frz, fades, karaoke and
// wrapping. Not drawn: \t animations, \clip, drawings (\p), 3D rotation
// and shearing. Fonts embedded in the file aren't used: text falls back to
// the browser's fonts when the named one isn't installed.

/** An ASS colour: 0xAABBGGRR, with alpha 0 opaque and 255 transparent. */
export type AssColor = number;

/** How a stretch of text looks. */
export interface RunStyle {
  font: string;
  /** Font size in script pixels. */
  size: number;
  primary: AssColor;
  secondary: AssColor;
  outline: AssColor;
  back: AssColor;
  /** CSS font weight. */
  weight: number;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  /** Percent. */
  scaleX: number;
  scaleY: number;
  /** Extra space between letters, in script pixels. */
  spacing: number;
  borderX: number;
  borderY: number;
  shadowX: number;
  shadowY: number;
  blur: number;
}

export interface AssRun {
  text: string;
  style: RunStyle;
  /** Karaoke: when the syllable is sung, in ms from the event's start. */
  karaoke?: { start: number; duration: number; mode: 'k' | 'kf' | 'ko' };
}

export interface AssEvent {
  /** Order in the file, which also decides which is drawn on top. */
  id: number;
  /** Seconds. */
  start: number;
  end: number;
  layer: number;
  /** Lines of text, split at \N (and \n with wrap style 2). */
  lines: AssRun[][];
  /** Numpad layout: 1 bottom left ... 9 top right. */
  align: number;
  marginL: number;
  marginR: number;
  marginV: number;
  /** Where the alignment point goes, in script pixels (\pos). */
  pos: { x: number; y: number } | null;
  /** \move; times in ms from the event's start. */
  move: { x1: number; y1: number; x2: number; y2: number; t1: number; t2: number } | null;
  /** Centre of rotation (\org), in script pixels. */
  org: { x: number; y: number } | null;
  /** Degrees, counter-clockwise (\frz). */
  rotation: number;
  /** \fad/\fade: alphas (0 opaque, 255 transparent) and ms from the start. */
  fade: { a1: number; a2: number; a3: number; t1: number; t2: number; t3: number; t4: number } | null;
  /** 0 and 3 balanced, 1 greedy, 2 no wrapping. */
  wrapStyle: number;
  /** 1 outline and shadow, 3 (and 4) a box behind the text. */
  borderStyle: number;
}

export interface AssScript {
  playResX: number;
  playResY: number;
  /** The frame size the script was made for (LayoutResX/Y), if it says. */
  layoutRes: { width: number; height: number } | null;
  /** Whether outlines and shadows scale with the script (else the video). */
  scaledBorder: boolean;
  events: AssEvent[];
}

interface Style extends RunStyle {
  name: string;
  align: number;
  marginL: number;
  marginR: number;
  marginV: number;
  borderStyle: number;
  angle: number;
}

/** Whether a subtitle file is ASS or SSA (rather than WebVTT). */
export function looksLikeAss(text: string): boolean {
  return /^\uFEFF?\s*\[Script Info\]/i.test(text) || /^\[Events\]\s*$/im.test(text);
}

const DEFAULT_STYLE: Style = {
  name: 'Default',
  font: 'Arial',
  size: 18,
  primary: 0x00ffffff,
  secondary: 0x000000ff,
  outline: 0x00000000,
  back: 0x00000000,
  weight: 400,
  italic: false,
  underline: false,
  strike: false,
  scaleX: 100,
  scaleY: 100,
  spacing: 0,
  borderX: 2,
  borderY: 2,
  shadowX: 2,
  shadowY: 2,
  blur: 0,
  align: 2,
  marginL: 20,
  marginR: 20,
  marginV: 20,
  borderStyle: 1,
  angle: 0,
};

function num(text: string | undefined, fallback: number): number {
  const value = parseFloat(text || '');
  return isFinite(value) ? value : fallback;
}

/** "&H00FFFFFF", "&HFFFFFF&" or a decimal number. */
function parseColor(text: string | undefined, fallback: AssColor): AssColor {
  if (!text) return fallback;
  const trimmed = text.trim();
  const hex = /^&?h([0-9a-f]+)/i.exec(trimmed);
  if (hex) return parseInt(hex[1].slice(-8), 16) >>> 0;
  const value = parseInt(trimmed, 10);
  return isFinite(value) ? value >>> 0 : fallback;
}

function setRgb(color: AssColor, rgb: AssColor): AssColor {
  return ((color & 0xff000000) | (rgb & 0xffffff)) >>> 0;
}

function setAlpha(color: AssColor, alpha: number): AssColor {
  return (((alpha & 0xff) << 24) | (color & 0xffffff)) >>> 0;
}

/** The old SSA layout numbers (1-3 bottom, 5-7 top, 9-11 middle). */
function fromLegacyAlign(value: number): number {
  const h = value & 3 || 2;
  const v = value & 12;
  return h + (v === 4 ? 6 : v === 8 ? 3 : 0);
}

function parseTime(text: string): number {
  const match = /^\s*(\d+):(\d+):(\d+)(?:[.,](\d+))?/.exec(text);
  if (!match) return NaN;
  const fraction = match[4] ? parseInt(match[4], 10) / Math.pow(10, match[4].length) : 0;
  return parseInt(match[1], 10) * 3600 + parseInt(match[2], 10) * 60 + parseInt(match[3], 10) + fraction;
}

function splitFields(line: string, count: number): string[] {
  const fields: string[] = [];
  let rest = line;
  for (let i = 0; i < count - 1; i++) {
    const comma = rest.indexOf(',');
    if (comma === -1) break;
    fields.push(rest.slice(0, comma));
    rest = rest.slice(comma + 1);
  }
  fields.push(rest);
  return fields;
}

function parseStyle(fields: Record<string, string>, ssa: boolean): Style {
  const get = (name: string) => fields[name.toLowerCase()];
  const bold = num(get('Bold'), 0);
  const outline = Math.max(0, num(get('Outline'), DEFAULT_STYLE.borderX));
  const shadow = Math.max(0, num(get('Shadow'), DEFAULT_STYLE.shadowX));
  let align = num(get('Alignment'), 2) | 0;
  if (ssa) {
    // VSFilter's handling of values SSA doesn't define.
    if (align === 8) align = 3;
    else if (align === 4) align = 11;
    align = fromLegacyAlign(align);
  } else if (align < 1 || align > 9) {
    align = 2;
  }
  let back = parseColor(get('BackColour'), DEFAULT_STYLE.back);
  let outlineColor = parseColor(get('OutlineColour') || get('TertiaryColour'), DEFAULT_STYLE.outline);
  if (ssa) {
    // SSA draws outline and shadow in BackColour, the shadow half see-through.
    outlineColor = back;
    back = setAlpha(back, 0x80);
  }
  return {
    name: (get('Name') || 'Default').trim().replace(/^\*+/, ''),
    font: (get('Fontname') || DEFAULT_STYLE.font).trim(),
    size: num(get('Fontsize'), DEFAULT_STYLE.size),
    primary: parseColor(get('PrimaryColour'), DEFAULT_STYLE.primary),
    secondary: parseColor(get('SecondaryColour'), DEFAULT_STYLE.secondary),
    outline: outlineColor,
    back,
    weight: bold > 1 ? bold : bold !== 0 ? 700 : 400,
    italic: num(get('Italic'), 0) !== 0,
    underline: num(get('Underline'), 0) !== 0,
    strike: num(get('StrikeOut'), 0) !== 0,
    scaleX: Math.max(0, num(get('ScaleX'), 100)),
    scaleY: Math.max(0, num(get('ScaleY'), 100)),
    spacing: num(get('Spacing'), 0),
    borderX: outline,
    borderY: outline,
    shadowX: shadow,
    shadowY: shadow,
    blur: 0,
    align,
    marginL: num(get('MarginL'), DEFAULT_STYLE.marginL),
    marginR: num(get('MarginR'), DEFAULT_STYLE.marginR),
    marginV: num(get('MarginV'), DEFAULT_STYLE.marginV),
    borderStyle: num(get('BorderStyle'), 1) | 0,
    angle: num(get('Angle'), 0),
  };
}

function runStyle(style: Style): RunStyle {
  return {
    font: style.font,
    size: style.size,
    primary: style.primary,
    secondary: style.secondary,
    outline: style.outline,
    back: style.back,
    weight: style.weight,
    italic: style.italic,
    underline: style.underline,
    strike: style.strike,
    scaleX: style.scaleX,
    scaleY: style.scaleY,
    spacing: style.spacing,
    borderX: style.borderX,
    borderY: style.borderY,
    shadowX: style.shadowX,
    shadowY: style.shadowY,
    blur: style.blur,
  };
}

/** Override tag names, longest first where one starts another (as libass). */
const TAGS = [
  'xbord', 'ybord', 'xshad', 'yshad', 'fax', 'fay', 'iclip', 'blur', 'fscx', 'fscy', 'fsc', 'fsp', 'fs',
  'bord', 'move', 'frx', 'fry', 'frz', 'fr', 'fn', 'alpha', 'an', 'a', 'pos', 'fade', 'fad', 'org', 't',
  'clip', '1c', '2c', '3c', '4c', 'c', '1a', '2a', '3a', '4a', 'r', 'be', 'b', 'i', 'kt', 'kf', 'K', 'ko',
  'k', 'shad', 's', 'u', 'pbo', 'p', 'q', 'fe',
];

interface Tag {
  name: string;
  /** The text after the name, for tags without parentheses. */
  value: string;
  /** Comma-separated arguments in parentheses. */
  args: string[] | null;
}

/** Splits the inside of an override block ("\i1\pos(10,20)") into tags. */
function parseTags(block: string): Tag[] {
  const tags: Tag[] = [];
  let i = block.indexOf('\\');
  while (i !== -1 && i < block.length) {
    let j = i + 1;
    while (j < block.length && block.charAt(j) !== '\\' && block.charAt(j) !== '(') j++;
    const head = block.slice(i + 1, j).trim();
    let args: string[] | null = null;
    if (block.charAt(j) === '(') {
      // Up to the matching parenthesis: \t(...) holds other tags.
      let depth = 0;
      let k = j;
      for (; k < block.length; k++) {
        const c = block.charAt(k);
        if (c === '(') depth++;
        else if (c === ')' && --depth === 0) break;
      }
      args = block
        .slice(j + 1, k)
        .split(',')
        .map((arg) => arg.trim());
      j = k + 1;
    }
    let name = '';
    for (const known of TAGS) {
      if (head.indexOf(known) === 0) {
        name = known;
        break;
      }
    }
    if (name) tags.push({ name, value: head.slice(name.length).trim(), args });
    i = block.indexOf('\\', j);
  }
  return tags;
}

interface EventState {
  align: number | null;
  pos: AssEvent['pos'];
  move: AssEvent['move'];
  org: AssEvent['org'];
  rotation: number | null;
  fade: AssEvent['fade'];
  wrapStyle: number;
}

/** Turns a Dialogue line's text into lines of styled runs. */
function parseText(text: string, base: Style, styles: Record<string, Style>, duration: number, state: EventState): AssRun[][] {
  const lines: AssRun[][] = [[]];
  let style = runStyle(base);
  let drawing = false;
  let karaokeTime = 0;
  let karaoke: AssRun['karaoke'];

  const addText = (raw: string) => {
    if (drawing || !raw) return;
    const parts = raw.replace(/\\h/g, '\u00a0').split(state.wrapStyle === 2 ? /\\[Nn]/ : /\\N/);
    parts.forEach((part, index) => {
      if (index > 0) lines.push([]);
      // A soft break is a space, except in wrap style 2.
      const words = part.replace(/\\n/g, ' ');
      if (words) lines[lines.length - 1].push({ text: words, style: { ...style }, karaoke });
    });
  };

  const applyTag = (tag: Tag) => {
    const value = tag.value;
    const n = (fallback: number) => num(value, fallback);
    switch (tag.name) {
      case 'b': {
        const weight = value === '' ? base.weight : n(0);
        style.weight = weight > 1 ? weight : weight === 1 ? 700 : weight === 0 ? 400 : base.weight;
        break;
      }
      case 'i':
        style.italic = value === '' ? base.italic : n(0) !== 0;
        break;
      case 'u':
        style.underline = value === '' ? base.underline : n(0) !== 0;
        break;
      case 's':
        style.strike = value === '' ? base.strike : n(0) !== 0;
        break;
      case 'fn':
        style.font = value || base.font;
        break;
      case 'fs': {
        const size = n(0);
        if (value.charAt(0) === '+' || value.charAt(0) === '-') style.size = style.size * (1 + size / 10);
        else style.size = size > 0 ? size : base.size;
        break;
      }
      case 'fscx':
        style.scaleX = value === '' ? base.scaleX : Math.max(0, n(100));
        break;
      case 'fscy':
        style.scaleY = value === '' ? base.scaleY : Math.max(0, n(100));
        break;
      case 'fsc':
        style.scaleX = base.scaleX;
        style.scaleY = base.scaleY;
        break;
      case 'fsp':
        style.spacing = value === '' ? base.spacing : n(0);
        break;
      case 'bord':
        style.borderX = style.borderY = value === '' ? base.borderX : Math.max(0, n(0));
        break;
      case 'xbord':
        style.borderX = value === '' ? base.borderX : Math.max(0, n(0));
        break;
      case 'ybord':
        style.borderY = value === '' ? base.borderY : Math.max(0, n(0));
        break;
      case 'shad':
        style.shadowX = style.shadowY = value === '' ? base.shadowX : Math.max(0, n(0));
        break;
      case 'xshad':
        style.shadowX = value === '' ? base.shadowX : n(0);
        break;
      case 'yshad':
        style.shadowY = value === '' ? base.shadowY : n(0);
        break;
      case 'be':
      case 'blur':
        style.blur = value === '' ? 0 : Math.max(0, n(0));
        break;
      case 'c':
      case '1c':
        style.primary = setRgb(style.primary, value === '' ? base.primary : parseColor(value, base.primary));
        break;
      case '2c':
        style.secondary = setRgb(style.secondary, value === '' ? base.secondary : parseColor(value, base.secondary));
        break;
      case '3c':
        style.outline = setRgb(style.outline, value === '' ? base.outline : parseColor(value, base.outline));
        break;
      case '4c':
        style.back = setRgb(style.back, value === '' ? base.back : parseColor(value, base.back));
        break;
      case 'alpha': {
        if (value === '') {
          style.primary = setAlpha(style.primary, base.primary >>> 24);
          style.secondary = setAlpha(style.secondary, base.secondary >>> 24);
          style.outline = setAlpha(style.outline, base.outline >>> 24);
          style.back = setAlpha(style.back, base.back >>> 24);
        } else {
          const alpha = parseColor(value, 0) & 0xff;
          style.primary = setAlpha(style.primary, alpha);
          style.secondary = setAlpha(style.secondary, alpha);
          style.outline = setAlpha(style.outline, alpha);
          style.back = setAlpha(style.back, alpha);
        }
        break;
      }
      case '1a':
        style.primary = setAlpha(style.primary, value === '' ? base.primary >>> 24 : parseColor(value, 0) & 0xff);
        break;
      case '2a':
        style.secondary = setAlpha(style.secondary, value === '' ? base.secondary >>> 24 : parseColor(value, 0) & 0xff);
        break;
      case '3a':
        style.outline = setAlpha(style.outline, value === '' ? base.outline >>> 24 : parseColor(value, 0) & 0xff);
        break;
      case '4a':
        style.back = setAlpha(style.back, value === '' ? base.back >>> 24 : parseColor(value, 0) & 0xff);
        break;
      case 'an':
        if (state.align === null) {
          const align = n(0) | 0;
          state.align = align >= 1 && align <= 9 ? align : base.align;
        }
        break;
      case 'a':
        if (state.align === null) {
          const align = n(0) | 0;
          // VSFilter treats the undefined \a4 and \a8 as \a5.
          state.align = align >= 1 && align <= 11 ? fromLegacyAlign((align & 3) === 0 ? 5 : align) : base.align;
        }
        break;
      case 'pos':
        if (tag.args && tag.args.length === 2 && !state.pos && !state.move) {
          state.pos = { x: num(tag.args[0], 0), y: num(tag.args[1], 0) };
        }
        break;
      case 'move':
        if (tag.args && (tag.args.length === 4 || tag.args.length === 6) && !state.pos && !state.move) {
          const a = tag.args.map((arg) => num(arg, 0));
          let t1 = a.length === 6 ? a[4] : 0;
          let t2 = a.length === 6 ? a[5] : 0;
          if (t1 > t2) {
            const swap = t1;
            t1 = t2;
            t2 = swap;
          }
          if (t1 <= 0 && t2 <= 0) {
            t1 = 0;
            t2 = duration;
          }
          state.move = { x1: a[0], y1: a[1], x2: a[2], y2: a[3], t1, t2 };
        }
        break;
      case 'org':
        if (tag.args && tag.args.length === 2 && !state.org) {
          state.org = { x: num(tag.args[0], 0), y: num(tag.args[1], 0) };
        }
        break;
      case 'frz':
      case 'fr':
        if (state.rotation === null) state.rotation = value === '' ? base.angle : n(0);
        break;
      case 'fad':
      case 'fade':
        if (tag.args && !state.fade) {
          const a = tag.args.map((arg) => num(arg, 0));
          if (a.length === 2) {
            state.fade = { a1: 255, a2: 0, a3: 255, t1: 0, t2: a[0], t3: duration - a[1], t4: duration };
          } else if (a.length === 7) {
            state.fade = { a1: a[0], a2: a[1], a3: a[2], t1: a[3], t2: a[4], t3: a[5], t4: a[6] };
          }
        }
        break;
      case 'r': {
        const named = value ? styles[value.replace(/^\*+/, '')] : undefined;
        style = runStyle(named || base);
        break;
      }
      case 'k':
      case 'K':
      case 'kf':
      case 'ko': {
        const length = n(0) * 10;
        karaoke = { start: karaokeTime, duration: length, mode: tag.name === 'K' ? 'kf' : (tag.name as 'k' | 'kf' | 'ko') };
        karaokeTime += length;
        break;
      }
      case 'kt':
        karaokeTime = n(0) * 10;
        break;
      case 'p':
        drawing = n(0) > 0;
        break;
      case 'q': {
        const wrap = n(-1) | 0;
        if (wrap >= 0 && wrap <= 3) state.wrapStyle = wrap;
        break;
      }
      default:
      // \t, \clip, \iclip, \frx, \fry, \fax, \fay, \fe, \pbo: not drawn.
    }
  };

  let i = 0;
  while (i < text.length) {
    const open = text.indexOf('{', i);
    const close = open === -1 ? -1 : text.indexOf('}', open);
    if (open === -1 || close === -1) {
      addText(text.slice(i));
      break;
    }
    addText(text.slice(i, open));
    parseTags(text.slice(open + 1, close)).forEach(applyTag);
    i = close + 1;
  }
  return lines;
}

/** Parses an ASS or SSA script. Returns null when it has no [Events]. */
export function parseAss(source: string): AssScript | null {
  const info: Record<string, string> = {};
  const styles: Record<string, Style> = {};
  const dialogues: { fields: Record<string, string>; id: number }[] = [];
  let section = '';
  let styleFormat: string[] = [];
  let eventFormat: string[] = [];
  let ssa = false;
  let sawEvents = false;

  const lines = source.replace(/^\uFEFF/, '').split(/\r\n?|\n/);
  for (const raw of lines) {
    const line = raw.replace(/^\s+/, '');
    if (!line || line.charAt(0) === ';') continue;
    if (line.charAt(0) === '[') {
      section = line.trim().toLowerCase();
      if (section === '[v4 styles]') ssa = true;
      if (section === '[events]') sawEvents = true;
      continue;
    }
    const colon = line.indexOf(':');
    if (colon === -1) continue;
    const key = line.slice(0, colon).trim();
    const value = line.slice(colon + 1).replace(/^\s+/, '');
    if (section === '[script info]') {
      info[key.toLowerCase()] = value.trim();
    } else if (section === '[v4+ styles]' || section === '[v4 styles]') {
      if (key === 'Format') styleFormat = value.split(',').map((f) => f.trim().toLowerCase());
      else if (key === 'Style' && styleFormat.length) {
        const values = splitFields(value, styleFormat.length);
        const fields: Record<string, string> = {};
        styleFormat.forEach((name, index) => (fields[name] = values[index] || ''));
        const style = parseStyle(fields, ssa);
        styles[style.name] = style;
      }
    } else if (section === '[events]') {
      if (key === 'Format') eventFormat = value.split(',').map((f) => f.trim().toLowerCase());
      else if (key === 'Dialogue') {
        const format = eventFormat.length
          ? eventFormat
          : ['layer', 'start', 'end', 'style', 'name', 'marginl', 'marginr', 'marginv', 'effect', 'text'];
        const values = splitFields(value, format.length);
        const fields: Record<string, string> = {};
        format.forEach((name, index) => (fields[name] = values[index] || ''));
        dialogues.push({ fields, id: dialogues.length });
      }
    }
  }
  if (!sawEvents) return null;
  if ((info.scripttype || '').toLowerCase() === 'v4.00') ssa = true;

  let playResX = num(info.playresx, 0);
  let playResY = num(info.playresy, 0);
  if (playResX <= 0 && playResY <= 0) {
    playResX = 384;
    playResY = 288;
  } else if (playResY <= 0) {
    playResY = playResX === 1280 ? 1024 : Math.max(1, Math.round((playResX * 3) / 4));
  } else if (playResX <= 0) {
    playResX = playResY === 1024 ? 1280 : Math.round((playResY * 4) / 3);
  }
  const layoutX = num(info.layoutresx, 0);
  const layoutY = num(info.layoutresy, 0);
  const layoutRes = layoutX > 0 && layoutY > 0 ? { width: layoutX, height: layoutY } : null;
  const wrapStyle = num(info.wrapstyle, 0) | 0;
  const scaledBorder = /^\s*yes/i.test(info.scaledborderandshadow || '');

  const fallbackStyle = styles.Default || styles[Object.keys(styles)[0]] || DEFAULT_STYLE;
  const events: AssEvent[] = [];
  for (const { fields, id } of dialogues) {
    const start = parseTime(fields.start);
    const end = parseTime(fields.end);
    if (!(end > start)) continue;
    const style = styles[(fields.style || '').trim().replace(/^\*+/, '')] || fallbackStyle;
    const state: EventState = {
      align: null,
      pos: null,
      move: null,
      org: null,
      rotation: null,
      fade: null,
      wrapStyle: wrapStyle >= 0 && wrapStyle <= 3 ? wrapStyle : 0,
    };
    const lines = parseText(fields.text || '', style, styles, (end - start) * 1000, state);
    if (!lines.some((line) => line.some((run) => run.text.trim() !== ''))) continue;
    const margin = (name: string, fallback: number) => {
      const value = num(fields[name], 0);
      return value !== 0 ? value : fallback;
    };
    events.push({
      id,
      start,
      end,
      layer: ssa ? 0 : num(fields.layer, 0),
      lines,
      align: state.align || style.align,
      marginL: margin('marginl', style.marginL),
      marginR: margin('marginr', style.marginR),
      marginV: margin('marginv', style.marginV),
      pos: state.pos,
      move: state.move,
      org: state.org,
      rotation: state.rotation === null ? style.angle : state.rotation,
      fade: state.fade,
      wrapStyle: state.wrapStyle,
      borderStyle: style.borderStyle,
    });
  }
  return { playResX, playResY, layoutRes, scaledBorder, events };
}

/** Alpha (0 opaque, 255 transparent) of a fade at `t` ms into an event. */
export function fadeAlpha(fade: NonNullable<AssEvent['fade']>, t: number): number {
  const { a1, a2, a3, t1, t2, t3, t4 } = fade;
  if (t < t1) return a1;
  if (t < t2) return t2 > t1 ? a1 + ((a2 - a1) * (t - t1)) / (t2 - t1) : a2;
  if (t < t3) return a2;
  if (t < t4) return t4 > t3 ? a2 + ((a3 - a2) * (t - t3)) / (t4 - t3) : a3;
  return a3;
}

/** Position of a moving event at `t` ms into it. */
export function movePosition(move: NonNullable<AssEvent['move']>, t: number): { x: number; y: number } {
  const k = t <= move.t1 ? 0 : t >= move.t2 ? 1 : (t - move.t1) / (move.t2 - move.t1);
  return { x: move.x1 + (move.x2 - move.x1) * k, y: move.y1 + (move.y2 - move.y1) * k };
}

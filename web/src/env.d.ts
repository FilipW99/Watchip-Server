/// <reference types="vite/client" />

// hls.js ships its smaller "light" build (no subtitles, DRM or alternate
// audio renditions, which Watchip's HLS streams don't use) without types.
declare module 'hls.js/light' {
  export { default } from 'hls.js';
}

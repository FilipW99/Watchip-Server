import { defineConfig } from 'vite';

// The web client is also the future LG webOS app. webOS 5 (2020) ships
// Chromium 68, so the bundle is lowered to that. Keep CSS to features
// Chromium 68 supports too (no flex `gap`, `aspect-ratio`, `inset`,
// `clamp()` or `:focus-visible`).
export default defineConfig({
  base: './',
  oxc: {
    jsx: { runtime: 'automatic', importSource: 'preact' },
  },
  build: {
    target: ['chrome68', 'safari13', 'firefox78'],
    cssTarget: ['chrome68', 'safari13', 'firefox78'],
    outDir: 'dist',
    emptyOutDir: true,
    chunkSizeWarningLimit: 700,
  },
  server: {
    port: 5173,
    proxy: {
      '/api': 'http://127.0.0.1:8460',
    },
  },
});

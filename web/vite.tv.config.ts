import { type Plugin, defineConfig, mergeConfig } from 'vite';

import base from './vite.config.ts';

// The LG and Samsung TV apps' server picker (tv.html), built on its own
// into dist-tv so it can be packaged without the web client, which the apps
// load from the server. `npm run tv` builds it and the app packages.
//
// TV apps open their page from a file, and Chromium won't run module
// scripts from files (they need CORS), so this is one classic script.
function classicScript(): Plugin {
  return {
    name: 'watchip-classic-script',
    enforce: 'post',
    transformIndexHtml(html) {
      return html.replace(/<script type="module" crossorigin/g, '<script defer').replace(/ crossorigin/g, '');
    },
  };
}

export default mergeConfig(
  base,
  defineConfig({
    plugins: [classicScript()],
    build: {
      outDir: 'dist-tv',
      modulePreload: false,
      rollupOptions: {
        input: 'tv.html',
        output: { format: 'iife' },
      },
    },
  }),
);

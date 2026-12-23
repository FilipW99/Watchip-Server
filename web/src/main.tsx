import './polyfills';

import { render } from 'preact';

import { App } from './app';
import { initNavigation } from './nav';
import { tellTvApp } from './shell';
import './styles.css';

// TVs tell people to open <server>/link to sign them in with a code. The
// server answers every unknown path with this page, so route it here.
const LINK_PATH = /\/link\/?$/;
if (LINK_PATH.test(window.location.pathname)) {
  const code = new URLSearchParams(window.location.search).get('code');
  window.history.replaceState(
    null,
    '',
    `${window.location.pathname.replace(LINK_PATH, '/')}#/link${code ? `?code=${encodeURIComponent(code)}` : ''}`,
  );
}

initNavigation();
render(<App />, document.getElementById('app')!);
tellTvApp('ready');

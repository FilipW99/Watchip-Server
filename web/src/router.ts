// Hash-based routing (#/item/12). Hash routes need no server rewrites and
// keep working when the app is loaded from a file on a TV.

import { useEffect, useState } from 'preact/hooks';

import { tellTvApp } from './shell';

export interface Route {
  path: string;
  parts: string[];
  query: URLSearchParams;
}

function parse(): Route {
  const hash = window.location.hash.replace(/^#/, '') || '/';
  const [path, search = ''] = hash.split('?');
  return {
    path,
    parts: path.split('/').filter(Boolean),
    query: new URLSearchParams(search),
  };
}

export function useRoute(): Route {
  const [route, setRoute] = useState(parse);
  useEffect(() => {
    const update = () => setRoute(parse());
    window.addEventListener('hashchange', update);
    return () => window.removeEventListener('hashchange', update);
  }, []);
  return route;
}

export function navigate(path: string, replace = false) {
  const target = `#${path}`;
  if (replace) {
    window.location.replace(target);
  } else {
    window.location.hash = path;
  }
}

/** Goes back, or home when there is no in-app history; from home, out of the TV app. */
export function goBack() {
  const route = parse();
  if (route.path === '/') {
    tellTvApp('exit');
    return;
  }
  if (window.history.length > 1) {
    window.history.back();
  } else {
    navigate('/', true);
  }
}

export const link = {
  home: () => '#/',
  library: (id: number) => `#/library/${id}`,
  item: (id: number) => `#/item/${id}`,
  play: (id: number, start?: number) => `#/play/${id}${start !== undefined ? `?t=${Math.floor(start)}` : ''}`,
  search: () => '#/search',
  settings: () => '#/settings',
};

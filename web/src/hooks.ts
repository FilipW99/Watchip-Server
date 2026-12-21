import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';

import { restoreFocus, saveFocus } from './nav';

export interface AsyncState<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  reload: () => void;
}

/** Runs an async loader when `deps` change. */
export function useAsync<T>(load: () => Promise<T>, deps: unknown[]): AsyncState<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [version, setVersion] = useState(0);
  const reload = useCallback(() => setVersion((v) => v + 1), []);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    load()
      .then((value) => {
        if (cancelled) return;
        setData(value);
        setError(null);
      })
      .catch((err: Error) => {
        if (!cancelled) setError(err.message || 'Something went wrong');
      })
      .then(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, version]);

  return { data, error, loading, reload };
}

/**
 * Gives a page keyboard focus once its content is ready, restoring the
 * element that was focused when the user last left this page.
 */
export function usePageFocus(routeKey: string, ready: boolean) {
  const done = useRef(false);
  useLayoutEffect(() => {
    done.current = false;
  }, [routeKey]);
  useEffect(() => {
    if (!ready || done.current) return;
    done.current = true;
    // Wait a frame so the content is laid out.
    window.requestAnimationFrame(() => restoreFocus(routeKey));
  }, [ready, routeKey]);
  useEffect(() => {
    const save = () => saveFocus(routeKey);
    window.addEventListener('hashchange', save, true);
    return () => window.removeEventListener('hashchange', save, true);
  }, [routeKey]);
}

/** Calls `callback` every `ms` milliseconds while mounted. */
export function useInterval(callback: () => void, ms: number | null) {
  const saved = useRef(callback);
  saved.current = callback;
  useEffect(() => {
    if (ms === null) return;
    const id = window.setInterval(() => saved.current(), ms);
    return () => window.clearInterval(id);
  }, [ms]);
}

// Runtime features that the TVs' older browser engines lack (LG webOS 5 and
// Samsung Tizen 5.5 run Chromium 68 and 69). Imported first by both entry
// points, before anything can use them.

// Chromium 71+. Preact 11 schedules every re-render with it, so without it
// nothing updates after the first render.
if (typeof window.queueMicrotask !== 'function') {
  const resolved = Promise.resolve();
  window.queueMicrotask = (callback: VoidFunction) => {
    resolved.then(callback).catch((error) =>
      // Report it like the real one would, without breaking the queue.
      window.setTimeout(() => {
        throw error;
      }),
    );
  };
}

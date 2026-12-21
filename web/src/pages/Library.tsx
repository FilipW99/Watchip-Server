import { useEffect, useRef, useState } from 'preact/hooks';

import { type Item, api } from '../api';
import { PosterCard } from '../components/cards';
import { ErrorMessage, Spinner } from '../components/ui';
import { useAsync, usePageFocus } from '../hooks';

const PAGE_SIZE = 120;
const SORTS: { key: string; label: string }[] = [
  { key: 'title', label: 'A–Z' },
  { key: 'added', label: 'Recently added' },
  { key: 'year', label: 'Year' },
  { key: 'rating', label: 'Rating' },
];

const sortMemory: Record<number, string> = {};

export function LibraryPage({ id }: { id: number }) {
  const [sort, setSort] = useState(sortMemory[id] || 'title');
  const [items, setItems] = useState<Item[]>([]);
  const [total, setTotal] = useState(0);
  const [loadingMore, setLoadingMore] = useState(false);
  const library = useAsync(() => api.library(id), [id]);
  const first = useAsync(() => api.libraryItems(id, sort, 0, PAGE_SIZE), [id, sort]);
  const sentinel = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (first.data) {
      setItems(first.data.items);
      setTotal(first.data.total);
    }
  }, [first.data]);

  usePageFocus(`library-${id}-${sort}`, !!first.data);

  // Load further pages as the user approaches the end of the grid.
  useEffect(() => {
    const el = sentinel.current;
    if (!el || items.length >= total || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries[0].isIntersecting || loadingMore) return;
        setLoadingMore(true);
        api
          .libraryItems(id, sort, items.length, PAGE_SIZE)
          .then((page) => {
            setItems((current) => current.concat(page.items));
            setTotal(page.total);
          })
          .catch(() => undefined)
          .then(() => setLoadingMore(false));
      },
      { rootMargin: '800px' },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [items.length, total, loadingMore, id, sort]);

  if (first.error) return <ErrorMessage message={first.error} onRetry={first.reload} />;

  const changeSort = (key: string) => {
    sortMemory[id] = key;
    setSort(key);
  };

  return (
    <div class="library">
      <div class="page-header">
        <h1>{library.data ? library.data.name : '\u00a0'}</h1>
        <div class="chips" data-nav-group="sort">
          {SORTS.map((option) => (
            <button
              key={option.key}
              class={`chip focusable${sort === option.key ? ' active' : ''}`}
              onClick={() => changeSort(option.key)}
              data-focus-key={`sort-${option.key}`}
            >
              {option.label}
            </button>
          ))}
        </div>
        <span class="muted count">{total ? `${total} ${total === 1 ? 'title' : 'titles'}` : ''}</span>
      </div>
      {first.loading && !first.data ? (
        <Spinner />
      ) : items.length === 0 ? (
        <p class="muted">
          {library.data?.task ? 'Scanning this library…' : 'No items found. Check the library folders in Settings.'}
        </p>
      ) : (
        <div class="grid">
          {items.map((item, index) => (
            <div class="grid-cell" key={item.id}>
              <PosterCard item={item} autofocus={index === 0} />
            </div>
          ))}
        </div>
      )}
      <div ref={sentinel} class="sentinel" />
      {loadingMore && <Spinner />}
    </div>
  );
}

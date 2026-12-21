import { useEffect, useState } from 'preact/hooks';

import { type Item, api } from '../api';
import { PosterCard } from '../components/cards';
import { Spinner } from '../components/ui';
import { usePageFocus } from '../hooks';

let lastQuery = '';

export function SearchPage() {
  const [query, setQuery] = useState(lastQuery);
  const [results, setResults] = useState<Item[] | null>(null);
  const [loading, setLoading] = useState(false);
  usePageFocus('search', true);

  useEffect(() => {
    lastQuery = query;
    const q = query.trim();
    if (!q) {
      setResults(null);
      return;
    }
    setLoading(true);
    const timer = window.setTimeout(() => {
      api
        .search(q)
        .then(setResults)
        .catch(() => setResults([]))
        .then(() => setLoading(false));
    }, 250);
    return () => window.clearTimeout(timer);
  }, [query]);

  return (
    <div class="search">
      <div class="search-box">
        <input
          class="input input-large focusable"
          type="search"
          placeholder="Search movies and shows"
          value={query}
          data-autofocus
          data-focus-key="search-input"
          autocomplete="off"
          onInput={(e) => setQuery((e.target as HTMLInputElement).value)}
        />
      </div>
      {loading && !results && <Spinner />}
      {results && results.length === 0 && <p class="muted">No results for “{query.trim()}”.</p>}
      {results && results.length > 0 && (
        <div class="grid">
          {results.map((item) => (
            <div class="grid-cell" key={item.id}>
              <PosterCard item={item} />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

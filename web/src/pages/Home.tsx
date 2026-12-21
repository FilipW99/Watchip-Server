import { api } from '../api';
import { PosterCard, Row, WideCard } from '../components/cards';
import { ErrorMessage, Spinner } from '../components/ui';
import { useAsync, usePageFocus } from '../hooks';
import { link } from '../router';

export function HomePage({ isAdmin }: { isAdmin: boolean }) {
  const { data, error, loading, reload } = useAsync(() => api.home(), []);
  usePageFocus('home', !!data);

  if (error) return <ErrorMessage message={error} onRetry={reload} />;
  if (loading && !data) return <Spinner />;
  if (!data) return null;

  if (data.libraries.length === 0) {
    return (
      <div class="empty-state">
        <h1>Nothing here yet</h1>
        {isAdmin ? (
          <>
            <p class="muted">Add a library with your movies or shows to get started.</p>
            <a class="btn btn-primary focusable" href={link.settings()} data-autofocus>
              Add a library
            </a>
          </>
        ) : (
          <p class="muted">Ask the server's administrator to add a library.</p>
        )}
      </div>
    );
  }

  return (
    <div class="home">
      {data.continue_watching.length > 0 && (
        <Row title="Continue watching" id="continue">
          {data.continue_watching.map((item) => (
            <WideCard key={item.id} item={item} focusKey={`continue-${item.id}`} />
          ))}
        </Row>
      )}
      {data.libraries.map(({ library, recently_added }) =>
        recently_added.length === 0 ? (
          <section class="row" key={library.id}>
            <h2 class="row-title">{library.name}</h2>
            <p class="muted row-empty">
              {library.task ? 'Scanning…' : 'No items found in this library yet.'}
            </p>
          </section>
        ) : (
          <Row key={library.id} title={`Recently added in ${library.name}`} id={`recent-${library.id}`}>
            {recently_added.map((item) => (
              <PosterCard key={item.id} item={item} focusKey={`recent-${library.id}-${item.id}`} />
            ))}
          </Row>
        ),
      )}
    </div>
  );
}

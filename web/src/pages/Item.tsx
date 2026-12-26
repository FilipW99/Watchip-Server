// Details for a movie, show, season or episode.

import { useEffect, useState } from 'preact/hooks';

import { type Item, type ItemDetail, type MetadataCandidate, api, imageUrl } from '../api';
import { Button, Dialog, ErrorMessage, Icon, Spinner, TextField } from '../components/ui';
import { episodeCode, fileSummary, formatDuration, formatRuntime, progressFraction } from '../format';
import { useAsync, usePageFocus } from '../hooks';
import { focusElement } from '../nav';
import { link, navigate } from '../router';

export function ItemPage({ id, isAdmin }: { id: number; isAdmin: boolean }) {
  const { data, error, loading, reload } = useAsync(() => api.item(id), [id]);
  usePageFocus(`item-${id}`, !!data);

  if (error) return <ErrorMessage message={error} onRetry={reload} />;
  if (loading && !data) return <Spinner />;
  if (!data) return null;

  return (
    <div class="detail">
      <Backdrop item={data} />
      <div class="detail-body">
        <div class="detail-main">
          <Poster item={data} />
          <div class="detail-info">
            <Heading item={data} />
            <MetaLine item={data} />
            {data.tagline && <p class="tagline">{data.tagline}</p>}
            {data.overview && <p class="overview">{data.overview}</p>}
            <Actions item={data} isAdmin={isAdmin} onChange={reload} />
            {data.files.length > 0 && (
              <p class="file-info muted">{data.files.map((f) => fileSummary(f)).join(' / ')}</p>
            )}
          </div>
        </div>
        {data.kind === 'show' && <ShowSeasons show={data} />}
        {data.kind === 'season' && <EpisodeList episodes={data.children} />}
        {data.kind === 'episode' && data.show_id && <OtherEpisodes episode={data} showId={data.show_id} />}
      </div>
    </div>
  );
}

function Backdrop({ item }: { item: ItemDetail }) {
  const src = imageUrl(item.backdrop_path || item.still_path, 'w1280');
  if (!src) return <div class="backdrop backdrop-empty" />;
  return (
    <div class="backdrop">
      <img src={src} alt="" />
      <div class="backdrop-shade" />
    </div>
  );
}

function Poster({ item }: { item: ItemDetail }) {
  const src = item.kind === 'episode' ? imageUrl(item.still_path, 'w500') : imageUrl(item.poster_path, 'w500');
  const wide = item.kind === 'episode';
  return (
    <div class={`detail-poster ${wide ? 'wide-ratio wide' : 'poster-ratio'}`}>
      {src ? <img src={src} alt="" /> : <div class="card-placeholder"><span>{item.title}</span></div>}
    </div>
  );
}

function Heading({ item }: { item: ItemDetail }) {
  if (item.kind === 'episode' || item.kind === 'season') {
    return (
      <>
        {item.show_id ? (
          <a class="show-link focusable" href={link.item(item.show_id)} data-focus-key="show-link">
            {item.show_title}
          </a>
        ) : (
          <div class="show-link">{item.show_title}</div>
        )}
        <h1 class="detail-title">
          {item.kind === 'episode' && <span class="episode-code">{episodeCode(item)}</span>}
          {item.title}
        </h1>
      </>
    );
  }
  return <h1 class="detail-title">{item.title}</h1>;
}

function MetaLine({ item }: { item: ItemDetail }) {
  const parts: string[] = [];
  if (item.kind === 'episode' && item.release_date) parts.push(item.release_date);
  else if (item.year) parts.push(String(item.year));
  const runtime = formatRuntime(item.runtime_minutes);
  if (runtime) parts.push(runtime);
  if (item.rating) parts.push(`★ ${item.rating.toFixed(1)}`);
  if (item.genres.length) parts.push(item.genres.slice(0, 3).join(', '));
  if (item.episodes) parts.push(`${item.episodes.total} episodes`);
  if (!parts.length) return null;
  return <p class="meta-line">{parts.join('  ·  ')}</p>;
}

function Actions({ item, isAdmin, onChange }: { item: ItemDetail; isAdmin: boolean; onChange: () => void }) {
  const [matching, setMatching] = useState(false);
  const playable = item.kind === 'movie' || item.kind === 'episode';
  const target: Item | undefined = playable ? item : item.on_deck;
  const resume = target?.watch && !target.watch.watched && target.watch.position_secs > 0 ? target.watch.position_secs : 0;
  const watched = item.kind === 'show' || item.kind === 'season'
    ? !!item.episodes && item.episodes.total > 0 && item.episodes.watched >= item.episodes.total
    : !!item.watch?.watched;

  const toggleWatched = async () => {
    await api.setWatched(item.id, !watched).catch(() => undefined);
    onChange();
  };

  let playLabel = resume > 0 ? `Resume from ${formatDuration(resume)}` : 'Play';
  if (!playable && target) {
    const code = episodeCode(target);
    playLabel = resume > 0 ? `Resume ${code}` : `Play ${code}`;
  }

  return (
    <div class="actions" data-nav-group="actions">
      {target && (target.kind === 'movie' || target.kind === 'episode') && (
        <Button primary autofocus focusKey="play" icon={Icon.play} onClick={() => navigate(link.play(target.id, resume).slice(1))}>
          {playLabel}
        </Button>
      )}
      {target && resume > 0 && (
        <Button focusKey="restart" icon={Icon.restart} onClick={() => navigate(link.play(target.id, 0).slice(1))}>
          From the start
        </Button>
      )}
      <Button focusKey="watched" icon={Icon.check} onClick={toggleWatched}>
        {watched ? 'Mark unwatched' : 'Mark watched'}
      </Button>
      {isAdmin && (item.kind === 'movie' || item.kind === 'show') && (
        <Button focusKey="match" onClick={() => setMatching(true)}>
          {item.metadata_status === 'matched' || item.metadata_status === 'locked' ? 'Fix match' : 'Find match'}
        </Button>
      )}
      {matching && (
        <MatchDialog
          item={item}
          onClose={() => setMatching(false)}
          onMatched={() => {
            setMatching(false);
            // Metadata is fetched in the background.
            window.setTimeout(onChange, 1500);
          }}
        />
      )}
    </div>
  );
}

function MatchDialog({ item, onClose, onMatched }: { item: ItemDetail; onClose: () => void; onMatched: () => void }) {
  const [query, setQuery] = useState(item.title);
  const [results, setResults] = useState<MetadataCandidate[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const search = async (e?: Event) => {
    e?.preventDefault();
    setError(null);
    try {
      setResults(await api.metadataSearch(item.kind === 'show' ? 'show' : 'movie', query));
    } catch (err) {
      setError((err as Error).message);
    }
  };

  useEffect(() => {
    search();
  }, []);

  const choose = async (candidate: MetadataCandidate) => {
    try {
      await api.setMatch(item.id, candidate.tmdb_id);
      onMatched();
    } catch (err) {
      setError((err as Error).message);
    }
  };

  return (
    <Dialog title="Find the right match" onClose={onClose}>
      <form class="form form-inline" onSubmit={search}>
        <TextField label="Title" value={query} onInput={setQuery} />
        <Button type="submit">Search</Button>
      </form>
      {error && <p class="form-error">{error}</p>}
      <div class="match-results vscroll">
        {results === null && !error && <Spinner />}
        {results && results.length === 0 && <p class="muted">No results.</p>}
        {results?.map((candidate, index) => (
          <button
            key={candidate.tmdb_id}
            class="match-result focusable"
            data-autofocus={index === 0 ? '' : undefined}
            onClick={() => choose(candidate)}
          >
            <div class="match-poster poster-ratio">
              {candidate.poster_path && <img src={imageUrl(candidate.poster_path, 'w154') || ''} alt="" />}
            </div>
            <div class="match-text">
              <strong>
                {candidate.title} {candidate.year ? `(${candidate.year})` : ''}
              </strong>
              <span class="muted">{candidate.overview?.slice(0, 160)}</span>
            </div>
          </button>
        ))}
      </div>
      <div class="dialog-actions">
        <Button onClick={onClose}>Cancel</Button>
      </div>
    </Dialog>
  );
}

/** The season last shown on each show's page. */
const seasonMemory: Record<number, number> = {};

function ShowSeasons({ show }: { show: ItemDetail }) {
  const seasons = show.children;
  const initial =
    seasonMemory[show.id] ??
    (show.on_deck ? seasons.find((s) => s.season_number === show.on_deck?.season_number)?.id : undefined) ??
    seasons[0]?.id;
  return <Seasons seasons={seasons} initial={initial} onSelect={(id) => (seasonMemory[show.id] = id)} />;
}

/** An episode's page lists the show's episodes too, from its own season, to switch to another. */
function OtherEpisodes({ episode, showId }: { episode: ItemDetail; showId: number }) {
  const { data } = useAsync(() => api.children(showId), [showId]);
  if (!data) return null;
  // Specials go last, as on the show's page.
  const seasons = data.filter((s) => s.season_number !== 0).concat(data.filter((s) => s.season_number === 0));
  return (
    <section class="other-episodes">
      <h2 class="row-title">Episodes</h2>
      <Seasons seasons={seasons} initial={episode.parent_id ?? undefined} current={episode.id} />
    </section>
  );
}

function Seasons({
  seasons,
  initial,
  current,
  onSelect,
}: {
  seasons: Item[];
  initial: number | undefined;
  /** The episode whose page this is. */
  current?: number;
  onSelect?: (id: number) => void;
}) {
  const [selected, setSelected] = useState<number | undefined>(initial);
  const episodes = useAsync(() => (selected ? api.children(selected) : Promise.resolve([])), [selected]);

  if (!seasons.length) return null;
  const select = (id: number) => {
    onSelect?.(id);
    setSelected(id);
  };

  return (
    <div class="seasons">
      {seasons.length > 1 && (
        <div class="chips" data-nav-group="seasons">
          {seasons.map((season) => (
            <button
              key={season.id}
              class={`chip focusable${season.id === selected ? ' active' : ''}`}
              data-focus-key={`season-${season.id}`}
              data-nav-default={season.id === initial ? '' : undefined}
              onClick={() => select(season.id)}
              onFocus={() => select(season.id)}
            >
              {season.title}
            </button>
          ))}
        </div>
      )}
      {episodes.loading && !episodes.data ? (
        <Spinner />
      ) : (
        <EpisodeList episodes={episodes.data || []} current={current} />
      )}
    </div>
  );
}

function EpisodeList({ episodes, current }: { episodes: Item[]; current?: number }) {
  if (!episodes.length) return <p class="muted">No episodes.</p>;
  // From an episode's page, another episode takes its place, so Back still
  // goes where the first one was opened from.
  const switchTo = (event: MouseEvent, id: number) => {
    if (current === undefined || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    window.scrollTo(0, 0);
    if (id !== current) {
      navigate(link.item(id).slice(1), true);
      return;
    }
    // This episode: back up to its Play button.
    const play = document.querySelector<HTMLElement>('.actions .focusable');
    if (play) focusElement(play);
  };
  return (
    <div class="episodes" data-nav-group="episodes">
      {episodes.map((episode) => {
        const still = imageUrl(episode.still_path, 'w300');
        const fraction = progressFraction(episode);
        const isCurrent = episode.id === current;
        return (
          <a
            key={episode.id}
            class={`episode focusable${isCurrent ? ' current' : ''}`}
            href={link.item(episode.id)}
            data-focus-key={`episode-${episode.id}`}
            data-nav-default={isCurrent ? '' : undefined}
            aria-current={isCurrent ? 'page' : undefined}
            onClick={(event) => switchTo(event, episode.id)}
          >
            <div class="episode-still wide-ratio">
              {still ? <img src={still} alt="" loading="lazy" /> : <div class="card-placeholder" />}
              {episode.watch?.watched && <div class="badge badge-watched">{Icon.check}</div>}
              {fraction !== null && (
                <div class="card-progress">
                  <div class="card-progress-fill" style={{ width: `${Math.round(fraction * 100)}%` }} />
                </div>
              )}
            </div>
            <div class="episode-text">
              <div class="episode-title">
                <span class="episode-number">{episode.episode_number}.</span> {episode.title}
              </div>
              <div class="muted episode-meta">
                {[episode.release_date, formatRuntime(episode.runtime_minutes)].filter(Boolean).join('  ·  ')}
              </div>
              {episode.overview && <p class="episode-overview">{episode.overview}</p>}
            </div>
          </a>
        );
      })}
    </div>
  );
}

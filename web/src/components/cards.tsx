import type { ComponentChildren } from 'preact';

import { type Item, imageUrl } from '../api';
import { episodeCode, progressFraction, subtitleFor } from '../format';
import { link } from '../router';
import { Icon } from './ui';

function ProgressBar({ fraction }: { fraction: number | null }) {
  if (fraction === null) return null;
  return (
    <div class="card-progress">
      <div class="card-progress-fill" style={{ width: `${Math.round(fraction * 100)}%` }} />
    </div>
  );
}

function WatchedBadge({ item }: { item: Item }) {
  const done = item.watch?.watched || (item.episodes && item.episodes.total > 0 && item.episodes.watched >= item.episodes.total);
  if (done) {
    return <div class="badge badge-watched">{Icon.check}</div>;
  }
  if (item.episodes && item.kind === 'show') {
    const left = item.episodes.total - item.episodes.watched;
    if (left > 0 && item.episodes.watched > 0) return <div class="badge">{left}</div>;
  }
  return null;
}

/** Initials shown when an item has no artwork. */
function Placeholder({ title }: { title: string }) {
  return (
    <div class="card-placeholder">
      <span>{title}</span>
    </div>
  );
}

function Artwork({ src, title }: { src: string | null; title: string }) {
  if (!src) return <Placeholder title={title} />;
  return <img class="card-img" src={src} alt="" loading="lazy" decoding="async" />;
}

export function PosterCard({
  item,
  href,
  focusKey,
  autofocus,
}: {
  item: Item;
  href?: string;
  focusKey?: string;
  autofocus?: boolean;
}) {
  const poster = imageUrl(item.poster_path, 'w342');
  return (
    <a
      class="card card-poster focusable"
      href={href || link.item(item.id)}
      data-focus-key={focusKey || `item-${item.id}`}
      data-autofocus={autofocus ? '' : undefined}
      aria-label={item.title}
    >
      <div class="card-frame poster-ratio">
        <Artwork src={poster} title={item.title} />
        <WatchedBadge item={item} />
        <ProgressBar fraction={progressFraction(item)} />
      </div>
      <div class="card-title">{item.title}</div>
      <div class="card-subtitle">{subtitleFor(item) || '\u00a0'}</div>
    </a>
  );
}

/** Landscape card used for episodes and "continue watching". */
export function WideCard({
  item,
  href,
  focusKey,
  children,
}: {
  item: Item;
  href?: string;
  focusKey?: string;
  children?: ComponentChildren;
}) {
  const image = imageUrl(item.still_path || item.backdrop_path, 'w780');
  const isEpisode = item.kind === 'episode';
  const title = isEpisode ? item.show_title || item.title : item.title;
  const subtitle = isEpisode ? [episodeCode(item), item.title].filter(Boolean).join(' · ') : subtitleFor(item);
  return (
    <a
      class="card card-wide focusable"
      href={href || link.item(item.id)}
      data-focus-key={focusKey || `item-${item.id}`}
      aria-label={title}
    >
      <div class="card-frame wide-ratio">
        <Artwork src={image} title={title} />
        <WatchedBadge item={item} />
        <ProgressBar fraction={progressFraction(item)} />
      </div>
      <div class="card-title">{title}</div>
      <div class="card-subtitle">{subtitle || '\u00a0'}</div>
      {children}
    </a>
  );
}

/** A titled, horizontally scrolling row of cards. */
export function Row({ title, children, id }: { title: string; children: ComponentChildren; id: string }) {
  return (
    <section class="row">
      <h2 class="row-title">{title}</h2>
      <div class="hscroll" data-nav-group={id}>
        <div class="hscroll-inner">{children}</div>
      </div>
    </section>
  );
}

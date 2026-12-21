import type { ComponentChildren } from 'preact';

import type { Library, User } from '../api';
import { link } from '../router';
import { Icon } from './ui';

export function TopBar({ libraries, user, active }: { libraries: Library[]; user: User; active: string }) {
  const tab = (key: string, href: string, label: string, icon?: ComponentChildren) => (
    <a
      class={`topbar-link focusable${active === key ? ' active' : ''}`}
      href={href}
      data-focus-key={`top-${key}`}
      aria-label={label}
    >
      {icon ? <span class="topbar-icon">{icon}</span> : label}
    </a>
  );
  return (
    <header class="topbar" data-nav-fixed>
      <div class="brand" aria-label="Watchip">
        <span class="brand-mark">▶</span>
        <span class="brand-name">Watchip</span>
      </div>
      <nav class="topbar-nav">
        {tab('home', link.home(), 'Home')}
        {libraries.map((library) => tab(`library-${library.id}`, link.library(library.id), library.name))}
      </nav>
      <div class="topbar-right">
        {tab('search', link.search(), 'Search', Icon.search)}
        {tab('settings', link.settings(), user.is_admin ? 'Settings' : 'Account', Icon.settings)}
      </div>
    </header>
  );
}

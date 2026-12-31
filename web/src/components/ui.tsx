import type { ComponentChildren } from 'preact';
import { useEffect, useRef } from 'preact/hooks';

import { pushBackHandler, restoreFocus } from '../nav';

export function Spinner({ label }: { label?: string }) {
  return (
    <div class="spinner-wrap" role="status">
      <div class="spinner" />
      {label && <div class="spinner-label">{label}</div>}
    </div>
  );
}

export function ErrorMessage({ message, onRetry }: { message: string; onRetry?: () => void }) {
  return (
    <div class="error-box">
      <p>{message}</p>
      {onRetry && (
        <button class="btn focusable" data-autofocus onClick={onRetry}>
          Try again
        </button>
      )}
    </div>
  );
}

interface ButtonProps {
  children: ComponentChildren;
  onClick?: () => void;
  primary?: boolean;
  danger?: boolean;
  autofocus?: boolean;
  disabled?: boolean;
  type?: 'button' | 'submit';
  focusKey?: string;
  icon?: ComponentChildren;
  title?: string;
}

export function Button(props: ButtonProps) {
  const classes = ['btn', 'focusable'];
  if (props.primary) classes.push('btn-primary');
  if (props.danger) classes.push('btn-danger');
  return (
    <button
      type={props.type || 'button'}
      class={classes.join(' ')}
      onClick={props.onClick}
      disabled={props.disabled}
      data-autofocus={props.autofocus ? '' : undefined}
      data-focus-key={props.focusKey}
      title={props.title}
    >
      {props.icon && <span class="btn-icon">{props.icon}</span>}
      <span>{props.children}</span>
    </button>
  );
}

/** A modal that captures arrow-key navigation and closes on Back. */
export function Dialog({
  title,
  children,
  onClose,
  clear,
}: {
  title: string;
  children: ComponentChildren;
  onClose: () => void;
  /** At the top, without darkening what's behind: for changes the user
      watches take effect, such as subtitle timing. */
  clear?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const remove = pushBackHandler(() => {
      onClose();
      return true;
    });
    window.requestAnimationFrame(() => restoreFocus('dialog'));
    return () => {
      remove();
      if (previous && document.body.contains(previous)) previous.focus();
    };
  }, []);
  return (
    <div class={`dialog-backdrop${clear ? ' dialog-backdrop-clear' : ''}`} data-nav-scope>
      <div class="dialog" ref={ref} role="dialog" aria-label={title}>
        <h2 class="dialog-title">{title}</h2>
        {children}
      </div>
    </div>
  );
}

export function TextField(props: {
  label: string;
  value: string;
  onInput: (value: string) => void;
  type?: 'text' | 'password' | 'url' | 'search' | 'email';
  autofocus?: boolean;
  placeholder?: string;
  autocomplete?: string;
}) {
  return (
    <label class="field">
      <span class="field-label">{props.label}</span>
      <input
        class="input focusable"
        type={(props.type || 'text') as 'text'}
        value={props.value}
        placeholder={props.placeholder}
        autocomplete={props.autocomplete}
        autocapitalize="off"
        spellcheck={false}
        data-autofocus={props.autofocus ? '' : undefined}
        onInput={(e) => props.onInput((e.target as HTMLInputElement).value)}
      />
    </label>
  );
}

export const Icon = {
  skip: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M5 6v12l8.5-6zM13.5 6v12l8.5-6z" fill="currentColor" />
    </svg>
  ),
  play: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M8 5v14l11-7z" fill="currentColor" />
    </svg>
  ),
  pause: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M6 5h4v14H6zM14 5h4v14h-4z" fill="currentColor" />
    </svg>
  ),
  toStart: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M6 6h2v12H6zM18 6v12l-9-6z" fill="currentColor" />
    </svg>
  ),
  toEnd: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M16 6h2v12h-2zM6 6v12l9-6z" fill="currentColor" />
    </svg>
  ),
  back10: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M12 5V2L7 6l5 4V7a6 6 0 1 1-6 6H4a8 8 0 1 0 8-8z" fill="currentColor" />
      <text x="12" y="15.6" class="icon-seconds">10</text>
    </svg>
  ),
  fwd10: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M12 5V2l5 4-5 4V7a6 6 0 1 0 6 6h2a8 8 0 1 1-8-8z" fill="currentColor" />
      <text x="12" y="15.6" class="icon-seconds">10</text>
    </svg>
  ),
  arrowBack: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M20 11H7.8l5.6-5.6L12 4l-8 8 8 8 1.4-1.4L7.8 13H20z" fill="currentColor" />
    </svg>
  ),
  restart: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M12 5V2L7 6l5 4V7a6 6 0 1 1-6 6H4a8 8 0 1 0 8-8z" fill="currentColor" />
    </svg>
  ),
  check: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M9 16.2L4.8 12l-1.4 1.4L9 19 21 7l-1.4-1.4z" fill="currentColor" />
    </svg>
  ),
  search: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M15.5 14h-.8l-.3-.3A6.5 6.5 0 1 0 14 15.5l.3.3v.8l5 5 1.5-1.5-5-5zm-6 0A4.5 4.5 0 1 1 14 9.5 4.5 4.5 0 0 1 9.5 14z"
        fill="currentColor"
      />
    </svg>
  ),
  settings: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M19.4 13a7.5 7.5 0 0 0 0-2l2.1-1.6-2-3.5-2.5 1a7.3 7.3 0 0 0-1.7-1L15 3h-4l-.4 2.9a7.3 7.3 0 0 0-1.7 1l-2.5-1-2 3.5L6.6 11a7.5 7.5 0 0 0 0 2l-2.1 1.6 2 3.5 2.5-1a7.3 7.3 0 0 0 1.7 1L11 21h4l.4-2.9a7.3 7.3 0 0 0 1.7-1l2.5 1 2-3.5zM13 15.5a3.5 3.5 0 1 1 0-7 3.5 3.5 0 0 1 0 7z"
        fill="currentColor"
      />
    </svg>
  ),
  audio: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M3 10v4h4l5 5V5L7 10zm13.5 2A4.5 4.5 0 0 0 14 8v8a4.5 4.5 0 0 0 2.5-4z" fill="currentColor" />
    </svg>
  ),
  cast: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M21 3H3a2 2 0 0 0-2 2v3h2V5h18v14h-7v2h7a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2zM1 18v3h3a3 3 0 0 0-3-3zm0-4v2a5 5 0 0 1 5 5h2a7 7 0 0 0-7-7zm0-4v2a9 9 0 0 1 9 9h2A11 11 0 0 0 1 10z"
        fill="currentColor"
      />
    </svg>
  ),
  subtitles: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M20 4H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2zM4 12h4v2H4zm10 6H4v-2h10zm6 0h-4v-2h4zm0-4H10v-2h10z"
        fill="currentColor"
      />
    </svg>
  ),
  // Four corners pointing out, and in to leave.
  fullscreen: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M4 4h6v2H6v4H4zM14 4h6v6h-2V6h-4zM4 14h2v4h4v2H4zM18 14h2v6h-6v-2h4z" fill="currentColor" />
    </svg>
  ),
  fullscreenExit: (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M8 4h2v6H4V8h4zM14 4h2v4h4v2h-6zM4 14h6v6H8v-4H4zM14 14h6v2h-4v4h-2z" fill="currentColor" />
    </svg>
  ),
};

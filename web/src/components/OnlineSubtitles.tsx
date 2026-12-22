// Searching for subtitles online from the player, with the remote.

import { useState } from 'preact/hooks';

import { type SubtitleCandidate, type SubtitleDownload, api } from '../api';
import { SUBTITLE_LANGUAGES, languageName } from '../format';
import { useAsync } from '../hooks';
import { Dialog, Spinner } from './ui';

const PROVIDER_NAMES: Record<string, string> = {
  opensubtitles: 'OpenSubtitles',
  subdl: 'SubDL',
};

function details(candidate: SubtitleCandidate): string {
  return [
    candidate.hash_match ? 'Made for this file' : null,
    candidate.hearing_impaired ? 'SDH' : null,
    candidate.forced ? 'Foreign parts only' : null,
    candidate.machine_translated ? 'Machine translated' : null,
    candidate.downloads ? `${candidate.downloads.toLocaleString()} downloads` : null,
    PROVIDER_NAMES[candidate.provider] || candidate.provider,
  ]
    .filter(Boolean)
    .join(' · ');
}

export function OnlineSubtitlesDialog({
  itemId,
  fileId,
  sessionId,
  onDownloaded,
  onClose,
}: {
  itemId: number;
  fileId?: number;
  sessionId?: string;
  onDownloaded: (result: SubtitleDownload) => void;
  onClose: () => void;
}) {
  const [language, setLanguage] = useState<string | null>(null);
  const [allLanguages, setAllLanguages] = useState(false);
  const [busy, setBusy] = useState(false);
  const [downloadError, setDownloadError] = useState<string | null>(null);
  const search = useAsync(() => api.searchSubtitles(itemId, language, fileId), [language]);
  const data = search.data;
  const current = language || (data && data.language);

  const suggested = data ? data.languages : [];
  const shown = allLanguages ? SUBTITLE_LANGUAGES : suggested.concat(current && suggested.indexOf(current) === -1 ? [current] : []);

  const download = async (candidate: SubtitleCandidate) => {
    setBusy(true);
    setDownloadError(null);
    try {
      const result = await api.downloadSubtitle(itemId, { candidate, file_id: fileId, session_id: sessionId });
      onDownloaded(result);
    } catch (err) {
      setDownloadError((err as Error).message);
      setBusy(false);
    }
  };

  const pick = (code: string) => {
    setAllLanguages(false);
    setDownloadError(null);
    setLanguage(code);
  };

  return (
    <Dialog title="Find subtitles online" onClose={onClose}>
      <div class="chips online-languages" data-nav-group="subtitle-languages">
        {shown.map((code) => (
          <button
            type="button"
            key={code}
            class={`chip focusable${code === current ? ' active' : ''}`}
            data-autofocus={code === current ? '' : undefined}
            onClick={() => pick(code)}
          >
            {languageName(code)}
          </button>
        ))}
        {!allLanguages && (
          <button type="button" class="chip focusable" onClick={() => setAllLanguages(true)}>
            More languages
          </button>
        )}
      </div>
      {search.error && <p class="form-error">{search.error}</p>}
      {downloadError && <p class="form-error">{downloadError}</p>}
      {data && data.errors.map((message) => <p key={message} class="muted">{message}</p>)}
      {(search.loading || busy) && <Spinner label={busy ? 'Downloading…' : 'Searching…'} />}
      {data && !search.loading && !busy && (
        <div class="option-list vscroll online-results">
          {data.results.map((candidate) => (
            <button
              key={`${candidate.provider}:${candidate.id}`}
              class="option focusable online-result"
              onClick={() => download(candidate)}
            >
              <span class="online-release">{candidate.release || 'Untitled'}</span>
              <span class="online-details">{details(candidate)}</span>
            </button>
          ))}
          {data.results.length === 0 && !search.error && (
            <p class="muted">No {languageName(current)} subtitles found.</p>
          )}
        </div>
      )}
      {data && data.providers.some((p) => p.key === 'opensubtitles') && (
        <p class="muted attribution">
          Subtitles provided by{' '}
          <a href="https://opensubtitles.com" target="_blank" rel="noopener noreferrer">
            OpenSubtitles.com
          </a>
        </p>
      )}
    </Dialog>
  );
}

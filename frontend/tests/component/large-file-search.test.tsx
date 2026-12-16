/** Live filename search preserves its act and continuation without a complete file index. */
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi, type Mock } from 'vitest';
import type * as Workspace from '@/api/workspace';
import { NO_SEARCH, SearchBox, SearchResults } from '@/features/files/SearchInFiles';
import { show } from './support';
import ArchiveViewer from '@/features/files/viewers/Archive';
import type { FileHead } from '@/features/files/content';
import { ApiError } from '@/api/client';
import { currentLocale, i18n, setLocale } from '@/i18n';

const calls = vi.hoisted(() => ({ names: vi.fn<typeof Workspace.searchNames>(), content: vi.fn<typeof Workspace.searchContent>(), archive: vi.fn<typeof Workspace.archivePage>(), entry: vi.fn<typeof Workspace.readArchiveEntry>() }));
vi.mock('@/api/workspace', async (original) => ({ ...await original<typeof Workspace>(), searchNames: calls.names, searchContent: calls.content, archivePage: calls.archive, readArchiveEntry: calls.entry }));
vi.mock('@/ui/CodeView', async (original) => ({ ...await original<object>(), CodeView: ({ text }: { text: string }) => <pre>{text}</pre> }));
beforeEach(() => { calls.entry.mockReset(); calls.names.mockReset(); calls.content.mockReset(); calls.archive.mockReset(); });
afterEach(cleanup);

it('keeps the Names choice available without requiring a complete index', () => {
  show(<SearchBox state={NO_SEARCH} onChange={vi.fn()} directory="" />);
  expect(screen.getByRole('radio', { name: 'Names' })).not.toBeDisabled();
});

const source = { source: 'live' as const, as_of: '2026-11-14T00:00:00Z', observed_from: '2026-11-14T00:00:00Z' };
const door = { environmentId: 'environment', threadId: null };
const needle = { name: 'needle', path: 'deep/needle', type: 'dir' as const, size: 0, mtime: source.as_of, mode: 0o755, link_target: null, cached: false };
const showNames = () => show(<SearchResults door={door} state={{ ...NO_SEARCH, text: 'needle' }} directory="" onOpenPath={vi.fn()} onOpenFolder={vi.fn()} />);

it('goes on by itself when a live slice found no matching name, listing what is found when it arrives', async () => {
  calls.names.mockResolvedValueOnce({ ...source, entries: [], next_cursor: 'next', searched: 12300 });
  calls.names.mockResolvedValueOnce({ ...source, entries: [needle], next_cursor: null, searched: 60000 });
  showNames();
  await waitFor(() => expect(screen.getByRole('button', { name: 'deep/needle' })).toBeInTheDocument());
  expect(calls.names.mock.calls[1]?.[3]).toBe('next');
  expect(screen.queryByRole('button', { name: 'Continue search' })).toBeNull();
  expect(screen.getByRole('status')).toHaveTextContent('Live search; 60,000 entries checked.');
});

it('says how far a traversal is and says Nothing found only when the traversal has ended', async () => {
  let release: (page: Awaited<ReturnType<typeof Workspace.searchNames>>) => void = () => undefined;
  calls.names.mockResolvedValueOnce({ ...source, entries: [], next_cursor: 'next', searched: 12300 });
  calls.names.mockReturnValueOnce(new Promise((resolve) => { release = resolve; }));
  showNames();
  expect(await screen.findByText('12,300 entries looked through…')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Stop' })).toBeInTheDocument();
  expect(screen.queryByText('Nothing found.')).toBeNull();
  release({ ...source, entries: [], next_cursor: null, searched: 60000 });
  expect(await screen.findByText('Nothing found.')).toBeInTheDocument();
});

it.each(['names', 'content'] as const)('stops the %s traversal on Stop and goes on again from Continue search', async (mode) => {
  const page = { ...source, entries: [], matches: [], truncated: true, searched: 500 };
  const search = (mode === 'names' ? calls.names : calls.content) as unknown as Mock<(...args: unknown[]) => Promise<unknown>>;
  search.mockResolvedValueOnce({ ...page, next_cursor: 'next' });
  let aborted = false;
  search.mockImplementationOnce((...rest: unknown[]) => new Promise<never>((_resolve, reject) => {
    const signal = rest.find((one): one is AbortSignal => one instanceof AbortSignal);
    signal?.addEventListener('abort', () => { aborted = true; reject(new DOMException('aborted', 'AbortError')); });
  }));
  show(<SearchResults door={door} state={{ ...NO_SEARCH, text: 'needle', mode }} directory="" onOpenPath={vi.fn()} onOpenFolder={vi.fn()} />);
  await userEvent.click(await screen.findByRole('button', { name: 'Stop' }));
  const again = await screen.findByRole('button', { name: 'Continue search' });
  expect(aborted).toBe(true);
  expect(screen.getByRole('status')).toHaveTextContent('Search can continue.');
  search.mockResolvedValueOnce({ ...page, entries: mode === 'names' ? [needle] : [], matches: mode === 'content' ? [{ path: 'a.txt', line: 1, text: 'needle', ranges: [[0, 6]] }] : [], next_cursor: null, truncated: false });
  await userEvent.click(again);
  await waitFor(() => expect(screen.getByTestId('search-results')).toHaveTextContent(mode === 'names' ? 'deep/needle' : 'needle'));
  expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
});

it('keeps earlier archive entries visible while continuing the same listing', async () => {
  const head: FileHead = { stat: { path: 'packed.zip', name: 'packed.zip', type: 'file', size: 200, mtime: '2026-11-14T00:00:00Z', mode: 0o644, cached: false, link_target: null, hash: null, media_type: 'application/zip', is_text: false }, brought: { state: 'ready', hash: 'a'.repeat(64), size: 200 } };
  const about = { format: 'zip' as const, compression: null, encrypted: false };
  calls.archive.mockResolvedValueOnce({ ...about, entries: [{ path: 'first.txt', kind: 'file', size: null, modified_at: null }], truncated: true, next_cursor: 'archive-next' });
  calls.archive.mockResolvedValueOnce({ ...about, entries: [{ path: 'last.txt', kind: 'file', size: null, modified_at: null }], truncated: false, next_cursor: null });
  show(<ArchiveViewer door={{ environmentId: 'environment', threadId: null }} path="packed.zip" head={head} line={null} tabId="archive" whyReadOnly={null} thread={null} openAs={vi.fn()} />);
  expect(await screen.findByRole('button', { name: 'first.txt' })).toBeInTheDocument();
  await userEvent.click(screen.getByRole('button', { name: 'Continue listing' }));
  expect(await screen.findByRole('button', { name: 'last.txt' })).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'first.txt' })).toBeInTheDocument();
  expect(calls.archive.mock.calls[1]?.[3]).toMatchObject({ cursor: 'archive-next' });
});

for (const locale of ['en', 'zh-CN'] as const) for (const expired of [false, true]) {
  it.each(['names', 'content'] as const)(`retains %s rows after a failed continuation in ${locale}, expired=${expired}`, async (mode) => {
    const previous = currentLocale(); await setLocale(locale);
    try {
      const source = { source: 'live' as const, as_of: '2026-11-14T00:00:00Z', observed_from: '2026-11-14T00:00:00Z', searched: 1 };
      const failure = new ApiError({ type: 'orch:error:' + (expired ? 'conflict.stale_revision' : 'environment.unavailable'),
        code: expired ? 'conflict.stale_revision' : 'environment.unavailable', title: '', detail: '', status: expired ? 409 : 503, request_id: '' }, null);
      const hit = { ...source, matches: [{ path: 'first.txt', line: 1, text: 'needle retained', ranges: [[0, 6] as [number, number]] }], truncated: true, next_cursor: 'search-next' };
      if (mode === 'names') calls.names.mockResolvedValueOnce({ ...source, entries: [{ name: 'needle', path: 'deep/needle', type: 'dir', size: 0, mtime: source.as_of, mode: 0o755, link_target: null, cached: false }], next_cursor: 'search-next' }).mockRejectedValueOnce(failure);
      else calls.content.mockResolvedValueOnce(hit).mockRejectedValueOnce(failure);
      show(<SearchResults door={{ environmentId: 'environment', threadId: null }} state={{ ...NO_SEARCH, text: 'needle', mode }} directory="" onOpenPath={vi.fn()} onOpenFolder={vi.fn()} />);
      expect(await screen.findByRole('button', { name: i18n.t(expired ? 'files.search.restart' : 'files.search.retry') })).toBeVisible();
      expect(screen.getByTestId('search-results')).toHaveTextContent(mode === 'names' ? 'deep/needle' : 'needle retained');
    } finally { cleanup(); await setLocale(previous); }
  });
  it(`retains archive rows and selection after a failed continuation in ${locale}, expired=${expired}`, async () => {
    const previous = currentLocale(); await setLocale(locale);
    try {
      const failure = new ApiError({ type: 'orch:error:' + (expired ? 'conflict.stale_revision' : 'environment.unavailable'),
        code: expired ? 'conflict.stale_revision' : 'environment.unavailable', title: '', detail: '', status: expired ? 409 : 503, request_id: '' }, null);
      calls.archive.mockResolvedValueOnce({ format: 'zip', compression: null, encrypted: false,
        entries: [{ path: 'first.txt', kind: 'file', size: null, modified_at: null }], truncated: true, next_cursor: 'archive-next' }).mockRejectedValueOnce(failure);
      calls.entry.mockResolvedValue(new TextEncoder().encode('selected content'));
      const head: FileHead = { stat: { path: 'packed.zip', name: 'packed.zip', type: 'file', size: 200, mtime: '2026-11-14T00:00:00Z', mode: 0o644, cached: false, link_target: null, hash: null, media_type: 'application/zip', is_text: false }, brought: { state: 'ready', hash: 'a'.repeat(64), size: 200 } };
      show(<ArchiveViewer door={{ environmentId: 'environment', threadId: null }} path="packed.zip" head={head} line={null} tabId="archive" whyReadOnly={null} thread={null} openAs={vi.fn()} />);
      await userEvent.click(await screen.findByRole('button', { name: 'first.txt' }));
      await userEvent.click(screen.getByRole('button', { name: i18n.t('files.archive.more') }));
      expect(await screen.findByRole('button', { name: i18n.t(expired ? 'files.archive.restart' : 'files.archive.retry') })).toBeVisible();
      expect(screen.getByRole('treeitem')).toHaveAttribute('aria-selected', 'true');
      expect(screen.getByRole('button', { name: 'first.txt' })).toBeVisible();
      expect(screen.getByTestId('archive-entry')).toHaveTextContent('selected content');
    } finally { cleanup(); await setLocale(previous); }
  });
}

/** A topic repository is one optional choice, a plain directory says nothing of Git, and a machine refusing writes explains its policy while the first input stays held. */
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { workspaceDenial } from '@/features/files/door';
import { waitingWords } from '@/features/timeline/waiting';
import { SourcePreparation } from '@/features/source/Preparation';
import { RepositoryChoice } from '@/features/source/RepositoryChoice';
import type { Job, Thread } from '@/generated/api-types';
import { currentLocale, i18n, setLocale } from '@/i18n';
import { show } from './support';

vi.mock('@/api/source', async (original) => ({ ...await original<object>(), prepareSource: vi.fn() }));
afterEach(() => vi.unstubAllGlobals());

it('offers the topic repository as one compact optional choice with a working opt-out', async () => {
  const onChange = vi.fn();
  function Form() {
    const [checked, setChecked] = useState(true);
    return <RepositoryChoice source={{ repository_url: 'https://example.test/team/repo.git', branch: null, secret_name: null, from: null }} checked={checked} onChange={(next) => { setChecked(next); onChange(next); }} />;
  }
  const { container } = show(<Form />);
  const choice = screen.getByRole('checkbox', { name: "Clone the topic's repository into a new directory" });
  expect(choice).toBeChecked();
  expect(screen.getByText('https://example.test/team/repo.git')).toBeVisible();
  // The label says what it does; no paragraph of guidance stands beside it. A machine's refusal is said on the thread.
  expect(container.querySelector('[data-choice-descriptions]')).toBeNull();
  expect(choice).not.toHaveAttribute('aria-describedby');
  expect(container).not.toHaveTextContent(/machine policy|remote writes/);
  await userEvent.click(choice);
  expect(choice).not.toBeChecked();
  expect(onChange).toHaveBeenLastCalledWith(false);
  await userEvent.click(choice);
  expect(choice).toBeChecked();
  expect(onChange).toHaveBeenLastCalledWith(true);
});

it('offers nothing when the topic names no repository', () => {
  const { container } = show(<RepositoryChoice source={{ repository_url: null, branch: null, secret_name: null, from: null }} checked onChange={vi.fn()} />);
  expect(screen.queryByRole('checkbox')).toBeNull();
  expect(container).not.toHaveTextContent(/Git|repository/i);
});

it('names the write policy and recovery without exposing the protocol reason', () => {
  const thread = {
    id: 'source-policy', directory:'web', environment: { id: 'environment-policy', name: 'Workspace' }, environment_permissions: ['environment.manage'],
    source: { kind: 'repository', directory: 'web', repository_url: 'https://example.test/team/repo.git', branch: 'main',
      head: null, state: 'failed', job: null, reason: 'workspace.remote_write_disabled' },
  } as unknown as Thread;
  const { container } = show(<SourcePreparation thread={thread} />);
  expect(screen.getByText(/managers can enable remote writes in the environment and machine policy/)).toBeVisible();
  expect(screen.getByText('The first message waits until the source is ready.')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Prepare again' })).toBeEnabled();
  expect(container).not.toHaveTextContent('workspace.remote_write_disabled');
});

it('says a refused preparation lacked the permission to manage, naming whom to ask, and not the machine’s write policy', () => {
  const thread = {
    id: 'source-denied', directory: '', environment: { id: 'environment-denied', name: 'Lab workspace', owner: { id: 'u1', display_name: 'Ada Lovelace' } }, environment_permissions: ['environment.use'],
    source: { kind: 'directory', directory: '', repository_url: null, branch: null, head: null, state: 'failed', job: null, reason: 'access.denied' },
  } as unknown as Thread;
  const { container } = show(<SourcePreparation thread={thread} />);
  expect(screen.getByText(/You can’t manage Lab workspace\. Ask Ada Lovelace, who owns it\./)).toBeVisible();
  expect(container).not.toHaveTextContent(/does not allow changing files|remote writes|machine policy/);
  // The instruction file's editor is not what failed: it does not stand in the card.
  expect(screen.queryByText('AGENTS.md')).toBeNull();
  expect(container).not.toHaveTextContent('access.denied');
});

it('shows no box for a source that has yet to begin, and shows a running preparation without any word of Git for a plain directory', () => {
  const source = { kind: 'directory', directory: 'notes', repository_url: null, branch: null, head: null, state: 'pending', job: null, reason: null };
  const thread = (state: string) => ({
    id: 'source-plain', state: 'starting', blocked: null, environment: { id: 'environment-plain', name: 'Workspace' }, environment_permissions: ['environment.manage'],
    source: { ...source, state },
  }) as unknown as Thread;
  const waiting = show(<SourcePreparation thread={thread('pending')} />);
  expect(waiting.container.querySelector('[data-source-state]')).toBeNull();
  waiting.unmount();
  const { container } = show(<SourcePreparation thread={thread('preparing')} />);
  expect(container.querySelector('[data-source-state="preparing"]')).toBeInTheDocument();
  expect(screen.getByText('Using existing files in notes.')).toBeVisible();
  expect(container).not.toHaveTextContent(/Git|repository/i);
});

it.each(['en', 'zh-CN'] as const)('opens the source job on demand and shows its actual failure in %s', async (locale) => {
  const previous = currentLocale();
  await setLocale(locale);
  try {
    const job: Job = {
      id: 'preparation-job', kind: 'workspace_prepare', node_id: 'source-failure', environment_id: 'workspace', provider_id: null,
      batch_id: null, created_by: null, created_at: '2026-11-01T10:00:00Z', started_at: '2026-11-01T10:00:00Z', finished_at: '2026-11-01T10:05:00Z',
      state: 'failed', result: null, log: null,
      error: { code: 'not_found', phase: 'apply', message: 'Git could not find the release branch in the source repository.', undone: true },
      progress: { phase: 'apply', percent: 28, message: null, phases: [], bytes_done: 0, bytes_total: null,
        files_done: 0, files_total: null, rate_bps: null, eta_seconds: null },
    };
    const fetch = vi.fn<(input: RequestInfo | URL, init?: RequestInit) => Promise<Response>>().mockImplementation((input, init) => {
      const request = input instanceof Request ? input : new Request(input, init);
      if (request.method !== 'GET' || new URL(request.url).pathname !== '/api/v1/jobs/preparation-job') throw new Error(`Unexpected preparation read: ${request.url}`);
      return Promise.resolve(Response.json(job));
    });
    vi.stubGlobal('fetch', fetch);
    const thread = {
      id: 'source-failure', directory:'web', state: 'idle', environment: { id: 'workspace', name: 'Workspace' }, environment_permissions: [],
      source: { kind: 'repository', directory: 'web', repository_url: 'https://example.test/team/repo.git', branch: 'release',
        head: null, state: 'failed', reason: 'not_found', job: { id: job.id, kind: job.kind, phase: 'apply', percent: 28, state: 'failed' } },
    } as unknown as Thread;
    show(<SourcePreparation thread={thread} />);
    expect(fetch).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: i18n.t('source.prepare.details') }));
    const dialog = await screen.findByRole('dialog', { name: i18n.t('source.prepare.detailsTitle') });
    expect(await within(dialog).findByText(job.error!.message)).toBeVisible();
    // The step it stopped at, and why, in one line.
    expect(within(dialog).getByText(i18n.t('source.step.line', { step: i18n.t('source.step.apply'), why: i18n.t('source.prepare.reasons.notFound') }))).toBeVisible();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('button', { name: i18n.t('source.prepare.again') })).not.toBeInTheDocument();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  } finally {
    await setLocale(previous);
  }
});

it.each(['en', 'zh-CN'] as const)('says the step a preparation stopped at and why to a reader who may not read its job, in %s', async (locale) => {
  // A reader who may not prepare the source reads only the job's progress: no error, no steps, no times. The dialog
  // still says where it stopped and why, from what the thread's own source says, as its line above the conversation does.
  const previous = currentLocale();
  await setLocale(locale);
  try {
    const job: Job = {
      id: 'refused-job', kind: 'workspace_prepare', node_id: null, environment_id: 'lab', provider_id: null,
      batch_id: null, created_by: null, created_at: '2026-11-27T04:07:04Z', started_at: null, finished_at: null,
      state: 'failed', result: null, log: null, error: null,
      progress: { phase: 'validate', percent: 0, message: null, phases: [], bytes_done: 0, bytes_total: null,
        files_done: 0, files_total: null, rate_bps: null, eta_seconds: null },
    };
    vi.stubGlobal('fetch', vi.fn<(input: RequestInfo | URL, init?: RequestInit) => Promise<Response>>().mockImplementation(() => Promise.resolve(Response.json(job))));
    const environment = { id: 'lab', name: 'Lab workspace', owner: { display_name: 'Ada' } };
    const thread = {
      id: 'refused-source', directory: '', state: 'blocked', blocked: { reason: 'source_failed' }, environment, environment_permissions: [],
      source: { kind: 'directory', directory: '', repository_url: null, branch: null, head: null, state: 'failed', reason: 'access.denied',
        job: { id: job.id, kind: job.kind, phase: 'validate', percent: 0, state: 'running' } },
    } as unknown as Thread;
    show(<SourcePreparation thread={thread} />);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('source.prepare.details') }));
    const dialog = await screen.findByRole('dialog', { name: i18n.t('source.prepare.detailsTitle') });
    const why = workspaceDenial(i18n.t, 'environment.manage', environment as unknown as NonNullable<Thread['environment']>);
    expect(await within(dialog).findByText(i18n.t('source.step.line', { step: i18n.t('source.step.validate'), why }))).toBeVisible();
    // Nothing is said of a length it does not know.
    expect(dialog.querySelector('[data-job-elapsed]')).toBeNull();
  } finally {
    await setLocale(previous);
  }
});

it.each(['en', 'zh-CN'] as const)('offers whoever may not prepare a failed source again only to ask its owner, by name, in %s', async (locale) => {
  const previous = currentLocale();
  await setLocale(locale);
  try {
    const environment = { id: 'lab', name: 'Lab workspace', owner: { display_name: 'Ada' } };
    for (const reason of ['access.denied', 'offline_peer', 'timeout', 'workspace.source_failed']) {
      const thread = {
        id: `refused-${reason}`, directory: '', state: 'blocked', blocked: { reason: 'source_failed' }, environment, environment_permissions: [],
        source: { kind: 'directory', directory: '', repository_url: null, branch: null, head: null, state: 'failed', reason, job: null },
      } as unknown as Thread;
      const view = show(<SourcePreparation thread={thread} />);
      const box = view.container.querySelector('[data-source-state="failed"]');
      expect(box).not.toBeNull();
      expect(box).toHaveTextContent(i18n.t('source.prepare.failedKept'));
      expect(box).toHaveTextContent(workspaceDenial(i18n.t, 'environment.manage', environment as unknown as NonNullable<Thread['environment']>));
      expect(box).not.toHaveTextContent(locale === 'en' ? /prepare again/iu : /重新准备/u);
      expect(screen.queryByRole('button', { name: i18n.t('source.prepare.again') })).not.toBeInTheDocument();
      view.unmount();
    }
  } finally {
    await setLocale(previous);
  }
});

it('names the stalled remote and measured idle allowance beside Retry', () => {
  const thread = {
    id: 'silent-source', directory: 'checkout', state: 'blocked', blocked: { reason: 'source_failed' },
    environment: { id: 'environment', name: 'Workspace' }, environment_permissions: ['environment.manage'],
    source: { kind: 'repository', directory: 'checkout', repository_url: 'https://origin.example/team/repo.git',
      branch: null, head: null, state: 'failed', reason: 'clone_stalled', job: { id: 'attempt', state: 'failed',
        percent: 5, phase: 'apply', clone: { bytes: 80, objects: 2, idle_seconds: 17 } } },
  } as unknown as Thread;
  show(<SourcePreparation thread={thread} />);
  expect(screen.getByText(/origin\.example.*17 seconds/)).toBeVisible();
  expect(screen.getByRole('button', { name: 'Retry' })).toBeEnabled();
});

it('shows the bytes and objects received before the thread has a turn', () => {
  const thread = { state: 'starting', starting_step: 'source', starting_work: null, lock: null,
    source: { state: 'preparing', job: { clone: { bytes: 1536, objects: 3, idle_seconds: 30 } } } } as unknown as Thread;
  expect(waitingWords(thread, i18n.getFixedT('en'))).toBe('Cloning the repository · 1.5 KiB received · 3 objects');
});

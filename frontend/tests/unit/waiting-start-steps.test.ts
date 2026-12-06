/** A start that waits says what it waits for and what holds it up, tells when the step began, and a source that could not be prepared says why and what to do. */
import { expect, it } from 'vitest';
import type { Thread } from '@/generated/api-types';
import { blockedDetail, waitingSince, waitingWords } from '@/features/timeline/waiting';
import { i18n, setLocale } from '@/i18n';
import { failedStart } from '../component/failed-start-fixtures';
import { display } from '../doubles/thread-display';
import { threadStateLabel } from '@/ui/ThreadState';

const t = i18n.t.bind(i18n);

function starting(change: Partial<Thread>): Thread {
  return { ...failedStart().thread, state: 'starting', blocked: null, lock: null, starting_step: 'source', starting_since: null, starting_work: null, ...change };
}

it('names the recording of the files as its own step', () => {
  const thread = starting({ starting_step: 'recording' });
  expect(waitingWords(thread, t)).toBe(t('thread.starting.recording'));
  expect(waitingWords(thread, t)).not.toBe(t('thread.starting.files'));
});

it('says which command a step waits for once the server names it, and when the step began', () => {
  const thread = starting({ starting_work: { command: 'git.prepare', behind: null }, starting_since: '2026-11-14T10:00:00.000Z' });
  expect(waitingWords(thread, t)).toBe(t('thread.starting.work.gitPrepare'));
  expect(waitingSince(thread)).toBe('2026-11-14T10:00:00.000Z');
});

it('says what holds a command up when other work stands in the line of its environment', () => {
  const thread = starting({ starting_work: { command: 'fs.mkdir', behind: 'fs.record' } });
  expect(waitingWords(thread, t)).toBe(t('thread.starting.behind', { what: t('thread.starting.work.fsMkdir'), other: t('thread.starting.other.fsRecord') }));
  const unknown = starting({ starting_work: { command: 'fs.mkdir', behind: 'future.kind' } });
  expect(waitingWords(unknown, t)).toContain(t('thread.starting.other.work'));
});

it.each(['en', 'zh-CN'] as const)('names the lifecycle state that blocks a start in %s', (locale) => {
  const translate = i18n.getFixedT(locale);
  for (const status of ['offline', 'removed', 'moving', 'recreating'] as const) {
    const failed = failedStart().thread;
    if (failed.environment === null) throw new Error('the fixture has an environment');
    const blocked: Thread = { ...failed, pending_inputs: 0, environment: { ...failed.environment, status },
      blocked: { reason: 'environment_unavailable', detail: status, sandbox: null } };
    expect(waitingWords(blocked, translate)).toContain(translate(`environments.status.${status}`));
  }
});

it('has no time to show for a thread that is not starting or waits for nothing in particular', () => {
  expect(waitingSince(null)).toBeNull();
  expect(waitingSince(starting({}))).toBeNull();
  expect(waitingSince({ ...starting({ starting_since: '2026-11-14T10:00:00.000Z' }), state: 'idle' })).toBeNull();
});

it.each(['en', 'zh-CN'] as const)('reads the structured source reason in both presentations regardless of the sentence in %s', async (locale) => {
  await setLocale(locale);
  try {
    for (const detail of [null, 'The preparation stopped.', 'Source preparation failed (busy). Choose Prepare again to retry.']) {
      const failed: Thread = { ...failedStart().thread, state: 'blocked', starting_step: null,
        source: { kind: 'repository', directory: 'web', repository_url: 'https://example.test/repo.git', branch: null, head: null, state: 'failed', job: null, reason: 'timeout' },
        blocked: { reason: 'source_failed', detail, sandbox: null } };
      const translate = i18n.t.bind(i18n);
      expect(blockedDetail(detail ?? '', translate, failed.source)).toBe(translate('source.prepare.reasons.timeout'));
      const compact = threadStateLabel(display('blocked', { blocked_reason: 'source_failed' }), translate, { locale }, null);
      expect(compact).toContain(locale === 'en' ? 'source preparation failed' : '源准备失败');
      expect(compact).not.toContain('source_failed');
      const words = waitingWords(failed, translate) ?? '';
      expect(words).toContain(translate('source.prepare.reasons.timeout'));
      expect(words).not.toContain('Source preparation failed');
      expect(words).not.toContain(translate('source.prepare.reasons.busy'));
      if (locale === 'zh-CN') expect(words).toMatch(/\p{Script=Han}/u);
    }
  } finally { await setLocale('en'); }
});


it.each(['en', 'zh-CN'] as const)('names a removed provider without presenting its engine diagnostic in %s', async (locale) => {
  await setLocale(locale);
  try {
    const thread: Thread = { ...failedStart().thread, state: 'blocked', lock: null,
      blocked: { reason: 'provider_unavailable', detail: 'deleted', sandbox: null } };
    expect(waitingWords(thread, i18n.t.bind(i18n))).toBe(i18n.t('resourceImpact.providerRemoved'));
    const unavailable: Thread = { ...thread, blocked: { reason: 'provider_unavailable', detail: 'offline', sandbox: null } };
    expect(waitingWords(unavailable, i18n.t.bind(i18n))).not.toBe(i18n.t('resourceImpact.providerRemoved'));
  } finally { await setLocale('en'); }
});

for (const locale of ['en', 'zh-CN'] as const) it(`uses only an actual attach producer for the directory stage (${locale})`, async () => {
  await i18n.changeLanguage(locale);
  const ordinary = { id: 'thread', state: 'starting', starting_step: 'environment', starting_work: null, lock: null,
    environment: { id: 'environment', name: 'Workspace', status: 'offline' }, binding: null, program: null } as Thread;
  expect(waitingWords(ordinary, i18n.t.bind(i18n))).not.toContain(i18n.t('placeFacts.environmentStages.attach'));
  const actual = { ...ordinary, environment_preparation: { kind: 'attach' as const, environment: ordinary.environment!, actual_job: null,
    actual_command: 'real-attach', observed_at: '2026-11-15T10:00:00.000Z' } };
  expect(waitingWords(actual, i18n.t.bind(i18n))).toContain(i18n.t('placeFacts.environmentStages.attach'));
  await i18n.changeLanguage('en');
});

it('never shows the status of a provider as it is stored in the blocked row, but the sentences of the line above the composer', () => {
  const blocked = (status: 'needs_setup' | 'error' | 'offline', kind: 'subscription' | 'api'): Thread => {
    const base = failedStart().thread;
    if (base.binding === null) throw new Error('the fixture is bound');
    return { ...base, state: 'blocked', lock: null, blocked: { reason: 'provider_unavailable', detail: status, sandbox: null },
      binding: { ...base.binding, provider: { ...base.binding.provider, name: 'Claude Code', kind, status } } } as Thread;
  };
  expect(waitingWords(blocked('needs_setup', 'subscription'), t)).toBe(t('providerStanding.signedOutHere', { provider: 'Claude Code' }));
  expect(waitingWords(blocked('error', 'subscription'), t)).toBe(t('providerStanding.refused', { provider: 'Claude Code' }));
  for (const status of ['needs_setup', 'offline'] as const) {
    const words = waitingWords(blocked(status, 'api'), t) ?? '';
    expect(words).toBe(t('thread.blocked.provider_unavailable', { provider: 'Claude Code', detail: '' }));
    expect(words).not.toContain(status);
  }
});

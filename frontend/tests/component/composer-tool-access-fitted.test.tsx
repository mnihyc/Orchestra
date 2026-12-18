/** Where nobody set a tool access and its default cannot be enforced on the machine, the control shows the level in
 * use, its tooltip says why in one sentence, and the thread's first lines carry the same sentence quietly. */
import { cleanup, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type * as Settings from '@/api/settings';
import type * as Threads from '@/api/threads';
import { ConfinementPicker } from '@/features/composer/ApprovalMode';
import { fittedWords } from '@/features/composer/SandboxShortfall';
import type { ResolvedSetting, SandboxReadiness, Thread } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { threadWriter } from '@/realtime/stores/thread';
import { modeParameters, nativeModeSetting } from '../doubles/mode-controls';
import { snapshot } from '../unit/continuation-fixtures';
import { show } from './support';

const reason = "Claude Code's sandbox needs bubblewrap (bwrap) and socat, which are not installed on this machine.";
const fitted: SandboxReadiness = {
  ready: true, requested: 'workspace', widest: 'open', source: 'machine_policy', machine_limit: 'open', template_limit: null,
  executor: null, enforceable: ['open'], agent_modes: ['open'], reason, fitted: 'open',
};
const wire = vi.hoisted(() => ({ rows: [] as ResolvedSetting[] }));
vi.mock('@/api/settings', async (original) => ({ ...await original<typeof Settings>(), settingsQuery: (id: string) => ({ queryKey: ['settings', id], queryFn: () => Promise.resolve(wire.rows), staleTime: Infinity }) }));
vi.mock('@/api/threads', async (original) => ({ ...await original<typeof Threads>(), parametersQuery: (id: string) => ({ queryKey: ['thread-parameters', id], staleTime: Infinity, queryFn: () => {
  const base = modeParameters('on_request', {}, wire.rows);
  return Promise.resolve({ ...base, composer: { ...base.composer!, sandbox_mode: 'open', sandbox_fitted: fitted } });
} }) }));
vi.mock('@/realtime/live', async (original) => ({ ...await original<object>(), refreshThread: vi.fn() }));

const ids: string[] = [];
beforeEach(() => {
  wire.rows = [nativeModeSetting('approval.mode', 'on_request', 1, { own: null, source: { scope: 'topic', node: null } }),
    nativeModeSetting('sandbox.mode', 'workspace', 1, { own: null, source: { scope: 'environment', node: null }, available_values: ['read_only', 'workspace', 'open'] })];
});
afterEach(async () => { cleanup(); for (const id of ids.splice(0)) threadWriter.evict(id); await setLocale('en'); });

function nativeThread(): Thread {
  const source = snapshot(null);
  const thread = { ...source.thread, current_segment_id: 'mode-session', environment: { id: 'environment-1', name: 'Lab workspace' },
    access: { ...source.thread.access, permissions: ['thread.view', 'thread.interact', 'thread.manage'] } } as unknown as Thread;
  ids.push(thread.id); threadWriter.reset(thread.id, { ...source, thread }, false); return thread;
}

it.each(['en', 'zh-CN'] as const)('shows the level in use and says why in its tooltip, in %s', async (locale) => {
  await setLocale(locale);
  const thread = nativeThread();
  show(<ConfinementPicker thread={thread} />);
  const chip = await screen.findByRole('button', { name: i18n.t('composer.confinement.label', { mode: i18n.t('choiceCatalog.sandboxLevel.open.name') }) });
  expect(chip).toHaveAttribute('aria-description', fittedWords(i18n.t, fitted, 'Lab workspace'));
});

it('says it in one sentence, with the cause and without a closing stop twice', async () => {
  await setLocale('en');
  expect(fittedWords(i18n.t, fitted, 'Lab workspace')).toBe("Workspace can't be enforced on Lab workspace: Claude Code's sandbox needs bubblewrap (bwrap) and socat, which are not installed on this machine");
});

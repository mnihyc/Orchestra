/** A thread whose provider cannot take a message says so in one line above the composer, and that it is back. */
import { act, cleanup, renderHook, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type * as ProviderPlanApi from '@/api/provider-plan';
import type * as ResourcesApi from '@/api/resources';
import { MACHINE_BACK_SHOWN_MS } from '@/features/thread/machineAway';
import { ProviderStandingLine } from '@/features/thread/ProviderStandingLine';
import { providerStanding, useProviderBack } from '@/features/thread/providerStanding';
import type { Provider, Thread } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { ACME } from '../doubles/fixtures';
import { World } from '../doubles/world';
import { show } from './support';

const calls = vi.hoisted(() => ({ check: vi.fn<typeof ProviderPlanApi.retryProvider>(), change: vi.fn(), manages: { value: true } }));
vi.mock('@/api/provider-plan', async (load) => ({ ...await load<typeof ProviderPlanApi>(), retryProvider: calls.check }));
vi.mock('@/features/change/target', async (load) => ({ ...await load<object>(), openChange: calls.change }));
vi.mock('@/api/resources', async (load) => ({
  ...await load<typeof ResourcesApi>(),
  providerQuery: (id: string) => ({ queryKey: ['provider', id], queryFn: () => Promise.resolve({ id, machine: { id: 'm1', name: 'Lab' }, access: { permissions: calls.manages.value ? ['provider.view', 'provider.manage'] : ['provider.view'] } } as unknown as Provider) }),
}));
beforeEach(() => { vi.clearAllMocks(); calls.manages.value = true; });
afterEach(async () => { cleanup(); vi.useRealTimers(); await setLocale('en'); });

function threadOn(status: 'ready' | 'needs_setup' | 'error', kind: 'subscription' | 'api' = 'subscription'): Thread {
  const world = new World();
  const person = world.people.get('ada');
  const row = world.places.rowOf(ACME.mainThread);
  if (person === undefined || row === undefined) throw new Error('the fake world must supply Ada and her thread');
  const native = world.threads.thread(person, row);
  if (native.binding === null) throw new Error('the fake thread is bound');
  return { ...native, state: 'idle', blocked: null, access: { ...native.access, permissions: ['thread.view', 'thread.interact', 'thread.manage'] },
    binding: { ...native.binding, provider: { ...native.binding.provider, name: 'Claude Code', status, kind } } };
}

it('knows when the provider cannot take a message', () => {
  expect(providerStanding(threadOn('ready'))).toBeNull();
  expect(providerStanding(threadOn('needs_setup'))).toBe('signed_out');
  expect(providerStanding(threadOn('error'))).toBe('refused');
  // A key provider that needs setup has no program to sign in.
  expect(providerStanding(threadOn('needs_setup', 'api'))).toBeNull();
  // The live provider row is read before the thread's own binding.
  expect(providerStanding(threadOn('error'), 'ready')).toBeNull();
  expect(providerStanding(threadOn('ready'), 'needs_setup')).toBe('signed_out');
});

for (const locale of ['en', 'zh-CN'] as const) {
  it(`says the program is not signed in on its machine, keeps messages and offers the switch (${locale})`, async () => {
    await setLocale(locale);
    const thread = threadOn('needs_setup'); const user = userEvent.setup();
    show(<ProviderStandingLine thread={thread} standing="signed_out" />);
    expect(await screen.findByText(i18n.t('providerStanding.signedOut', { provider: 'Claude Code', machine: 'Lab' }))).toBeVisible();
    expect(screen.queryByRole('button', { name: i18n.t('providerRecovery.checkSignIn') })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: i18n.t('change.banner.switchProvider') }));
    expect(calls.change).toHaveBeenCalledExactlyOnceWith({ kind: 'thread', id: thread.id, name: thread.name }, { kind: 'switch', focus: 'provider' });
  });
}

it('names the machine once when the provider is named for it, as the sign-in a machine found is', async () => {
  await setLocale('en');
  const named = threadOn('needs_setup');
  const thread = { ...named, binding: named.binding === null ? null : { ...named.binding, provider: { ...named.binding.provider, name: 'Claude Code on Lab' } } };
  show(<ProviderStandingLine thread={thread} standing="signed_out" />);
  expect(await screen.findByText(i18n.t('providerStanding.signedOutHere', { provider: 'Claude Code on Lab' }))).toBeVisible();
  expect(screen.queryByText(/on Lab is not signed in on Lab/)).not.toBeInTheDocument();
});

it('says the sign-in was refused and offers Check sign-in to whoever manages the provider, with the switch', async () => {
  calls.check.mockResolvedValue({} as never);
  const thread = threadOn('error'); const user = userEvent.setup();
  show(<ProviderStandingLine thread={thread} standing="refused" />);
  expect(await screen.findByText(i18n.t('providerStanding.refused', { provider: 'Claude Code' }))).toBeVisible();
  await user.click(await screen.findByRole('button', { name: i18n.t('providerRecovery.checkSignIn') }));
  await waitFor(() => expect(calls.check).toHaveBeenCalledExactlyOnceWith(thread.binding?.provider.id));
  expect(screen.getByRole('button', { name: i18n.t('change.banner.switchProvider') })).toBeVisible();
});

it('offers no Check sign-in to somebody who does not manage the provider', async () => {
  calls.manages.value = false;
  show(<ProviderStandingLine thread={threadOn('error')} standing="refused" />);
  expect(await screen.findByText(i18n.t('providerStanding.refused', { provider: 'Claude Code' }))).toBeVisible();
  expect(screen.queryByRole('button', { name: i18n.t('providerRecovery.checkSignIn') })).not.toBeInTheDocument();
});

it('says it is back for ten seconds once the provider is usable again, and not when it never was away', () => {
  vi.useFakeTimers();
  const view = renderHook(({ row }) => useProviderBack(row, null), { initialProps: { row: threadOn('ready') } });
  expect(view.result.current).toBe(false);
  view.rerender({ row: threadOn('needs_setup') });
  expect(view.result.current).toBe(false);
  view.rerender({ row: threadOn('ready') });
  expect(view.result.current).toBe(true);
  act(() => { vi.advanceTimersByTime(MACHINE_BACK_SHOWN_MS + 1); });
  expect(view.result.current).toBe(false);
});

it('keeps saying it is back when the thread, blocked while the provider was away, goes on by itself with what it kept', () => {
  vi.useFakeTimers();
  const view = renderHook(({ row }) => useProviderBack(row, null), { initialProps: { row: threadOn('needs_setup') } });
  view.rerender({ row: threadOn('ready') });
  expect(view.result.current).toBe(true);
  // The kept message starts a turn and its count drops: that is the thread going on, not an act of the person.
  view.rerender({ row: { ...threadOn('ready'), current_turn_id: 'turn-after-sign-in', pending_inputs: 0 } });
  expect(view.result.current).toBe(true);
  // A message the person sends after that ends the line.
  view.rerender({ row: { ...threadOn('ready'), current_turn_id: 'turn-after-sign-in', pending_inputs: 1 } });
  expect(view.result.current).toBe(false);
});

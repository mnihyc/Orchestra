/** "Where it runs" never hides a person's own machine: one that has no environment is a row that cannot be chosen, says why and offers its act. */
import { QueryClient } from '@tanstack/react-query';
import { cleanup, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { machineKey } from '@/api/resources';
import type * as ResourcesApi from '@/api/resources';
import { PlacePicker } from '@/features/start/PlacePicker';
import { useOwnMachineRows } from '@/features/start/ownMachineRows';
import type { BindingMachine, Machine } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { enrollmentMachine } from '../doubles/enrollment-row';
import { show, skipOverflowFallback } from './support';

skipOverflowFallback();

const go = vi.hoisted(() => ({ navigate: vi.fn(() => Promise.resolve()) }));
vi.mock('@tanstack/react-router', async (loadOriginal) => ({ ...await loadOriginal<object>(), useNavigate: () => go.navigate }));
vi.mock('@/api/resources', async (load) => {
  const actual = await load<typeof ResourcesApi>();
  return { ...actual, machineQuery: (id: string) => ({ ...actual.machineQuery(id), queryFn: () => new Promise<Machine>(() => undefined) }) };
});

const row = (id: string, name: string, online: boolean, more: Partial<Machine> = {}): Machine => ({ ...enrollmentMachine(id, online), name, ...more });
const entry = (machine: Machine, environments: string[] = []): BindingMachine => ({
  machine: { id: machine.id, name: machine.name, online: machine.online, placement: machine.placement, platform_os: 'linux' },
  environments, home: null, home_path: [], origin_machine: null, owner: null, availability: [],
} as unknown as BindingMachine);

const noFolder = row('no-folder', 'orch-node-a', true, { facts: { policy: { 'environment.roots': [] } } });
const offline = row('offline', 'old-laptop', false, { last_seen_at: new Date(Date.now() - 3 * 3_600_000).toISOString() });
const unused = row('unused', 'build-vm', true, { facts: { policy: { 'environment.roots': ['/root/orch'] } } });
const working = row('working', 'in-use', true);
const managed = row('managed', 'system-node', true, { placement: 'managed' });
const providerOnly = row('provider-only', 'keys-only', true, { roles: ['provider'] });
const unread = row('unread', 'not-yet-read', true);
const all = [noFolder, offline, unused, working, managed, providerOnly, unread];

function Picker({ onLeave }: { onLeave?: () => void }) {
  const rows = useOwnMachineRows([...all.map((machine) => entry(machine, machine.id === 'working' ? ['env-1'] : []))], onLeave);
  return <PlacePicker label="Where it runs" value={null} rows={rows} onPick={vi.fn()} />;
}
function open(onLeave?: () => void) {
  const client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false } } });
  // The machines pages hold these rows; the picker reads nothing for them. One machine's row is not held.
  for (const machine of all.filter((each) => each.id !== 'unread')) client.setQueryData(machineKey(machine.id), machine);
  return show(<Picker {...(onLeave === undefined ? {} : { onLeave })} />, client);
}
beforeEach(() => { go.navigate.mockClear(); });
afterEach(async () => { cleanup(); await setLocale('en'); });

for (const language of ['en', 'zh-CN'] as const) it(`lists each own machine without an environment once, with why it cannot be chosen (${language})`, async () => {
  await setLocale(language);
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole('combobox', { name: 'Where it runs' }));
  const options = await screen.findAllByRole('option');
  // A machine with an environment is listed by it, a managed one is not an own machine, a machine that hosts no environments is no place, and a row not yet read is not guessed.
  expect(options.map((option) => option.getAttribute('aria-disabled'))).toEqual(['true', 'true', 'true']);
  const [folder, old, idle] = options;
  expect(folder).toHaveTextContent('orch-node-a');
  expect(folder).toHaveTextContent(i18n.t('start.where.noFolder'));
  expect(old).toHaveTextContent('old-laptop');
  expect(old).toHaveTextContent(i18n.t('start.where.offline'));
  expect(old).toHaveTextContent(i18n.t('start.where.lastSeen'));
  expect(idle).toHaveTextContent('build-vm');
  expect(idle).toHaveTextContent(i18n.t('start.where.noEnvironmentYet'));
  // None of the figures of an environment, which a machine without one does not have.
  for (const option of options) expect(option).not.toHaveTextContent(/CPU|running|capacity|thread count/iu);
  expect(screen.queryByText('system-node')).not.toBeInTheDocument();
  expect(screen.queryByText('in-use')).not.toBeInTheDocument();
  expect(screen.queryByText('keys-only')).not.toBeInTheDocument();
  expect(screen.queryByText('not-yet-read')).not.toBeInTheDocument();
});

it('offers the act that fixes it: the machine\'s page where directories are added, or where an environment is registered', async () => {
  const user = userEvent.setup();
  const left = vi.fn();
  open(left);
  await user.click(screen.getByRole('combobox', { name: 'Where it runs' }));
  await screen.findAllByRole('option');
  // The offline machine has no act: there is nothing to do on the page of a machine that is not there.
  expect(screen.getAllByRole('button', { name: /…$/u })).toHaveLength(2);
  await user.click(screen.getByRole('button', { name: i18n.t('start.where.addFolder') }));
  expect(go.navigate).toHaveBeenLastCalledWith({ to: '/resources/machines/$id', params: { id: 'no-folder' }, search: { tab: 'policy' } });
  expect(left).toHaveBeenCalledTimes(1);
  await user.click(screen.getByRole('combobox', { name: 'Where it runs' }));
  await user.click(screen.getByRole('button', { name: i18n.t('start.where.registerHere') }));
  expect(go.navigate).toHaveBeenLastCalledWith({ to: '/resources/machines/$id', params: { id: 'unused' }, search: { tab: 'registered' } });
});

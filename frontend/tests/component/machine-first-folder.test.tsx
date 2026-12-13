/** Add machine asks for the folder to work in, and when the machine is online with that folder among its directories, registers its first environment and offers a thread there. */
import type * as EnrollmentApi from '@/api/enrollment';
import type * as GatewayApi from '@/api/gateways';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { StrictMode, useState, type ReactNode } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { createMachineToken, hostsQuery, machinesQuery } from '@/api/resources';
import type * as ResourcesApi from '@/api/resources';
import type * as EnvironmentsApi from '@/api/environments';
import { registerEnvironment } from '@/api/environments';
import { ApiError } from '@/api/client';
import { applyChanges, resourceChanges, userEventChanges } from '@/api/acts';
import { resourceRows } from '@/api/listed';
import type { HomePickerProps } from '@/features/resources/HomePicker';
import { AddMachineDialog } from '@/features/resources/machines/Enrollment';
import { openNodeDialog } from '@/features/navigation/NodeDialogs';
import type { EnrollmentProgress, EnrollmentToken, Host, Machine } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { Toaster } from '@/ui/Toast';
import { TooltipProvider } from '@/ui/Tooltip';
import { enrollmentMachine } from '../doubles/enrollment-row';

const live = vi.hoisted(() => ({
  navigate: vi.fn(() => Promise.resolve()),
  progress: vi.fn<(receipt: string) => Promise<EnrollmentProgress>>(),
  hasPlace: true,
  home: { id: 'org-home', kind: 'org', name: 'Ada', parentId: null, archived: false, status: null, folder: false } as const,
  place: { id: 'topic-1', kind: 'topic', name: 'Landing page', parentId: 'project-1', archived: false, status: 'open', folder: false } as const,
}));
vi.mock('@tanstack/react-router', async (loadOriginal) => ({ ...await loadOriginal<object>(),
  useNavigate: () => live.navigate,
  Link: ({ children, params }: { children: ReactNode; params?: { id: string } }) => <a href={`#${params?.id ?? 'link'}`}>{children}</a>,
}));
vi.mock('@/api/gateways', async (load) => ({ ...await load<typeof GatewayApi>(),
  gatewayCatalogueQuery: { queryKey: ['first-folder-gateways'], queryFn: () => Promise.resolve({ revision: 'fixture', gateways: [] }) },
}));
vi.mock('@/features/help/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), useHelpOpener: () => vi.fn() }));
vi.mock('@/features/help/Hint', () => ({ Hint: () => null }));
vi.mock('@/features/resources/HomePicker', () => ({
  useHomeChoices: () => ({ choices: [{ id: 'org', label: 'Acme' }] }),
  HomePicker: ({ value, onChange }: Pick<HomePickerProps, 'value' | 'onChange'>) => (
    <select aria-label="Home" value={value} onChange={(event) => onChange(event.target.value)}><option value="">Personal</option></select>
  ),
}));
vi.mock('@/api/resources', async (load) => {
  const actual = await load<typeof ResourcesApi>();
  return { ...actual, createMachineToken: vi.fn(), createHostToken: vi.fn(),
    machineEnrollmentInfoQuery: { ...actual.machineEnrollmentInfoQuery, queryFn: () => Promise.resolve({ secure: true, public_url: 'https://orch.example' }) },
    // The machine's own row is the one the live feed keeps in the cache.
    machineQuery: (id: string) => ({ ...actual.machineQuery(id), queryFn: () => Promise.reject(new Error('read from the cache only')) }),
  };
});
vi.mock('@/api/environments', async (load) => ({ ...await load<typeof EnvironmentsApi>(), registerEnvironment: vi.fn() }));
vi.mock('@/api/enrollment', async (load) => {
  const actual = await load<typeof EnrollmentApi>();
  return { ...actual, enrollmentProgressQuery: (receipt: string) => ({ ...actual.enrollmentProgressQuery(receipt), queryFn: () => live.progress(receipt) }) };
});
vi.mock('@/features/navigation/NodeDialogs', async (load) => ({ ...await load<object>(), openNodeDialog: vi.fn() }));
vi.mock('@/features/resources/machines/useNewThreadPlace', () => ({
  useNewThreadPlace: (enabled: boolean) => enabled && live.hasPlace ? live.place : null,
  useNewProjectPlace: (enabled: boolean) => enabled ? live.home : null,
}));

const RECEIPT = 'c'.repeat(64);
const token = (): EnrollmentToken => ({ receipt: RECEIPT, token: 'oenr_folder.pin', expires_at: new Date(Date.now() + 600_000).toISOString(), commands: { linux: 'INSTALL', macos: 'INSTALL', windows: 'INSTALL' } });
const machine = (online: boolean, roots?: string[]): Machine => ({ ...enrollmentMachine('new-machine', online), facts: roots === undefined ? {} : { policy: { 'environment.roots': roots } } });

const clients: QueryClient[] = [];
beforeEach(() => {
  vi.clearAllMocks();
  live.hasPlace = true;
  live.progress.mockImplementation((receipt) => Promise.resolve({ receipt, machine: null, host: null }));
  vi.mocked(createMachineToken).mockReset().mockResolvedValue(token());
  vi.mocked(registerEnvironment).mockReset().mockResolvedValue({ environment_id: 'env-1' } as never);
});
afterEach(async () => { cleanup(); for (const client of clients.splice(0)) client.clear(); await setLocale('en'); });

function open() {
  const client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false }, mutations: { retry: false } } });
  clients.push(client);
  client.setQueryData(machinesQuery.queryKey, []);
  client.setQueryData(hostsQuery(null).queryKey, resourceRows<Host>([]));
  const closed = vi.fn();
  function Dialog() { const [shown, setShown] = useState(true); return shown ? <AddMachineDialog onClose={() => { closed(); setShown(false); }} /> : null; }
  render(<StrictMode><QueryClientProvider client={client}><TooltipProvider overflow={false}><Toaster><Dialog /></Toaster></TooltipProvider></QueryClientProvider></StrictMode>);
  return { client, closed };
}
async function show() {
  const button = screen.getByRole('button', { name: i18n.t('machineInstallation.showCommand') });
  await waitFor(() => expect(button).toBeEnabled());
  await userEvent.click(button);
}
const announce = (client: QueryClient, row: Machine) => act(async () => { await applyChanges(userEventChanges('enrollment', { receipt: RECEIPT, status: { receipt: RECEIPT, machine: row, host: null } }), client); await Promise.resolve(); });
const changed = (client: QueryClient, row: Machine) => act(async () => { await applyChanges(resourceChanges('machine', row.id, { what: 'changed', row: { kind: 'machine', value: row } }), client); await Promise.resolve(); });
const field = () => screen.getByRole('textbox', { name: i18n.t('machines.add.folder') });

for (const language of ['en', 'zh-CN'] as const) it(`asks for the folder, prefilled, beside the command and in it (${language})`, async () => {
  await setLocale(language);
  const user = userEvent.setup();
  open();
  expect(field()).toHaveValue('~/orch');
  expect(screen.getByText(i18n.t('machines.add.folderHint'))).toBeVisible();
  await show();
  await screen.findByText("INSTALL --gateway automatic --folder '~/orch' --programs found --tool-access keep");
  await user.clear(field());
  await user.type(field(), '/srv/work');
  expect(await screen.findByText("INSTALL --gateway automatic --folder '/srv/work' --programs found --tool-access keep")).toBeVisible();
  // Another token is not made for it: the folder is the installer's option, not the machine's consent.
  expect(createMachineToken).toHaveBeenCalledTimes(1);
  await user.clear(field());
  expect(await screen.findByText('INSTALL --gateway automatic --programs found --tool-access keep')).toBeVisible();
});

it('starts as the home of Windows on its tab, until something is typed', async () => {
  const user = userEvent.setup();
  open();
  await show();
  await user.click(screen.getByRole('tab', { name: 'Windows' }));
  expect(field()).toHaveValue('%USERPROFILE%\\orch');
  expect(await screen.findByText("INSTALL -Gateway automatic -Folder '%USERPROFILE%\\orch' -Programs found -ToolAccess keep")).toBeVisible();
  await user.type(field(), 'x');
  await user.click(screen.getByRole('tab', { name: 'Linux' }));
  expect(field()).toHaveValue('%USERPROFILE%\\orchx');
});

it('is not asked for a machine that will not host environments', async () => {
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole('button', { name: i18n.t('start.options.title') }));
  await user.click(screen.getByRole('checkbox', { name: 'Environment' }));
  expect(screen.queryByRole('textbox', { name: i18n.t('machines.add.folder') })).not.toBeInTheDocument();
});

for (const language of ['en', 'zh-CN'] as const) it(`registers the first environment once the machine reports the folder, and offers a thread there (${language})`, async () => {
  await setLocale(language);
  const { client, closed } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true));
  // Online with nothing yet said of its directories: the dialog waits, and registers nothing.
  expect(await screen.findByText(i18n.t('machines.add.folderChecking'))).toBeVisible();
  expect(registerEnvironment).not.toHaveBeenCalled();
  await changed(client, machine(true, ['/srv/data', '/home/ada/orch']));
  const dialog = screen.getByRole('dialog');
  await waitFor(() => expect(registerEnvironment).toHaveBeenCalledExactlyOnceWith('new-machine', { name: 'build-vm · orch', root: '/home/ada/orch' }, expect.any(String)));
  expect(await within(dialog).findByText(/build-vm · orch/u)).toBeVisible();
  expect(closed).not.toHaveBeenCalled(); expect(live.navigate).not.toHaveBeenCalled();
  await userEvent.click(within(dialog).getByRole('button', { name: i18n.t('machines.add.newThreadHere') }));
  expect(openNodeDialog).toHaveBeenCalledExactlyOnceWith({ type: 'new-thread', parent: live.place, environment: 'env-1' });
  expect(closed).toHaveBeenCalledTimes(1);
});

it('says why when the registration is refused, with the machine\'s page beside it, and does not try again', async () => {
  vi.mocked(registerEnvironment).mockRejectedValue(new ApiError({ type: 'orch:error:authz.denied', code: 'authz.denied', status: 403, title: 'Not allowed', detail: 'No.', request_id: 'r' }, null));
  const { client, closed } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, ['/root/orch']));
  const dialog = screen.getByRole('dialog');
  expect(await within(dialog).findByRole('alert')).toBeVisible();
  expect(within(dialog).getByRole('link', { name: i18n.t('machines.add.open', { name: 'build-vm' }) })).toBeVisible();
  expect(within(dialog).queryByRole('button', { name: i18n.t('machines.add.newThreadHere') })).not.toBeInTheDocument();
  await changed(client, { ...machine(true, ['/root/orch']), revision: 2 });
  expect(registerEnvironment).toHaveBeenCalledTimes(1);
  expect(closed).not.toHaveBeenCalled();
});

it('opens the machine\'s page, as it did, when the machine reports its directories and the folder is not among them', async () => {
  const { client, closed } = open();
  await userEvent.click(screen.getByRole('switch', { name: i18n.t('machines.add.programs') }));
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, ['/srv/data']));
  await waitFor(() => expect(live.navigate).toHaveBeenCalledTimes(1));
  expect(closed).toHaveBeenCalledTimes(1);
  expect(registerEnvironment).not.toHaveBeenCalled();
});

it('registers nothing, and opens the page as it did, for a machine given no folder', async () => {
  const user = userEvent.setup();
  const { client, closed } = open();
  await user.click(screen.getByRole('switch', { name: i18n.t('machines.add.programs') }));
  await user.clear(field());
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, ['/home/ada/orch']));
  await waitFor(() => expect(live.navigate).toHaveBeenCalledTimes(1));
  expect(closed).toHaveBeenCalledTimes(1);
  expect(registerEnvironment).not.toHaveBeenCalled();
});

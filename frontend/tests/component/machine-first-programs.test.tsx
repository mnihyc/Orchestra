/** Add machine also sets up the agent programs the machine lists: a profile for each, once, the sign-in as a provider on one press, and a thread that starts with them. */
import type * as EnrollmentApi from '@/api/enrollment';
import type * as GatewayApi from '@/api/gateways';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { StrictMode, useState, type ReactNode } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { ReceiptAcknowledged } from '@/api/client';
import { acceptSuggestions, agentKey, createMachineToken, hostsQuery, listedSuggestions, machineKey, machinesQuery, readProvider, refreshProvider, registerAgent, registerProvider } from '@/api/resources';
import type * as ResourcesApi from '@/api/resources';
import type * as EnvironmentsApi from '@/api/environments';
import { registerEnvironment } from '@/api/environments';
import { applyChanges, resourceChanges, userEventChanges } from '@/api/acts';
import { resourceRows } from '@/api/listed';
import type { HomePickerProps } from '@/features/resources/HomePicker';
import { AddMachineDialog } from '@/features/resources/machines/Enrollment';
import { FirstProgramsLines, SIGN_IN_OVERDUE_MS, useFirstPrograms } from '@/features/resources/machines/FirstPrograms';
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
vi.mock('@/features/resources/harnesses', async (loadOriginal) => ({ ...await loadOriginal<object>(), useHarnessTitle: () => (kind: string) => kind === 'claude-code' ? 'Claude Code' : 'Other agent',
  useHarnessNames: () => ({ kinds: { isSuccess: true, isError: false }, title: (kind: string) => kind === 'claude-code' ? 'Claude Code' : 'Other agent' }) }));
vi.mock('@/features/resources/HomePicker', () => ({
  useHomeChoices: () => ({ choices: [{ id: 'org', label: 'Acme' }] }),
  HomePicker: ({ value, onChange }: Pick<HomePickerProps, 'value' | 'onChange'>) => (
    <select aria-label="Home" value={value} onChange={(event) => onChange(event.target.value)}><option value="">Personal</option></select>
  ),
}));
vi.mock('@/api/resources', async (load) => {
  const actual = await load<typeof ResourcesApi>();
  return { ...actual, createMachineToken: vi.fn(), createHostToken: vi.fn(), registerAgent: vi.fn(), registerProvider: vi.fn(), refreshProvider: vi.fn(), listedSuggestions: vi.fn(), acceptSuggestions: vi.fn(), readProvider: vi.fn(),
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

const RECEIPT = 'd'.repeat(64);
const token = (): EnrollmentToken => ({ receipt: RECEIPT, token: 'oenr_programs.pin', expires_at: new Date(Date.now() + 600_000).toISOString(), commands: { linux: 'INSTALL', macos: 'INSTALL', windows: 'INSTALL' } });
const claude = { kind: 'claude-code', path: '/home/ada/.local/bin/claude', version: '2.1.9', daemon: false };
/** The same program, saying it is signed in: the system registers that sign-in itself. */
const claudeSaid = { ...claude, sign_in: { state: 'signed_in', read_at: '2026-12-05T20:00:00.000Z' } };
const installation = { program: 'orch-connector', executable: '/home/ada/.local/bin/orch-connector', data_dir: '/home/ada/.local/share/orch-connector', config_file: '/c.toml', system: false, user: 'ada', service: null,
  commands: { policy: "'/home/ada/.local/bin/orch-connector' --data-dir '/d' policy", roles: null, start: 's', stop: 'x', update: 'u', uninstall: null } };
/** The machine as it reports once the installer has run: its directories, the programs it lists, and the profiles and providers registered from it. */
const machine = (online: boolean, more: Partial<Machine> & { harnesses?: unknown[]; reported?: boolean } = {}): Machine => {
  const { harnesses = [claude], reported = true, ...rest } = more;
  return { ...enrollmentMachine('new-machine', online), home: { id: 'home-1', name: 'Ada' } as never, roles: ['environment', 'agent', 'provider'],
    facts: reported ? { policy: { 'environment.roots': ['/home/ada/orch'], 'agent.harnesses': harnesses }, harnesses, adapters: [{ kind: 'claude-code', builtin: false }], installation } : {}, ...rest };
};
const profile = { id: 'agent-1', name: 'Claude Code on build-vm', harness_kind: 'claude-code' };

const clients: QueryClient[] = [];
beforeEach(() => {
  vi.clearAllMocks();
  live.hasPlace = true;
  live.progress.mockImplementation((receipt) => Promise.resolve({ receipt, machine: null, host: null }));
  vi.mocked(createMachineToken).mockReset().mockResolvedValue(token());
  vi.mocked(registerEnvironment).mockReset().mockResolvedValue({ environment_id: 'env-1' } as never);
  vi.mocked(registerAgent).mockReset().mockResolvedValue({ id: 'agent-1', name: profile.name, harness_kind: 'claude-code' } as never);
  vi.mocked(registerProvider).mockReset().mockResolvedValue({ id: 'prov-1', status: 'needs_setup', facts_at: null } as never);
  vi.mocked(refreshProvider).mockReset().mockResolvedValue({ id: 'prov-1', status: 'ready' } as never);
  vi.mocked(listedSuggestions).mockReset().mockResolvedValue([{ model_name: 'claude-opus-5', listed: true }, { model_name: 'claude-haiku-5-5', listed: true }] as never);
  vi.mocked(readProvider).mockReset().mockResolvedValue({ id: 'prov-1', status: 'ready', facts_at: 'then', facts: { credential: { method: 'import' } } } as never);
  vi.mocked(acceptSuggestions).mockReset().mockResolvedValue([] as never);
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

for (const language of ['en', 'zh-CN'] as const) it(`carries the choice in the command, on by default (${language})`, async () => {
  await setLocale(language);
  const user = userEvent.setup();
  open();
  const programs = screen.getByRole('switch', { name: i18n.t('machines.add.programs') });
  expect(programs).toBeChecked();
  await show();
  await screen.findByText("INSTALL --gateway automatic --folder '~/orch' --programs found --tool-access keep");
  await user.click(programs);
  expect(await screen.findByText("INSTALL --gateway automatic --folder '~/orch'")).toBeVisible();
  await user.click(screen.getByRole('tab', { name: 'Windows' }));
  await user.click(programs);
  expect(await screen.findByText("INSTALL -Gateway automatic -Folder '%USERPROFILE%\\orch' -Programs found -ToolAccess keep")).toBeVisible();
});

for (const language of ['en', 'zh-CN'] as const) it(`registers one profile per listed program, once, and asks for the sign-in as one press (${language})`, async () => {
  await setLocale(language);
  const { client, closed } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { reported: false }));
  expect(await screen.findByText(i18n.t('machines.add.programsChecking'))).toBeVisible();
  expect(registerAgent).not.toHaveBeenCalled();
  await changed(client, machine(true));
  const dialog = screen.getByRole('dialog');
  await waitFor(() => expect(registerAgent).toHaveBeenCalledExactlyOnceWith('new-machine', { home_id: 'home-1', harness_kind: 'claude-code', name: expect.stringContaining('build-vm') as string,
    profile: { attach: { binary: claude.path } } }, expect.any(String)));
  // A second report of the same machine makes nothing again; once its row holds the profile, the sign-in is the person's press.
  await changed(client, { ...machine(true), revision: 2, agents: [profile as never] });
  expect(registerAgent).toHaveBeenCalledTimes(1);
  expect(await within(dialog).findByText(/2\.1\.9/u)).toBeVisible();
  expect(registerProvider).not.toHaveBeenCalled();
  await userEvent.click(within(dialog).getByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  await waitFor(() => expect(registerProvider).toHaveBeenCalledExactlyOnceWith('new-machine', { kind: 'subscription', home_id: 'home-1', agent_id: 'agent-1', name: i18n.t('machines.agent.proposed', { harness: 'Claude Code', machine: 'build-vm' }) }, expect.any(String)), { timeout: SIGN_IN_OVERDUE_MS });
  // The system asks the program once and switches on the models it lists as it makes the provider: the press asks for nothing more.
  expect(await within(dialog).findByText(i18n.t('machines.add.signedIn', { program: 'Claude Code 2.1.9', machine: 'build-vm' }), { exact: false }, { timeout: SIGN_IN_OVERDUE_MS })).toBeVisible();
  expect(acceptSuggestions).not.toHaveBeenCalled();
  expect(listedSuggestions).not.toHaveBeenCalled();
  expect(closed).not.toHaveBeenCalled();
  // New thread here takes the environment, the profile and the provider that was made.
  await changed(client, machine(true));
  await userEvent.click(within(dialog).getByRole('button', { name: i18n.t('machines.add.newThreadHere') }));
  expect(openNodeDialog).toHaveBeenCalledExactlyOnceWith({ type: 'new-thread', parent: live.place, environment: 'env-1', agent: 'agent-1', provider: 'prov-1' });
});

it('says the program is not signed in when it cannot be asked for models, and asks again on Check again', async () => {
  // The system asked the program and found no sign-in: the provider holds no credential.
  vi.mocked(readProvider).mockResolvedValue({ id: 'prov-1', status: 'needs_setup', facts_at: 'then', facts: { credential: null } } as never);
  const { client } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { agents: [profile as never] }));
  const dialog = screen.getByRole('dialog');
  await userEvent.click(await within(dialog).findByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  expect(await within(dialog).findByText(/run `claude` there once and sign in/u, {}, { timeout: SIGN_IN_OVERDUE_MS })).toBeVisible();
  await userEvent.click(within(dialog).getByRole('button', { name: i18n.t('machines.add.checkAgain') }));
  expect(await within(dialog).findByText(/is signed in on build-vm/u)).toBeVisible();
  expect(registerProvider).toHaveBeenCalledTimes(1);
  expect(listedSuggestions).toHaveBeenCalledTimes(1);
});

it('says the program is signed in but lists no model, with the act that opens the provider\'s Models', async () => {
  // The program is signed in and lists nothing: the provider holds a credential and no model.
  vi.mocked(readProvider).mockResolvedValue({ id: 'prov-1', status: 'needs_setup', facts_at: 'then', facts: { credential: { method: 'import' } } } as never);
  const { client } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { agents: [profile as never] }));
  const dialog = screen.getByRole('dialog');
  await userEvent.click(await within(dialog).findByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  expect(await within(dialog).findByText(/signed in on build-vm, but no model could be read/u, {}, { timeout: SIGN_IN_OVERDUE_MS })).toBeVisible();
  expect(within(dialog).getByRole('link', { name: i18n.t('machines.add.models') })).toBeVisible();
  expect(acceptSuggestions).not.toHaveBeenCalled();
});

it('uses a profile the machine already has, and registers nothing for it', async () => {
  const { client } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { agents: [profile as never] }));
  expect(await within(screen.getByRole('dialog')).findByRole('button', { name: i18n.t('machines.add.useSignIn') })).toBeVisible();
  expect(registerAgent).not.toHaveBeenCalled();
});

it('ends with what it has when the machine lists no program, with the command that lists one', async () => {
  const { client, closed } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { harnesses: [] }));
  const dialog = screen.getByRole('dialog');
  expect(await within(dialog).findByText(i18n.t('machines.add.programsNone', { machine: 'build-vm' }))).toBeVisible();
  expect(within(dialog).getByText("'/home/ada/.local/bin/orch-connector' --data-dir '/d' programs use-found")).toBeVisible();
  expect(within(dialog).getByRole('button', { name: i18n.t('machines.add.checkAgain') })).toBeVisible();
  // The environment is there all the same.
  await waitFor(() => expect(registerEnvironment).toHaveBeenCalledTimes(1));
  expect(registerAgent).not.toHaveBeenCalled();
  expect(closed).not.toHaveBeenCalled();
});

it('does nothing about programs when the choice is off', async () => {
  const user = userEvent.setup();
  const { client, closed } = open();
  await user.click(screen.getByRole('switch', { name: i18n.t('machines.add.programs') }));
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true));
  await waitFor(() => expect(live.navigate).not.toHaveBeenCalled());
  await waitFor(() => expect(registerEnvironment).toHaveBeenCalledTimes(1));
  expect(registerAgent).not.toHaveBeenCalled();
  expect(screen.queryByText(i18n.t('machines.add.programsChecking'))).toBeNull();
  expect(closed).not.toHaveBeenCalled();
});

it('offers a first project where the person has no place to start a thread in', async () => {
  live.hasPlace = false;
  const { client } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true));
  const dialog = screen.getByRole('dialog');
  await waitFor(() => expect(registerEnvironment).toHaveBeenCalledTimes(1));
  expect(within(dialog).queryByRole('button', { name: i18n.t('machines.add.newThreadHere') })).toBeNull();
  await userEvent.click(await within(dialog).findByRole('button', { name: i18n.t('machines.add.newProject') }));
  expect(openNodeDialog).toHaveBeenCalledExactlyOnceWith({ type: 'new-project', parent: live.home });
});

it('keeps everything past the first screen under Options, closed to begin with', async () => {
  open();
  expect(screen.getByRole('textbox', { name: i18n.t('machines.add.folder') })).toBeVisible();
  expect(screen.getByRole('switch', { name: i18n.t('machines.add.programs') })).toBeVisible();
  expect(screen.getByRole('combobox', { name: i18n.t('machines.add.toolAccess') })).toBeVisible();
  const options = screen.getByRole('button', { name: i18n.t('start.options.title') });
  expect(options).toHaveAttribute('aria-expanded', 'false');
  expect(screen.queryByRole('checkbox', { name: 'Environment' })).toBeNull();
  expect(screen.queryByRole('combobox', { name: i18n.t('machineInstallation.runMode') })).toBeNull();
  await userEvent.click(options);
  expect(screen.getByRole('checkbox', { name: 'Environment' })).toBeVisible();
  expect(screen.getByRole('combobox', { name: i18n.t('machineInstallation.runMode') })).toBeVisible();
});

it('carries the tool access choice in the command, and not for a computer with no programs listed', async () => {
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole('combobox', { name: i18n.t('machines.add.toolAccess') }));
  await user.click(screen.getByRole('option', { name: i18n.t('machines.add.toolAccessChoices.workspace') }));
  await show();
  await screen.findByText("INSTALL --gateway automatic --folder '~/orch' --programs found --tool-access workspace");
  await user.click(screen.getByRole('switch', { name: i18n.t('machines.add.programs') }));
  expect(await screen.findByText("INSTALL --gateway automatic --folder '~/orch'")).toBeVisible();
  expect(screen.queryByRole('combobox', { name: i18n.t('machines.add.toolAccess') })).toBeNull();
});

it('says nothing of the sign-in until the machine has answered, asking twice a second', async () => {
  // The provider is made as it is read twice more; the third ask finds its first observation.
  vi.mocked(registerProvider).mockResolvedValue({ id: 'prov-1', status: 'needs_setup', facts_at: null } as never);
  vi.mocked(readProvider).mockReset()
    .mockResolvedValueOnce({ id: 'prov-1', status: 'needs_setup', facts_at: null } as never)
    .mockResolvedValueOnce({ id: 'prov-1', status: 'needs_setup', facts_at: null } as never)
    .mockResolvedValue({ id: 'prov-1', status: 'ready', facts_at: 'now', facts: { credential: { method: 'import' } } } as never);
  const { client } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { agents: [profile as never] }));
  const dialog = screen.getByRole('dialog');
  await userEvent.click(await within(dialog).findByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  expect(await within(dialog).findByText(i18n.t('machines.add.signInRegistering'))).toBeVisible();
  await new Promise((done) => { setTimeout(done, 1200); });
  expect(within(dialog).queryByText(/not signed in/u)).toBeNull();
  expect(listedSuggestions).not.toHaveBeenCalled();
  expect(await within(dialog).findByText(/is signed in on build-vm/u, {}, { timeout: SIGN_IN_OVERDUE_MS })).toBeVisible();
  // Three asks for the first observation, and the provider read once more when it has come.
  expect(readProvider).toHaveBeenCalledTimes(4);
}, 15_000);

it('names the provider as the profile is named, after the program and the machine', async () => {
  const { client } = open();
  await show();
  await announce(client, machine(false));
  // The machine also holds a profile named for its program alone: the one named for the machine is the one used.
  await changed(client, machine(true, { agents: [{ id: 'agent-0', name: 'claude-code', harness_kind: 'claude-code' } as never, profile as never] }));
  const dialog = screen.getByRole('dialog');
  await userEvent.click(await within(dialog).findByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  await waitFor(() => expect(registerProvider).toHaveBeenCalledExactlyOnceWith('new-machine', { kind: 'subscription', home_id: 'home-1', agent_id: 'agent-1', name: 'Claude Code on build-vm' }, expect.any(String)), { timeout: SIGN_IN_OVERDUE_MS });
});

it('registers nothing for a program that says it is signed in: the system does, and the dialog says so while it does', async () => {
  const { client } = open();
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true, { harnesses: [claudeSaid], agents: [profile as never] }));
  const dialog = screen.getByRole('dialog');
  expect(await within(dialog).findByText(i18n.t('machines.add.signedIn', { program: 'Claude Code 2.1.9', machine: 'build-vm' }))).toBeVisible();
  expect(within(dialog).getByText(i18n.t('machines.add.signInMaking'))).toBeVisible();
  expect(within(dialog).queryByRole('button', { name: i18n.t('machines.add.useSignIn') })).toBeNull();
  // A thread started now would start without the provider: the act waits for it.
  expect(within(dialog).queryByRole('button', { name: i18n.t('machines.add.newThreadHere') })).toBeNull();
  // The machine's row then holds the provider the system made, ready with its models: the dialog goes on from it.
  await changed(client, machine(true, { harnesses: [claudeSaid], agents: [profile as never], providers: [{ id: 'prov-9', kind: 'subscription', harness_kind: 'claude-code', status: 'ready' } as never] }));
  expect(await within(dialog).findByRole('button', { name: i18n.t('machines.add.newThreadHere') })).toBeVisible();
  expect(within(dialog).queryByText(i18n.t('machines.add.signInMaking'))).toBeNull();
  expect(registerProvider).not.toHaveBeenCalled();
  await userEvent.click(within(dialog).getByRole('button', { name: i18n.t('machines.add.newThreadHere') }));
  expect(openNodeDialog).toHaveBeenCalledExactlyOnceWith({ type: 'new-thread', parent: live.place, environment: 'env-1', agent: 'agent-1', provider: 'prov-9' });
});

it('offers the press beside the line when the system has not registered the sign-in after ten seconds', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    const { client } = open();
    await show();
    await announce(client, machine(false));
    await changed(client, machine(true, { harnesses: [claudeSaid], agents: [profile as never] }));
    const dialog = screen.getByRole('dialog');
    expect(await within(dialog).findByText(i18n.t('machines.add.signInMaking'))).toBeVisible();
    expect(within(dialog).queryByRole('button', { name: i18n.t('machines.add.useSignIn') })).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(SIGN_IN_OVERDUE_MS + 50); });
    // Nothing waits for ever: the person can ask for the same registration, and start a thread.
    expect(within(dialog).getByRole('button', { name: i18n.t('machines.add.useSignIn') })).toBeVisible();
    expect(within(dialog).queryByText(i18n.t('machines.add.signInMaking'))).toBeNull();
    expect(within(dialog).getByRole('button', { name: i18n.t('machines.add.newThreadHere') })).toBeVisible();
  } finally { vi.useRealTimers(); }
});

it('goes on from a receipt without content for the environment, the profile and the provider it made, and shows no acceptance banner', async () => {
  vi.mocked(registerEnvironment).mockReset().mockRejectedValue(new ReceiptAcknowledged({ projection: 'receipt', environment_id: 'env-9', revision: 1 }, 200, ''));
  vi.mocked(registerAgent).mockReset().mockRejectedValue(new ReceiptAcknowledged({ projection: 'receipt', agent_id: 'agent-1' }, 200, ''));
  vi.mocked(registerProvider).mockReset().mockRejectedValue(new ReceiptAcknowledged({ projection: 'receipt', provider_id: 'prov-1', revision: 1 }, 200, ''));
  // The provider as it was made, then as the system left it once it had asked the program.
  vi.mocked(readProvider).mockReset().mockResolvedValueOnce({ id: 'prov-1', status: 'needs_setup', facts_at: null, facts: { credential: null } } as never)
    .mockResolvedValue({ id: 'prov-1', status: 'ready', facts_at: 'then', facts: { credential: { method: 'import' } } } as never);
  const { client } = open();
  client.setQueryData(agentKey('agent-1'), { id: 'agent-1', name: profile.name, harness_kind: 'claude-code' });
  await show();
  await announce(client, machine(false));
  await changed(client, machine(true));
  const dialog = screen.getByRole('dialog');
  // The environment is there, named from its receipt.
  expect(await within(dialog).findByRole('link', { name: 'build-vm · orch' })).toBeVisible();
  await waitFor(() => expect(registerAgent).toHaveBeenCalledTimes(1));
  await changed(client, { ...machine(true), revision: 2, agents: [profile as never] });
  await userEvent.click(await within(dialog).findByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  expect(await within(dialog).findByText(i18n.t('machines.add.signedIn', { program: 'Claude Code 2.1.9', machine: 'build-vm' }), { exact: false }, { timeout: SIGN_IN_OVERDUE_MS })).toBeVisible();
  expect(within(dialog).queryByText(i18n.t('ui.receipt.title'))).toBeNull();
  expect(within(dialog).queryByText(i18n.t('ui.receipt.accepted'))).toBeNull();
  expect(within(dialog).getByRole('button', { name: i18n.t('machines.add.newThreadHere') })).toBeVisible();
});

/** The same lines on the machine's page: from the same hook, and with nothing registered by the page itself. */
function Page() {
  const first = useFirstPrograms('new-machine', true, true, '', false);
  return <FirstProgramsLines machineName="build-vm" first={first} />;
}
function showPage(row: Machine) {
  const client = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false }, mutations: { retry: false } } });
  clients.push(client);
  client.setQueryData(machineKey('new-machine'), row);
  render(<QueryClientProvider client={client}><TooltipProvider overflow={false}><Page /></TooltipProvider></QueryClientProvider>);
  return client;
}

it('says on the machine\'s page that a program is signed in, with the press only where no provider was made', async () => {
  showPage(machine(true, { harnesses: [claudeSaid], agents: [profile as never] }));
  expect(await screen.findByText(i18n.t('machines.add.signedIn', { program: 'Claude Code 2.1.9', machine: 'build-vm' }))).toBeVisible();
  // A provider that was deleted is not made again by itself: the page offers it.
  expect(screen.queryByText(i18n.t('machines.add.signInMaking'))).toBeNull();
  await userEvent.click(screen.getByRole('button', { name: i18n.t('machines.add.useSignIn') }));
  await waitFor(() => expect(registerProvider).toHaveBeenCalledTimes(1));
  expect(registerAgent).not.toHaveBeenCalled();
});

it('says on the machine\'s page that the provider is there, with no act', async () => {
  showPage(machine(true, { harnesses: [claudeSaid], agents: [profile as never], providers: [{ id: 'prov-9', kind: 'subscription', harness_kind: 'claude-code', status: 'ready' } as never] }));
  expect(await screen.findByText(i18n.t('machines.add.signedIn', { program: 'Claude Code 2.1.9', machine: 'build-vm' }))).toBeVisible();
  expect(screen.queryByRole('button')).toBeNull();
});

it('keeps the press for a program whose adapter cannot say, on the machine\'s page as in the dialog', async () => {
  showPage(machine(true, { agents: [profile as never] }));
  expect(await screen.findByRole('button', { name: i18n.t('machines.add.useSignIn') })).toBeVisible();
  expect(screen.queryByText(i18n.t('machines.add.signInMaking'))).toBeNull();
});

it('makes no profile from the machine\'s page', async () => {
  showPage(machine(true, { harnesses: [claudeSaid] }));
  expect(await screen.findByText(i18n.t('machines.add.programFound', { program: 'Claude Code 2.1.9' }))).toBeVisible();
  expect(registerAgent).not.toHaveBeenCalled();
});

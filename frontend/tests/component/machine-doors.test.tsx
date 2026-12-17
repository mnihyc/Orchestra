/** A computer's own doors for Orch: the installer's flag is offered, on for a person's own computer, and a door the machine shuts is told as shut. */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';

import type * as GatewayApi from '@/api/gateways';
import type * as ResourcesApi from '@/api/resources';
import { createMachineToken } from '@/api/resources';
import { machineShuts, noFilesReason, ShutDoorNote, shutToOrch, shutWords } from '@/features/files/machineDoors';
import type { HomePickerProps } from '@/features/resources/HomePicker';
import { AddMachineDialog, commandFor } from '@/features/resources/machines/Enrollment';
import type { EnrollmentToken, Environment, Host, Machine } from '@/generated/api-types';
import { i18n } from '@/i18n';
import { show, skipOverflowFallback } from './support';

skipOverflowFallback();

const homes = vi.hoisted(() => ({ choices: [{ id: 'me', label: 'ada', personal: true }] as { id: string; label: string; personal?: boolean }[] }));
vi.mock('@/api/gateways', async (load) => ({ ...await load<typeof GatewayApi>(),
  gatewayCatalogueQuery: { queryKey: ['doors-gateway-catalogue'], queryFn: () => Promise.resolve({ revision: 'fixture', gateways: [] }) } }));
vi.mock('@/features/help/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), useHelpOpener: () => vi.fn() }));
vi.mock('@/features/help/Hint', () => ({ Hint: () => null }));
vi.mock('@tanstack/react-router', async (loadOriginal) => ({ ...await loadOriginal<object>(), useNavigate: () => vi.fn(), Link: ({ children }: { children: ReactNode }) => <a href="#enrolled">{children}</a> }));
vi.mock('@/features/resources/HomePicker', () => ({ useHomeChoices: () => ({ choices: homes.choices }),
  HomePicker: ({ value, onChange }: Pick<HomePickerProps, 'value' | 'onChange'>) => <select aria-label="Home" value={value} onChange={(event) => onChange(event.target.value)}>{homes.choices.map((choice) => <option key={choice.id} value={choice.id}>{choice.label}</option>)}</select> }));
vi.mock('@/api/resources', async (load) => ({ ...await load<typeof ResourcesApi>(),
  createMachineToken: vi.fn(),
  machineEnrollmentInfoQuery: { queryKey: ['doors-enrollment-info'], queryFn: () => Promise.resolve({ secure: true, public_url: 'https://orch.example' }) },
  machinesQuery: { queryKey: ['doors-machines'], queryFn: (): Promise<Machine[]> => Promise.resolve([]) },
  hostsQuery: () => ({ queryKey: ['doors-hosts'], queryFn: (): Promise<Host[]> => Promise.resolve([]) }) }));

const token = (command: string): EnrollmentToken => ({ token: 'oenr_component.pin', expires_at: new Date(Date.now() + 600_000).toISOString(), commands: { linux: command, macos: command, windows: command } });
beforeEach(() => {
  vi.clearAllMocks();
  homes.choices = [{ id: 'me', label: 'ada', personal: true }];
  vi.mocked(createMachineToken).mockResolvedValue(token('install.sh --roles environment'));
});

async function showCommand(): Promise<void> {
  const button = screen.getByRole('button', { name: i18n.t('machineInstallation.showCommand') });
  await waitFor(() => expect(button).toBeEnabled());
  await userEvent.click(button);
}

it('names the installer flag only for the doors that are opened, in both shells', () => {
  const made = token('install.sh');
  const options = { foreground: false, instance: '', node: false };
  expect(commandFor(made, 'linux', { ...options, doors: { files: true, terminal: true } })).toBe('install.sh --doors files,terminal');
  expect(commandFor(made, 'linux', { ...options, doors: { files: false, terminal: true } })).toBe('install.sh --doors terminal');
  expect(commandFor(made, 'windows', { ...options, doors: { files: true, terminal: false } })).toBe('install.sh -Doors files');
  expect(commandFor(made, 'linux', { ...options, doors: { files: false, terminal: false } })).toBe('install.sh');
});

it('names the installer flag of the directories only where the whole home is allowed', () => {
  const made = token('install.sh');
  const options = { foreground: false, instance: '', node: false };
  expect(commandFor(made, 'linux', { ...options, home: true })).toBe('install.sh --folders home');
  expect(commandFor(made, 'windows', { ...options, home: true })).toBe('install.sh -Folders home');
  expect(commandFor(made, 'linux', { ...options, home: false })).toBe('install.sh');
  expect(commandFor(made, 'linux', { ...options, node: true, home: true })).toBe('install.sh');
});

it("offers the whole home as the directories on a person's own computer, the folder alone for an organisation's", async () => {
  const own = show(<AddMachineDialog onClose={vi.fn()} />);
  const folders = await screen.findByRole('switch', { name: 'Folders: Home' });
  expect(folders).toBeChecked();
  await showCommand();
  expect(await screen.findByText(/--folders home/u)).toBeVisible();
  await userEvent.click(folders);
  expect(await screen.findByRole('switch', { name: 'Folders: this folder only' })).not.toBeChecked();
  await waitFor(() => expect(screen.queryByText(/--folders home/u)).toBeNull());
  own.unmount();
  homes.choices = [{ id: 'org', label: 'Acme' }];
  show(<AddMachineDialog onClose={vi.fn()} />);
  expect(await screen.findByRole('switch', { name: 'Folders: this folder only' })).not.toBeChecked();
});

it("offers both doors on for a person's own computer and off for a machine of an organisation", async () => {
  show(<AddMachineDialog onClose={vi.fn()} />);
  const files = await screen.findByRole('switch', { name: 'File changes from Orch' });
  const terminal = screen.getByRole('switch', { name: 'Terminals from Orch' });
  expect(files).toBeChecked();
  expect(terminal).toBeChecked();
  await showCommand();
  expect(await screen.findByText(/--doors files,terminal/u)).toBeVisible();
  // One door shut again by the person: the command names the other.
  await userEvent.click(files);
  expect(files).not.toBeChecked();
  expect(await screen.findByText(/--doors terminal(?!,)/u)).toBeVisible();
});

it('leaves the doors off for a machine added to an organisation', async () => {
  homes.choices = [{ id: 'org', label: 'Acme' }];
  show(<AddMachineDialog onClose={vi.fn()} />);
  expect(await screen.findByRole('switch', { name: 'File changes from Orch' })).not.toBeChecked();
  expect(screen.getByRole('switch', { name: 'Terminals from Orch' })).not.toBeChecked();
});

const environment = (policy: Record<string, unknown> | undefined, manage = true): Environment => ({
  name: 'orch', remote_write: false, terminal: false, machine: { name: 'laptop' },
  access: { permissions: manage ? ['environment.manage'] : [] }, facts: policy === undefined ? {} : { machine_policy: policy } }) as unknown as Environment;
const shut = { 'environment.remote_write': false, 'environment.terminal': false, handed_over: [] };

it('tells a door the machine shuts, with the machine command for whoever manages the environment', () => {
  const t = i18n.t.bind(i18n);
  expect(machineShuts(environment(shut), 'files')?.command).toBe('orch-connector policy set environment.remote_write true');
  expect(shutToOrch(environment(shut), 'terminal')).toBe(true);
  expect(noFilesReason(t, environment(shut))).toBe('laptop takes no files from Orch. Allow it on laptop: orch-connector policy set environment.remote_write true');
  expect(noFilesReason(t, environment(shut, false))).toBe('laptop takes no files from Orch.');
  expect(shutWords(t, environment(shut), 'terminal')).toContain('orch-connector policy set environment.terminal true');
});

it('draws the command of a shut door in the command box with its copy act', () => {
  show(<ShutDoorNote environment={environment(shut)} door="files" />);
  const note = document.querySelector<HTMLElement>('[data-machine-door="files"]')!;
  expect(note).toHaveTextContent('laptop takes no files from Orch. Allow it on laptop:');
  expect(note.querySelector('code')).toHaveTextContent('orch-connector policy set environment.remote_write true');
  expect(within(note).getByRole('button', { name: 'Copy the command' })).toBeVisible();
});

it('does not call a switch of the environment a shut machine, nor a door the machine handed to Orch', () => {
  const t = i18n.t.bind(i18n);
  expect(machineShuts(environment(undefined), 'files')).toBeNull();
  expect(machineShuts(environment({ ...shut, 'environment.remote_write': true }), 'files')).toBeNull();
  expect(shutToOrch(environment({ ...shut, handed_over: ['environment.remote_write'] }), 'files')).toBe(false);
  expect(noFilesReason(t, { ...environment(shut), remote_write: true })).toBeNull();
});

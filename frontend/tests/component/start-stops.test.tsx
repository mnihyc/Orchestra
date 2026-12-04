/** What would stop the first message is said before Create, each stop with its one act: tool access the environment cannot
 * enforce (the machine's own report, one choice, kept for the next threads there), a folder that is not there where the machine
 * takes no writes, and an environment the person may use but not manage. */
import { act, cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { ApiError, client } from '@/api/client';
import { meStateKey } from '@/api/personal';
import type { Resolved } from '@/features/start/choices';
import { useStartStops } from '@/features/start/StartStops';

import { show, skipOverflowFallback } from './support';

skipOverflowFallback();

const state = vi.hoisted(() => ({
  environment: {}, settings: [] as object[], saved: vi.fn<(key: string, value: unknown) => Promise<void>>(), stat: vi.fn<(path: string) => Promise<unknown>>(),
}));
vi.mock('@/api/environments', async (original) => ({ ...await original<object>(), environmentQuery: (id: string) => ({ queryKey: ['stops-environment', id], queryFn: () => Promise.resolve(state.environment) }) }));
vi.mock('@/api/settings', async (original) => ({ ...await original<object>(), settingsQuery: (id: string) => ({ queryKey: ['stops-settings', id], queryFn: () => Promise.resolve(state.settings) }) }));
vi.mock('@/api/personal', async (original) => ({ ...await original<object>(), setMeState: (key: string, value: unknown) => state.saved(key, value) }));
vi.mock('@/api/workspace', async (original) => ({ ...await original<object>(), statFile: (_door: unknown, path: string) => state.stat(path) }));

const OWNER = { id: 'u1', display_name: 'Ada Lovelace' };
const environment = (more: Record<string, unknown> = {}) => ({
  id: 'e1', name: 'Lab workspace', owner: OWNER, remote_write: true, machine: { id: 'm1', name: 'walk-lab' }, access: { permissions: ['environment.use', 'environment.manage'] },
  sandbox_readiness: { sandbox: { ready: false, requested: 'workspace', widest: 'open', source: 'default', machine_limit: 'open', template_limit: null, executor: 'orch-exec',
    enforceable: ['open'], agent_modes: [], reason: 'bubblewrap is not installed on walk-lab' } },
  ...more,
});
const resolved = { fresh: false, environment: { environment: { id: 'e1' } }, arrangement: 'separated', arrangements: [{ type: 'separated', entry: { executor: 'orch-exec' } }] } as unknown as Resolved;
const place = [{ key: 'sandbox.mode', value: 'workspace', source: { scope: 'topic', node: { name: 'Landing page' } } }];
const builtIn = [{ key: 'sandbox.mode', value: 'workspace', source: { scope: 'environment', node: null } }];
const found = () => Promise.resolve({ type: 'dir' });
const missing = () => Promise.reject(new ApiError({ type: 'orch:error:not_found', code: 'not_found', status: 404, title: 'Not found', detail: 'no', request_id: 'x' }, null));

function Probe({ directory = '', onDirectory = () => undefined }: { directory?: string; onDirectory?: (value: string) => void }) {
  const stops = useStartStops({ parentId: 'topic', resolved, directory, onDirectory, onLeave: () => undefined, enabled: true });
  return <div><div data-testid="blocking" data-words={stops.blocking ?? ''}>{stops.blocking === null ? 'none' : 'blocked'}</div><div data-testid="tool">{stops.toolAccess ?? 'none'}</div>{stops.view}</div>;
}
function Starter(props: { directory?: string }) { const [directory, setDirectory] = useState(props.directory ?? ''); return <Probe directory={directory} onDirectory={setDirectory} />; }
const draw = (ui: React.ReactElement, kept?: unknown) => {
  const queries = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queries.setQueryData(meStateKey, kept ?? {});
  return show(ui, queries);
};

beforeEach(() => {
  vi.clearAllMocks();
  state.environment = environment(); state.settings = place; state.saved.mockResolvedValue(); state.stat.mockImplementation(found);
  client.session.setState({ status: 'signed_in', userId: 'starter' });
});
afterEach(() => { act(() => client.session.setState({ status: 'signed_out', userId: null })); cleanup(); });

it('says before Create that tool access cannot be enforced, as the machine reports it, and starts the thread with the one choice, kept for the next', async () => {
  const user = userEvent.setup();
  draw(<Probe />);
  const line = await screen.findByText(/bubblewrap is not installed on walk-lab/);
  expect(line).toHaveTextContent('Tool access “Workspace” is set for Landing page and cannot be enforced on walk-lab: bubblewrap is not installed on walk-lab.');
  expect(screen.getByTestId('blocking')).toHaveTextContent('blocked');
  await user.click(screen.getByRole('button', { name: 'Use Full access here' }));
  expect(await screen.findByText('Tool access: Full access on walk-lab')).toBeVisible();
  expect(screen.getByTestId('tool')).toHaveTextContent('open');
  expect(screen.getByTestId('blocking')).toHaveTextContent('none');
  expect(state.saved).toHaveBeenCalledWith('interface', { tool_access: { e1: 'open' } });
  // The choice is the person's to take back.
  await user.click(screen.getByRole('button', { name: 'Undo' }));
  expect(await screen.findByRole('button', { name: 'Use Full access here' })).toBeVisible();
  expect(state.saved).toHaveBeenLastCalledWith('interface', { tool_access: {} });
});

it('does not ask again in an environment where the person chose it before', async () => {
  draw(<Probe />, { interface: { tool_access: { e1: 'open' } } });
  expect(await screen.findByText('Tool access: Full access on walk-lab')).toBeVisible();
  expect(screen.getByTestId('tool')).toHaveTextContent('open');
  expect(screen.getByTestId('blocking')).toHaveTextContent('none');
  expect(screen.queryByRole('button', { name: 'Use Full access here' })).toBeNull();
});

it('says what is known where the machine gives no cause', async () => {
  state.settings = [{ key: 'sandbox.mode', value: 'workspace', source: { scope: 'org', node: { name: 'Acme' } } }];
  state.environment = environment({ sandbox_readiness: { sandbox: { ready: false, requested: 'workspace', widest: 'open', source: 'default', machine_limit: 'open', template_limit: null, executor: 'codex-exec-server', enforceable: ['open'], agent_modes: [], reason: null } } });
  draw(<Probe />);
  expect(await screen.findByText(/No tool set offered on walk-lab enforces it/)).toBeVisible();
  expect(screen.getByRole('button', { name: 'Use Full access here' })).toBeVisible();
});

it('does not stop a thread whose tool access nobody set: it takes the strictest level the machine can enforce', async () => {
  state.settings = builtIn;
  draw(<Probe />);
  await waitFor(() => expect(screen.getByTestId('blocking')).toHaveTextContent('none'));
  expect(document.querySelector('[data-start-stops]')).toBeNull();
  expect(screen.getByTestId('tool')).toHaveTextContent('none');
});

it('says nothing where the tool access can be enforced', async () => {
  state.settings = [{ key: 'sandbox.mode', value: 'open', source: { scope: 'topic', node: { name: 'Landing page' } } }];
  draw(<Probe />);
  await waitFor(() => expect(screen.getByTestId('blocking')).toHaveTextContent('none'));
  expect(document.querySelector('[data-start-stops]')).toBeNull();
});

it('says a folder that is not there cannot be made where the machine takes no writes, and offers the environment’s own folder', async () => {
  state.settings = [{ key: 'sandbox.mode', value: 'open', source: { scope: 'topic', node: { name: 'Landing page' } } }];
  state.environment = environment({ remote_write: false });
  state.stat.mockImplementation(missing);
  const user = userEvent.setup();
  draw(<Starter directory="new-dir" />);
  expect(await screen.findByText('new-dir is not in Lab workspace, and walk-lab does not accept writes from Orch.', {}, { timeout: 3000 })).toBeVisible();
  expect(screen.getByRole('link', { name: 'Allow writes on walk-lab' })).toHaveAttribute('href', '/resources/machines/m1?tab=policy');
  expect(screen.getByTestId('blocking')).toHaveAttribute('data-words', expect.stringContaining('does not accept writes'));
  await user.click(screen.getByRole('button', { name: 'Work in the Lab workspace folder' }));
  await waitFor(() => expect(document.querySelector('[data-start-stops]')).toBeNull());
  expect(screen.getByTestId('blocking')).toHaveTextContent('none');
});

it('names whom to ask before Create where a folder must be made in an environment the person may use but not manage', async () => {
  state.settings = [{ key: 'sandbox.mode', value: 'open', source: { scope: 'topic', node: { name: 'Landing page' } } }];
  state.environment = environment({ access: { permissions: ['environment.use'] } });
  state.stat.mockImplementation(missing);
  draw(<Starter directory="new-dir" />);
  expect(await screen.findByText(/Ask Ada Lovelace, who owns it/, {}, { timeout: 3000 })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Work in the Lab workspace folder' })).toBeVisible();
  expect(screen.getByTestId('blocking')).toHaveAttribute('data-words', expect.stringContaining('Ada Lovelace'));
});

it('says nothing of a folder that is there', async () => {
  state.settings = [{ key: 'sandbox.mode', value: 'open', source: { scope: 'topic', node: { name: 'Landing page' } } }];
  state.environment = environment({ remote_write: false, access: { permissions: ['environment.use'] } });
  draw(<Probe directory="web" />);
  await waitFor(() => expect(state.stat).toHaveBeenCalledWith('web'), { timeout: 3000 });
  expect(screen.getByTestId('blocking')).toHaveTextContent('none');
  expect(document.querySelector('[data-start-stops]')).toBeNull();
});

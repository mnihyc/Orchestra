/** What a change of skills, MCP servers, mounts or the template reaches below a place, and when: in "Where it applies" and beside the saved value, from the one reach read. */
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { SettingLanding, SettingReachDetails, mcpSwitchedOff } from '@/features/settings/Reach';
import type { ResourceApplicationGroup, SettingReach } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { show } from './support';

const calls = vi.hoisted(() => ({ read: vi.fn<(path: string) => Promise<{ data: SettingReach; response: Response }>>(), change: vi.fn<(target: unknown, options: unknown) => void>() }));
vi.mock('@/api/client', async (load) => ({ ...await load<object>(), api: { GET: calls.read } }));
vi.mock('@/features/change/target', async (load) => ({ ...await load<object>(), openChange: calls.change }));
vi.mock('@/features/chat/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), useOpenPath: () => vi.fn() }));
vi.mock('@/features/help/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), useHelpOpener: () => vi.fn() }));

const target = { kind: 'node', id: 'research' } as const;
const group = (when: ResourceApplicationGroup['when'], kind: ResourceApplicationGroup['object_kind'], count: number, rest: Partial<ResourceApplicationGroup> = {}): ResourceApplicationGroup => ({
  when, object_kind: kind, count, visible: [], hidden: count, apply: null, apply_targets: [], ...rest,
});
const reach = (applications: ResourceApplicationGroup[], elsewhere: SettingReach['elsewhere'] = []): SettingReach => ({ applies: { orgs: 0, projects: 0, topics: 1, threads: 3 }, overrides: { items: [], next_cursor: null }, applications, elsewhere });
const reply = (data: SettingReach) => ({ data, response: new Response(null, { status: 200 }) });
const running = group('updated', 'environment', 2, {
  visible: [{ object: { kind: 'environment', id: 'env-1' }, name: 'Walk lab', relation: 'attachment', until: null }], hidden: 1,
  apply: 'update', apply_targets: [{ kind: 'environment', id: 'env-1' }],
});

beforeEach(async () => { await setLocale('en'); vi.clearAllMocks(); });
afterEach(async () => { await setLocale('en'); });

it.each(['en', 'zh-CN'] as const)('says in "Where it applies" which threads take a skills change at their next turn, counting the threads nobody names, in %s', async (locale) => {
  await setLocale(locale);
  calls.read.mockResolvedValue(reply(reach([group('before_next_turn', 'thread', 5)])));
  show(<SettingReachDetails target={target} def={{ key: 'agents.skills', class: 'parameter' }} snapshot="skills" />);
  expect(await screen.findByText(i18n.t('resourceImpact.application.nextTurnThreads', { count: 5, number: 5 }))).toBeVisible();
  expect(calls.read).toHaveBeenCalledOnce();
});

it('offers the existing Update act for the running environments that keep their mounts, and no act for the threads', async () => {
  calls.read.mockResolvedValue(reply(reach([group('before_next_turn', 'thread', 3), running])));
  const user = userEvent.setup();
  show(<SettingReachDetails target={target} def={{ key: 'env.mounts', class: 'parameter' }} snapshot="mounts" />);
  const line = await screen.findByText(i18n.t('resourceImpact.application.updatedEnvironments', { count: 2, number: 2 }));
  expect(line).toBeVisible();
  const update = screen.getByRole('button', { name: i18n.t('change.env.menu.update') });
  expect(screen.getAllByRole('button', { name: i18n.t('change.env.menu.update') })).toHaveLength(1);
  await user.click(update);
  expect(calls.change).toHaveBeenCalledWith({ kind: 'environments', ids: ['env-1'] }, { kind: 'update' });
});

it('says a template reaches only new environments and counts the existing ones that keep theirs', async () => {
  calls.read.mockResolvedValue(reply(reach([group('when_made', 'environment', 4)])));
  show(<SettingReachDetails target={target} def={{ key: 'env.template_id', class: 'parameter' }} snapshot="template" />);
  expect(await screen.findByText(i18n.t('resourceImpact.application.madeEnvironments', { count: 4, number: 4 }))).toBeVisible();
  expect(screen.queryByRole('button', { name: i18n.t('change.env.menu.update') })).toBeNull();
});

it('draws a saved value\'s line from the same read, side by side, and only for the settings that wait for the work below', async () => {
  calls.read.mockResolvedValue(reply(reach([group('before_next_turn', 'thread', 3), running])));
  show(<div role="status"><SettingLanding target={target} def={{ key: 'env.mounts' }} snapshot="saved" /></div>);
  const status = screen.getByRole('status');
  expect(await within(status).findByText(i18n.t('resourceImpact.application.nextTurnThreads', { count: 3, number: 3 }))).toBeVisible();
  expect(within(status).getByText(i18n.t('resourceImpact.application.updatedEnvironments', { count: 2, number: 2 }))).toBeVisible();
  expect(calls.read).toHaveBeenCalledOnce();
});

it('asks nothing for a setting whose change waits for nobody', async () => {
  show(<div role="status"><SettingLanding target={target} def={{ key: 'env.idle_stop_minutes' }} snapshot="saved" /></div>);
  await screen.findByRole('status');
  expect(calls.read).not.toHaveBeenCalled();
  expect(screen.getByRole('status')).toBeEmptyDOMElement();
});

it('says calls are refused now only for a server that was switched off', async () => {
  calls.read.mockResolvedValue(reply(reach([group('now', 'thread', 3), group('before_next_turn', 'thread', 3)])));
  show(<div role="status"><SettingLanding off target={target} def={{ key: 'mcp.enabled' }} snapshot="off" /></div>);
  expect(await screen.findByText(i18n.t('resourceImpact.application.nowThreads', { count: 3, number: 3 }))).toBeVisible();
  expect(screen.getByText(i18n.t('resourceImpact.application.nextTurnThreads', { count: 3, number: 3 }))).toBeVisible();
});

it('reads a switch-off from the entries a save turned to false', () => {
  expect(mcpSwitchedOff({ a: true }, { a: false })).toBe(true);
  expect(mcpSwitchedOff(undefined, { a: false })).toBe(true);
  expect(mcpSwitchedOff({ a: false }, { a: false })).toBe(false);
  expect(mcpSwitchedOff({ a: false }, { a: true })).toBe(false);
  expect(mcpSwitchedOff({ a: true }, null)).toBe(false);
  expect(mcpSwitchedOff(null, undefined)).toBe(false);
});

const web = { id: 'web', kind: 'project', name: 'Web', redacted: false, thread_display: null } as const;
const secret = { id: 'secret', kind: 'topic', name: null, redacted: true, thread_display: null } as const;

it.each(['en', 'zh-CN'] as const)('says where the environments this place\'s threads run in take mounts from, linked to that place\'s Defaults, in "Where it applies" and beside the saved value, in %s', async (locale) => {
  await setLocale(locale);
  calls.read.mockResolvedValue(reply(reach([], [{ from: web, environments: 2 }])));
  show(<div role="status"><SettingLanding target={target} def={{ key: 'env.mounts' }} snapshot="saved" /></div>);
  const status = screen.getByRole('status');
  const link = await within(status).findByRole('link', { name: 'Web' });
  expect(link).toHaveAttribute('href', '/project/web/settings?section=defaults&setting=env.mounts');
  expect(status).toHaveTextContent(i18n.t('settings.reach.elsewhereMounts', { count: 2, number: 2, interpolation: { skipOnVariables: false } }).replace('<place/>', 'Web'));
  expect(within(status).queryByRole('button', { name: i18n.t('change.env.menu.update') })).toBeNull();
});

it.each(['en', 'zh-CN'] as const)('says the same of MCP servers in the details, and names a place the reader may not see as a place they cannot see, in %s', async (locale) => {
  await setLocale(locale);
  calls.read.mockResolvedValue(reply(reach([group('before_next_turn', 'thread', 1)], [{ from: web, environments: 1 }, { from: secret, environments: 3 }])));
  show(<SettingReachDetails target={target} def={{ key: 'mcp.enabled', class: 'parameter' }} snapshot="mcp" />);
  const details = await screen.findByRole('region', { name: i18n.t('settings.reach.label') });
  expect(await within(details).findByRole('link', { name: 'Web' })).toBeVisible();
  expect(details).toHaveTextContent(i18n.t('settings.reach.elsewhereMcp', { count: 1, number: 1 }).replace('<place/>', 'Web'));
  // The home is a place in the sentence, said in the words the app has for a place the reader cannot see, and is no link.
  expect(details).toHaveTextContent(i18n.t('settings.reach.elsewhereMcp', { count: 3, number: 3 }).replace('<place/>', i18n.t('access.place.hidden')));
  expect(details).not.toHaveTextContent(i18n.t('settings.compact.hiddenSource'));
  expect(within(details).getAllByRole('link')).toHaveLength(1);
});

it.each(['en', 'zh-CN'] as const)('says the same of mounts beside the saved value when the home is a place the reader cannot see, in %s', async (locale) => {
  await setLocale(locale);
  calls.read.mockResolvedValue(reply(reach([], [{ from: secret, environments: 1 }])));
  show(<div role="status"><SettingLanding target={target} def={{ key: 'env.mounts' }} snapshot="hidden" /></div>);
  const status = screen.getByRole('status');
  await within(status).findByText(i18n.t('access.place.hidden'), { exact: false });
  expect(status).toHaveTextContent(i18n.t('settings.reach.elsewhereMounts', { count: 1, number: 1 }).replace('<place/>', i18n.t('access.place.hidden')));
  expect(status).not.toHaveTextContent(i18n.t('settings.compact.hiddenSource'));
  expect(within(status).queryByRole('link')).toBeNull();
});

it('says nothing of environments homed elsewhere when there are none', async () => {
  calls.read.mockResolvedValue(reply(reach([running])));
  show(<div role="status"><SettingLanding target={target} def={{ key: 'env.mounts' }} snapshot="saved" /></div>);
  await within(screen.getByRole('status')).findByText(i18n.t('resourceImpact.application.updatedEnvironments', { count: 2, number: 2 }));
  expect(screen.getByRole('status')).not.toHaveTextContent(i18n.t('settings.reach.elsewhereMounts', { count: 1, number: 1 }).split('<place/>')[0] ?? '');
});

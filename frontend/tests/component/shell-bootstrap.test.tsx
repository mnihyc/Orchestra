/** One shell aggregate satisfies its existing readers before they mount. */
import type * as LiveModule from '@/realtime/live';
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { screen } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { clearSignInLanding, expectSignInLanding, landingFor } from '@/api/landingOpening';
import type { HtmlReads } from '@/api/htmlReads';
import { adminModeQuery } from '@/api/adminMode';
import { permissionsKey, permissionsQuery } from '@/api/access';
import { notificationPrefsKey, notificationPrefsQuery, notifiersKey, notifiersQuery } from '@/api/notifications';
import { meQuery, metaKey } from '@/api/auth';
import { client } from '@/api/client';
import { ApiError } from '@/api/client';
import { act, fireEvent, waitFor } from '@testing-library/react';
import { Banners } from '@/shell/Banners';
import { i18n } from '@/i18n';
import { mark } from '@/lib/marks';
import type * as ClientModule from '@/api/client';
import { orgsQuery } from '@/api/nodes';
import { favoritesQuery, meStateKey, meStateQuery } from '@/api/personal';
import { queryClient as applicationQueries } from '@/api/query';
import { dispatchPersonalEvent, retirePersonalEvents } from '@/realtime/personalSource';
import { BASELINE_CHECK_AFTER_MS, ensureShellBootstrap, useShellBootstrap } from '@/shell/bootstrap';
import { useSelectedOrg } from '@/shell/org';
import { useChatStates } from '@/realtime/stores/chat';
import { useUserStore } from '@/realtime/stores/user';
import { useAttentionStore } from '@/features/navigation/attention';
import type { MeBootstrapReply } from '@/generated/api-types';
import { bootstrap } from '../doubles/bootstrap';
import { World } from '../doubles/world';
import { show } from './support';
import { Wire } from '../unit/continuation-fixtures';

const calls = vi.hoisted(() => ({ get: vi.fn<(path: string, options?: { signal?: AbortSignal }) => Promise<unknown>>(), admitted: vi.fn<(baseline?: boolean) => Promise<void>>(), joined: vi.fn<() => boolean>(), revision: vi.fn<typeof LiveModule.personalSourceRevision>() }));
vi.mock('@/realtime/live', async (original) => ({ ...await original<typeof LiveModule>(), ensurePersonalSource: calls.admitted, personalSourceJoined: calls.joined, personalSourceRevision: calls.revision }));
vi.mock('@/api/client', async (original) => {
  const actual = await original<typeof ClientModule>();
  return { ...actual, api: { ...actual.api, GET: calls.get }, ok: (request: Promise<unknown>) => request };
});
let data: MeBootstrapReply;
beforeEach(async () => {
  mark('start/script');
  const world = new World();
  const reader = world.people.get('ada');
  if (reader === undefined) throw new Error('Missing Ada fixture');
  data = await bootstrap(world, reader);
  calls.get.mockReset();
  calls.get.mockResolvedValue(data);
  calls.admitted.mockReset().mockResolvedValue();
  calls.joined.mockReset().mockReturnValue(false);
  calls.revision.mockReset().mockImplementation(() => data.personal_revision);
});
function Readers() {
  useQuery(permissionsQuery);
  useQuery(notificationPrefsQuery);
  useQuery(notifiersQuery);
  const person = useQuery(meQuery).data;
  const orgs = useQuery(orgsQuery).data;
  const favorites = useQuery(favoritesQuery).data;
  const state = useQuery(meStateQuery).data;
  const mode = useQuery(adminModeQuery).data;
  return <p>{person?.display_name} · {orgs?.length} · {favorites?.length} · {String(state !== undefined && mode !== undefined)}</p>;
}
function Gate() {
  const query = useShellBootstrap(data.person.id);
  return query.data === undefined ? <p>Loading</p> : <Readers />;
}
function paintContent() { mark('page/content', { user: data.person.id, reader: String(client.session.getState().readerVersion ?? 0) }); }
it.each(['shell', 'counters'] as const)('keeps one startup read through actual source admission when %s starts first', async (first) => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const wire = new Wire();
  vi.stubGlobal('WebSocket', function FakeWebSocket() { return wire; });
  const live = await vi.importActual<typeof LiveModule>('@/realtime/live');
  calls.admitted.mockImplementation(live.ensurePersonalSource);
  calls.joined.mockImplementation(live.personalSourceJoined);
  calls.revision.mockImplementation(live.personalSourceRevision);
  applicationQueries.clear();
  try {
    client.adopt({ user: data.person, access_token: 'synthetic-startup-token', access_expires_at: new Date(Date.now() + 900_000).toISOString() });
    const counter = first === 'counters' ? live.ensurePersonalSource() : Promise.resolve();
    const reading = ensureShellBootstrap(applicationQueries, data.person.id);
    await vi.waitFor(() => { expect(calls.get).toHaveBeenCalledOnce(); });
    wire.ready();
    const source = await wire.subscriptions.next();
    expect(source.feed).toBe('user');
    wire.say({ op: 'subscribed', id: source.id, feed: 'user', mode: 'delta', seq: data.personal_revision.inbox, personal_revision: data.personal_revision });
    await reading; await counter;
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 5);
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/bootstrap']);
  } finally {
    live.socket.stop(); live.feeds.clear(); retirePersonalEvents(); applicationQueries.clear();
    client.session.setState(session); vi.unstubAllGlobals(); vi.useRealTimers();
  }
});
it('keeps one bootstrap read when the joined live source has missed no personal change', async () => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReturnValueOnce(false).mockReturnValue(true);
  try {
    await ensureShellBootstrap(cache, data.person.id);
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 5);
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/bootstrap']);
  } finally { vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});
it.each(['current', 'behind'] as const)('opens Management from the landing and checks its shell only when its authority revision is behind (landing %s)', async (cut) => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReturnValueOnce(false).mockReturnValue(true);
  const revision = { ...data.personal_revision };
  if (cut === 'behind') revision.authority += 1;
  calls.revision.mockReturnValue(revision);
  calls.get.mockResolvedValueOnce({ shell: data, thread_id: null, thread: { status: 'omitted' } });
  calls.get.mockResolvedValue({ ...data, personal_revision: revision });
  expectSignInLanding(data.person.id);
  try {
    expect(await ensureShellBootstrap(cache, data.person.id)).toEqual(data);
    expect(cache.getQueryData(adminModeQuery.queryKey)).toEqual({ available: true, as_admin: false });
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/landing']);
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 5);
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(cut === 'behind' ? ['/me/landing', '/me/bootstrap'] : ['/me/landing']);
  } finally {
    clearSignInLanding(); vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session);
  }
});
it('takes the landing a document at the application\'s own address asked with its session, as that same read, once', async () => {
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  const later = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  const thread = '01a23685-e6ec-75b1-85bb-d812411d02bc';
  const page = window as Window & { __orchStartupReads?: Partial<HtmlReads> };
  page.__orchStartupReads = { shellRead: `/me/landing?thread=${thread}` };
  window.history.replaceState(null, '', '/');
  calls.get.mockResolvedValueOnce({ shell: data, thread_id: thread, thread: { status: 'omitted' } });
  try {
    expect(await ensureShellBootstrap(cache, data.person.id)).toEqual(data);
    const asked = () => calls.get.mock.calls.map(([path, options]) => [path, (options as { params?: { query?: unknown } } | undefined)?.params?.query]);
    expect(asked()).toEqual([['/me/landing', { thread }]]);
    // The address's own landing choice finds it there (`routes/index.tsx`).
    expect(landingFor(data.person.id, client.session.getState().readerVersion, thread)).toEqual({ status: 'omitted' });
    // Only the document's first shell: a later one is the shell alone.
    await ensureShellBootstrap(later, data.person.id);
    expect(asked()).toEqual([['/me/landing', { thread }], ['/me/bootstrap', undefined]]);
  } finally {
    delete page.__orchStartupReads; retirePersonalEvents(); cache.clear(); later.clear(); client.session.setState(session);
  }
});
it.each(['personal', 'inbox', 'meta', 'authority'] as const)('repairs a real gap in %s once without holding up the first content', async (member) => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReturnValueOnce(false).mockReturnValue(true);
  calls.revision.mockReturnValue({ ...data.personal_revision, [member]: data.personal_revision[member] + 1 });
  try {
    expect((await ensureShellBootstrap(cache, data.person.id)).person.id).toBe(data.person.id);
    expect(calls.get).toHaveBeenCalledOnce();
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS);
    await vi.waitFor(() => { expect(calls.get).toHaveBeenCalledTimes(2); });
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 5);
    expect(calls.get).toHaveBeenCalledTimes(2);
  } finally { vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});
it('uses a baseline newer than admission without another read and drops a former reader’s delayed join', async () => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReturnValueOnce(false).mockReturnValue(true);
  const earlier = data.personal_revision;
  data = { ...data, personal_revision: { personal: earlier.personal + 1, inbox: earlier.inbox + 1, meta: earlier.meta + 1, authority: earlier.authority + 1 } };
  calls.get.mockResolvedValue(data); calls.revision.mockReturnValue(earlier);
  try {
    await ensureShellBootstrap(cache, data.person.id); paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 5);
    expect(calls.get).toHaveBeenCalledOnce();
    cache.clear(); calls.get.mockClear();
    let joined!: () => void;
    calls.admitted.mockReturnValueOnce(new Promise<void>((resolve) => { joined = resolve; }));
    calls.joined.mockReturnValueOnce(false).mockReturnValue(true);
    calls.revision.mockReturnValue({ ...data.personal_revision, personal: data.personal_revision.personal + 1 });
    await ensureShellBootstrap(cache, data.person.id);
    client.session.setState({ userId: 'another-reader', readerVersion: (session.readerVersion ?? 0) + 1 });
    joined();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 5);
    expect(calls.get).toHaveBeenCalledOnce();
  } finally { vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});
it('loads the aggregate once, seeds all shell readers and leaves the Inbox page unloaded', async () => {
  const session = client.session.getState();
  const user = useUserStore.getState();
  const chats = useChatStates.getState();
  const selected = useSelectedOrg.getState();
  try {
    client.session.setState({ status: 'signed_in', userId: data.person.id });
    useUserStore.setState({ loaded: false, rows: new Map(), reachedEnd: false });
    // The application uses live freshness; a zero-stale test client would deliberately refetch seeded rows.
    const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
    const content = <QueryClientProvider client={cache}><Gate /></QueryClientProvider>;
    const view = show(content);
    expect(await screen.findByText(`${data.person.display_name} · ${data.orgs.length} · ${data.favorites.length} · true`)).toBeVisible();
    view.rerender(content);
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/bootstrap']);
    expect(cache.getQueryData(metaKey)).toEqual(data.meta);
    expect(data.permission_catalogue).toBeDefined();
    expect(cache.getQueryData(permissionsKey)).toEqual(data.permission_catalogue);
    expect(cache.getQueryData(notificationPrefsKey)).toEqual(data.notification_preferences);
    expect(cache.getQueryData(notifiersKey)).toEqual(data.notifier_catalogue);
    expect(useChatStates.getState().loaded).toBe(true);
    expect(useUserStore.getState().counters).toEqual({ unread: data.notification_summary.unread, approvalsPending: data.notification_summary.approvals_pending });
    expect(useUserStore.getState().loaded).toBe(false);
    expect(useUserStore.getState().rows.size).toBe(0);
    expect(useUserStore.getState().reachedEnd).toBe(false);
  } finally {
    client.session.setState(session);
    useUserStore.setState(user);
    useChatStates.setState(chats);
    useSelectedOrg.setState(selected);
  }
});

it('sends the first read beside the join of the person\'s own feed, and applies what was told meanwhile after it', async () => {
  const session = client.session.getState();
  // The feed never joins in this case: the read must not wait for it.
  calls.admitted.mockImplementation(() => new Promise<void>(() => undefined));
  let answer!: (value: unknown) => void;
  calls.get.mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  const told: boolean[] = [];
  try {
    const loader = ensureShellBootstrap(cache, data.person.id);
    await vi.waitFor(() => { expect(calls.get).toHaveBeenCalledOnce(); });
    expect(calls.admitted).toHaveBeenCalledWith(true);
    // Something told by the feed while the read is out is held until the read is in the cache.
    dispatchPersonalEvent(() => { told.push(cache.getQueryData(metaKey) !== undefined); });
    expect(told).toEqual([]);
    answer(data);
    const opened = await loader;
    expect(opened.person.id).toBe(data.person.id);
    expect(told).toEqual([true]);
    expect(await ensureShellBootstrap(cache, data.person.id)).toEqual(opened);
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/bootstrap']);
  } finally { retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});

it.each(['nothing was missed', 'a change was missed'] as const)('checks the first read once after the feed has joined: %s', async (case_) => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  // The first read is made before the feed has joined; by the check it has.
  calls.joined.mockReset().mockReturnValueOnce(false).mockReturnValue(true);
  if (case_ === 'a change was missed') calls.revision.mockReturnValue({ ...data.personal_revision, personal: data.personal_revision.personal + 1 });
  const later = { ...data, state: { ...data.state, starredElsewhere: 'a place starred on another device' } } as MeBootstrapReply;
  calls.get.mockReset().mockResolvedValueOnce(data).mockResolvedValueOnce(case_ === 'nothing was missed' ? data : later);
  try {
    await ensureShellBootstrap(cache, data.person.id);
    const held = cache.getQueryState(meStateKey)?.dataUpdateCount;
    expect(calls.get).toHaveBeenCalledOnce();
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS);
    const expected = case_ === 'nothing was missed' ? 1 : 2;
    await vi.waitFor(() => { expect(calls.get).toHaveBeenCalledTimes(expected); });
    if (case_ === 'nothing was missed') {
      await vi.advanceTimersByTimeAsync(0);
      // What was held already said everything the later read says: nothing was taken again.
      expect(cache.getQueryState(meStateKey)?.dataUpdateCount).toBe(held);
    } else await vi.waitFor(() => { expect(cache.getQueryData(meStateKey)).toEqual(later.state); });
    // A covered cut causes no check; a real gap repairs once.
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS * 4);
    expect(calls.get).toHaveBeenCalledTimes(expected);
  } finally { vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});

it.each(['notification preferences', 'public metadata', 'thread positions', 'subscriptions'])('repairs a missed change of %s after the personal feed joins', async (member) => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const attention = useAttentionStore.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReset().mockReturnValueOnce(false).mockReturnValue(true);
  calls.revision.mockReturnValue({ ...data.personal_revision, personal: data.personal_revision.personal + 1 });
  let later: MeBootstrapReply = data;
  if (member === 'notification preferences') {
    const prefs = data.notification_preferences;
    if (prefs === null || prefs === undefined) throw new Error('This bootstrap world must include notification preferences.');
    later = { ...data, notification_preferences: { ...prefs, revision: prefs.revision + 1, approvals_always: !prefs.approvals_always } };
  } else if (member === 'public metadata') later = { ...data, meta: { ...data.meta, name: 'Changed installation' } };
  else if (member === 'thread positions') later = { ...data, read_states: [{ thread_id: '01950000-0000-7000-8000-0000000000bb', last_read_seq: 17 }] };
  else later = { ...data, subscriptions: [{ node_id: '01950000-0000-7000-8000-0000000000bb', level: 'all', source: 'manual' }] };
  calls.get.mockReset().mockResolvedValueOnce(data).mockResolvedValueOnce(later);
  try {
    await ensureShellBootstrap(cache, data.person.id);
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS);
    await vi.waitFor(() => {
      expect(calls.get).toHaveBeenCalledTimes(2);
      expect(cache.getQueryData(metaKey)).toEqual(later.meta);
      expect(cache.getQueryData(notificationPrefsKey)).toEqual(later.notification_preferences);
      expect([...useAttentionStore.getState().read]).toEqual(later.read_states.map((row) => [row.thread_id, row.last_read_seq]));
      expect([...useAttentionStore.getState().levels]).toEqual(later.subscriptions.map((row) => [row.node_id, row.level]));
    });
  } finally { vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session); useAttentionStore.setState(attention); }
});

it('waits for the addressed content before sending the extra joined baseline check', async () => {
  vi.useFakeTimers();
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReset().mockReturnValueOnce(false).mockReturnValue(true);
  calls.revision.mockReturnValue({ ...data.personal_revision, meta: data.personal_revision.meta + 1 });
  try {
    await ensureShellBootstrap(cache, data.person.id);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(calls.get).toHaveBeenCalledOnce();
    paintContent();
    await vi.advanceTimersByTimeAsync(BASELINE_CHECK_AFTER_MS);
    await vi.waitFor(() => { expect(calls.get).toHaveBeenCalledTimes(2); });
  } finally { vi.useRealTimers(); retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});

it('shows a failed joined check and retries that account on the same healthy connection', async () => {
  const session = client.session.getState();
  const cache = new QueryClient({ defaultOptions: applicationQueries.getDefaultOptions() });
  client.session.setState({ status: 'signed_in', userId: data.person.id });
  calls.joined.mockReset().mockReturnValueOnce(false).mockReturnValue(true);
  calls.revision.mockReturnValue({ ...data.personal_revision, personal: data.personal_revision.personal + 1 });
  const later = { ...data, state: { ...data.state, changedInTheGap: true } };
  calls.get.mockReset().mockResolvedValueOnce(data).mockRejectedValueOnce(new ApiError({ type: 'orch:error:internal', code: 'internal', title: 'Unavailable', status: 500, detail: 'Try again later.', request_id: 'baseline-check' }, null)).mockResolvedValueOnce(later);
  try {
    await ensureShellBootstrap(cache, data.person.id);
    const view = show(<Banners />, cache);
    act(paintContent);
    await screen.findByRole('alert', undefined, { timeout: BASELINE_CHECK_AFTER_MS + 5_000 });
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/bootstrap', '/me/bootstrap']);
    fireEvent.click(screen.getByRole('button', { name: i18n.t('common.tryAgain') }));
    await waitFor(() => expect(cache.getQueryData(meStateKey)).toEqual(later.state));
    expect(calls.get.mock.calls.map(([path]) => path)).toEqual(['/me/bootstrap', '/me/bootstrap', '/me/bootstrap']);
    view.unmount();
  } finally { retirePersonalEvents(); cache.clear(); client.session.setState(session); }
});

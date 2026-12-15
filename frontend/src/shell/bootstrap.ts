/** One shell read primes the existing caches before any of its descendants can request them. */
import { queryIsCurrent, supersededRead } from '@/api/reads';
import { takeSignInLanding, takeSignInAnswer, holdLanding, rememberedThread, type SignInAnswer } from '@/api/landingOpening';
import { pageHtmlReads } from '@/api/htmlReads';
import { devicePlace } from '@/features/navigation/lastPlace';
import { READ_NOW } from '@/api/freshness';
import { type QueryClient, useQuery, useQueryClient } from '@tanstack/react-query';

import { adminModeKey } from '@/api/adminMode';
import { permissionsKey } from '@/api/access';
import { notificationPrefsKey, notifiersKey } from '@/api/notifications';
import { meKey, metaKey } from '@/api/auth';
import { outsideQuery } from '@/api/away';
import { chatStatesKey } from '@/api/chats';
import { applyChanges } from '@/api/acts';
import { api, client, ok } from '@/api/client';
import { capturePeopleHint, repairPeople } from '@/api/peopleChanges';
import { scheduledReads } from '@/api/readScheduler';
import { ensurePersonalSource, personalSourceJoined, personalSourceRevision } from '@/realtime/live';
import { holdPersonalEvents, personalBaselineReader } from '@/realtime/personalSource';
import { queryClient } from '@/api/query';
import { nodeKey, orgBySlugKey, orgsKey } from '@/api/nodes';
import { favoritesKey, meStateKey } from '@/api/personal';
import type { MeBootstrapReply, PersonalRevision } from '@/generated/api-types';
import { statesWriter, useChatStates } from '@/realtime/stores/chat';
import { useUserStore, userWriter } from '@/realtime/stores/user';
import { landingOrg, savedOrg } from '@/features/onboarding/state';
import { rememberedOrg, useSelectedOrg } from '@/shell/org';
import { attentionWriter, useAttentionStore } from '@/features/navigation/attention';
import { mark, whenContentShown } from '@/lib/marks';
import { setSystemName } from '@/lib/title';

export const shellBootstrapKey = (userId: string) => ['shell-bootstrap', userId] as const;

/**
 * How long after the person's own live feed has joined, and the browser has been idle, the first read of the shell is checked
 * once against the server (see `checkAfterJoin`). A default of the build: a later measurement may move it.
 */
export const BASELINE_CHECK_AFTER_MS = 1500;

export function hydrateShell(cache: QueryClient, data: MeBootstrapReply): void {
  // These small session-held records come from the aggregate and native acts/events. Opening a
  // panel later must not age them into independent startup reads; sign-out clears the client.
  for (const key of [meKey, meStateKey, orgsKey, adminModeKey, favoritesKey, chatStatesKey, outsideQuery().queryKey]) {
    cache.setQueryDefaults(key, { staleTime: Infinity, gcTime: Infinity });
  }
  setSystemName(data.meta.name);
  cache.setQueryData(meKey, data.person);
  cache.setQueryData(metaKey, data.meta);
  cache.setQueryData(meStateKey, data.state);
  cache.setQueryData(orgsKey, data.orgs);
  cache.setQueryData(adminModeKey, data.admin_mode);
  cache.setQueryData(favoritesKey, data.favorites);
  cache.setQueryData(chatStatesKey, data.chat_states);
  if (data.permission_catalogue !== undefined && data.permission_catalogue !== null) {
    cache.setQueryDefaults(permissionsKey, { staleTime: Infinity, gcTime: Infinity });
    cache.setQueryData(permissionsKey, data.permission_catalogue);
  }
  if (data.notifier_catalogue !== undefined && data.notifier_catalogue !== null) cache.setQueryData(notifiersKey, data.notifier_catalogue);
  if (data.notification_preferences !== undefined && data.notification_preferences !== null) cache.setQueryData(notificationPrefsKey, data.notification_preferences);
  const heldSummary = cache.getQueryData(outsideQuery().queryKey);
  cache.setQueryData(outsideQuery().queryKey, heldSummary !== undefined && heldSummary.seq > data.notification_summary.seq ? heldSummary : data.notification_summary);
  for (const org of data.orgs) {
    cache.setQueryData(orgBySlugKey(org.address), org);
    cache.setQueryData(nodeKey(org.id), org);
  }
  statesWriter.loaded(data.chat_states);
  attentionWriter.loadedAll(data.read_states, data.subscriptions);
  // A summary is not an empty, fully loaded Inbox. Preserve its paging state and rows.
  userWriter.apply([], data.notification_summary.seq < useUserStore.getState().lastSeq ? null : { unread: data.notification_summary.unread, approvalsPending: data.notification_summary.approvals_pending }, data.notification_summary.seq);
  const selected = useSelectedOrg.getState().orgId;
  const remembered = rememberedOrg(data.person.id);
  const org = data.orgs.find((org) => org.id === selected && org.access.permissions.includes('org.view'))
    ?? landingOrg(data.orgs, data.person.personal_org_id, savedOrg(data.state) ?? remembered);
  useSelectedOrg.setState({ orgId: org?.id ?? null });
  scheduledReads.supply(shellBootstrapKey(data.person.id), data.orgs.flatMap((org) => [orgBySlugKey(org.address), nodeKey(org.id)]));
}

/** Compare every baseline-owned member with its native cache or store, including optional catalogues. */
function matchesHeld(cache: QueryClient, data: MeBootstrapReply): boolean {
  const before = cache.getQueryData<MeBootstrapReply>(shellBootstrapKey(data.person.id));
  const attention = useAttentionStore.getState();
  const chats = useChatStates.getState();
  // Keep this exhaustive so adding an aggregate member requires choosing its comparison here too.
  const same: Record<keyof MeBootstrapReply, boolean> = {
    personal_revision: true,
    meta: sameValue(cache.getQueryData(metaKey), data.meta),
    person: sameValue(cache.getQueryData(meKey), data.person),
    state: sameValue(cache.getQueryData(meStateKey), data.state),
    orgs: sameValue(cache.getQueryData(orgsKey), data.orgs),
    admin_mode: sameValue(cache.getQueryData(adminModeKey), data.admin_mode),
    favorites: sameValue(cache.getQueryData(favoritesKey), data.favorites),
    chat_states: chats.states.size === data.chat_states.length && data.chat_states.every((row) => sameValue(chats.states.get(row.chat_id), row)),
    read_states: sameValue(before?.read_states, data.read_states) && attention.read.size === data.read_states.length
      && data.read_states.every((row) => attention.read.get(row.thread_id) === row.last_read_seq),
    subscriptions: sameValue(before?.subscriptions, data.subscriptions) && attention.levels.size === data.subscriptions.length
      && data.subscriptions.every((row) => attention.levels.get(row.node_id) === row.level && attention.sources.get(row.node_id) === row.source),
    notification_summary: sameValue(cache.getQueryData(outsideQuery().queryKey), data.notification_summary),
    permission_catalogue: data.permission_catalogue === null || data.permission_catalogue === undefined || sameValue(cache.getQueryData(permissionsKey), data.permission_catalogue),
    notifier_catalogue: data.notifier_catalogue === null || data.notifier_catalogue === undefined || sameValue(cache.getQueryData(notifiersKey), data.notifier_catalogue),
    notification_preferences: data.notification_preferences === null || data.notification_preferences === undefined || sameValue(cache.getQueryData(notificationPrefsKey), data.notification_preferences),
  };
  return Object.values(same).every(Boolean);
}

function sameValue(one: unknown, other: unknown): boolean {
  if (one === other) return true;
  if (typeof one !== 'object' || typeof other !== 'object' || one === null || other === null) return false;
  if (Array.isArray(one) !== Array.isArray(other)) return false;
  const left = one as Record<string, unknown>, right = other as Record<string, unknown>;
  const keys = Object.keys(left).filter((key) => left[key] !== undefined);
  return keys.length === Object.keys(right).filter((key) => right[key] !== undefined).length && keys.every((key) => sameValue(left[key], right[key]));
}

/** After a retaken or checked baseline: a changed person or mode resets the session; otherwise every view of reach is read again once. */
async function repairAfterBaseline(cache: QueryClient, before: MeBootstrapReply | undefined, data: MeBootstrapReply, cut: number): Promise<void> {
  if (before !== undefined && (before.person.is_system_admin !== data.person.is_system_admin || before.admin_mode.as_admin !== data.admin_mode.as_admin || before.admin_mode.available !== data.admin_mode.available)) {
    await applyChanges([{ session: true, person: data.person, mode: data.admin_mode }]);
    return;
  }
  await repairPeople(cache, [meKey, metaKey, meStateKey, orgsKey, adminModeKey, favoritesKey, chatStatesKey,
    ...data.orgs.flatMap((org) => [orgBySlugKey(org.address), nodeKey(org.id)])], cut);
}

/** Waits `ms`, and then for the browser to be idle: a check made in the background never stands in front of what is on screen. */
function afterIdle(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(() => {
      if (typeof requestIdleCallback === 'function') requestIdleCallback(() => resolve(), { timeout: ms });
      else resolve();
    }, ms);
  });
}

/**
 * The person's own feed carries no replay, so a read made beside its join can predate it: a change made in the moments between
 * the server's read and acceptance of the feed was told to nobody. The committed change cut before selection is compared with
 * the admitted source: if the baseline already covers it, there is nothing to read again. An uncovered change is repaired once
 * in the background; dependent views repair only when their held projection actually changed.
 * Events that arrive while the check is out are held and applied after it, as for any baseline.
 */
async function checkAfterJoin(cache: QueryClient, userId: string, readerVersion: number | undefined, joining: Promise<void>, baseline: PersonalRevision): Promise<void> {
  await joining;
  // Never accepted (the live connection is down): no cut was missed, and the first join that happens retakes the baseline.
  if (!personalSourceJoined()) return;
  const same = () => client.session.getState().userId === userId && client.session.getState().readerVersion === readerVersion;
  if (!same()) return;
  const admitted = personalSourceRevision();
  if (admitted !== null && admitted.personal <= baseline.personal && admitted.inbox <= baseline.inbox
    && admitted.meta <= baseline.meta && admitted.authority <= baseline.authority) return;
  const away = new AbortController();
  const stop = client.session.subscribe(() => { if (!same()) away.abort(); });
  try {
    if (!await whenContentShown(userId, readerVersion, away.signal)) return;
    await afterIdle(BASELINE_CHECK_AFTER_MS);
  } finally { stop(); }
  if (!same()) return;
  // The query owns a real failure and its same-key retry; the frame observes it without starting a second read.
  await cache.query(shellCheckQuery(cache, userId, readerVersion)).catch(() => undefined);
}

export const shellCheckKey = (userId: string, reader: number | undefined) => ['shell-check', userId, reader ?? 0] as const;
export function shellCheckQuery(cache: QueryClient, userId: string, readerVersion: number | undefined) {
  return { queryKey: shellCheckKey(userId, readerVersion), staleTime: Infinity, gcTime: Infinity, retry: false as const,
    queryFn: async ({ signal }: { signal: AbortSignal }): Promise<boolean> => {
      const same = () => client.session.getState().userId === userId && client.session.getState().readerVersion === readerVersion;
      const current = queryIsCurrent(cache, shellCheckKey(userId, readerVersion), signal);
      if (!same()) throw supersededRead();
      const release = holdPersonalEvents();
      let taken: { before: MeBootstrapReply | undefined; later: MeBootstrapReply; cut: number } | null = null;
      try {
        const later = await ok(api.GET('/me/bootstrap', { signal }));
        if (!same() || !current() || later.person.id !== userId) throw supersededRead();
        if (!matchesHeld(cache, later)) {
          const cut = capturePeopleHint(cache);
          const before = cache.getQueryData<MeBootstrapReply>(shellBootstrapKey(userId));
          hydrateShell(cache, later);
          cache.setQueryData(shellBootstrapKey(userId), later);
          taken = { before, later, cut };
        }
      } finally { release(); }
      if (!same() || !current()) throw supersededRead();
      if (taken !== null) await repairAfterBaseline(cache, taken.before, taken.later, taken.cut);
      return true;
    },
  };
}

let documentLandingTaken = false;
/**
 * The landing this document asked with its session at the application's own address (`startup.inline.js`): taken by the
 * first shell read only, as the same read, so that its answer is the one already on its way.
 */
function takeDocumentLanding(): { thread: string | null } | null {
  const asked = documentLandingTaken ? undefined : pageHtmlReads()?.shellRead;
  const landing = asked === undefined ? null : /^\/me\/landing(?:\?thread=([0-9a-f-]{36}))?$/i.exec(asked);
  if (landing === null) return null;
  documentLandingTaken = true;
  return { thread: landing[1] ?? null };
}

/**
 * The landing the sign-in's own answer carried, when it is the one this read would ask for: the same person, and the conversation
 * this device remembers for them (or none to name). Anything else is asked as it always was.
 */
async function readSignInAnswer(given: SignInAnswer, userId: string, reader: number | undefined): Promise<MeBootstrapReply | null> {
  const reply = await given.reply;
  if (reply === null || (given.user !== null && given.user !== userId)) return null;
  const local = devicePlace();
  const thread = rememberedThread(local);
  const landing = 'shell' in reply ? reply : null;
  const shell = landing === null ? reply as MeBootstrapReply : landing.shell;
  const session = client.session.getState();
  if (shell.person.id !== userId || session.userId !== userId || session.readerVersion !== reader) return null;
  // A place of the device that is no conversation is read as the shell alone, as it is without a sign-in answer.
  const shellAlone = local !== null && thread === null;
  if (landing === null) return shellAlone ? shell : null;
  if (shellAlone) return shell;
  if (thread !== null && landing.thread_id !== thread) return null;
  if (location.pathname === '/' || /^\/login\/?$/.test(location.pathname)) holdLanding(landing, reader);
  return shell;
}

/** Only the first shell after signing in, or of a document, at the application's entrance carries the saved destination. */
async function readShell(userId: string, reader: number | undefined): Promise<MeBootstrapReply> {
  const signIn = takeSignInLanding(userId);
  const given = takeSignInAnswer();
  if (given !== null) {
    const shell = await readSignInAnswer(given, userId, reader);
    if (shell !== null) return shell;
  }
  const opened = takeDocumentLanding();
  if (opened !== null || signIn) {
    const local = opened === null ? devicePlace() : null;
    const thread = opened === null ? rememberedThread(local) : opened.thread;
    if (opened !== null || local === null || thread !== null) {
      const reply = await ok(api.GET('/me/landing', { params: { query: { thread } } }));
      const session = client.session.getState();
      if (reply.shell.person.id !== userId || session.userId !== userId || session.readerVersion !== reader) throw supersededRead();
      if (location.pathname === '/' || /^\/login\/?$/.test(location.pathname)) holdLanding(reply, reader);
      return reply.shell;
    }
  }
  return ok(api.GET('/me/bootstrap'));
}

/**
 * The first read of a page: made at once, beside the join of the person's own feed and not after it. The feed joins now; the
 * read does not wait for it. Events that arrive while the read is out are held and applied after it is published.
 */
async function readBesideJoin(cache: QueryClient, userId: string, readerVersion: number | undefined): Promise<MeBootstrapReply> {
  const joining = ensurePersonalSource(true).catch(() => undefined);
  const release = holdPersonalEvents();
  let data: MeBootstrapReply;
  try {
    data = await readShell(userId, readerVersion);
    if (data.person.id !== userId || client.session.getState().userId !== userId || client.session.getState().readerVersion !== readerVersion) throw supersededRead();
    hydrateShell(cache, data);
    mark('start/shell-answered');
  } finally { release(); }
  void checkAfterJoin(cache, userId, readerVersion, joining, data.personal_revision);
  return data;
}

/** Imperative loaders and React observers share this same admitted read owner. */
export function shellBootstrapQuery(cache: QueryClient, userId: string) {
  return { queryKey: shellBootstrapKey(userId), staleTime: Infinity, retry: false as const, retryOnMount: false,
    queryFn: async (): Promise<MeBootstrapReply> => {
      const readerVersion = client.session.getState().readerVersion;
      // Before the feed has ever joined on this page the read is made beside the join; a retake after a reconnect follows it.
      if (!personalSourceJoined()) return readBesideJoin(cache, userId, readerVersion);
      for (;;) {
        await ensurePersonalSource(true);
        const data = await scheduledReads.run(shellBootstrapKey(userId), async (current) => {
          const release = holdPersonalEvents();
          try {
            const data = await readShell(userId, readerVersion);
            if (data.person.id !== userId || client.session.getState().userId !== userId || client.session.getState().readerVersion !== readerVersion) throw supersededRead();
            if (!current()) return null;
            hydrateShell(cache, data);
            return data;
          } finally { release(); }
        });
        if (data !== null) return data;
      }
    },
  };
}

export function ensureShellBootstrap(cache: QueryClient, userId: string): Promise<MeBootstrapReply> {
  return cache.query(shellBootstrapQuery(cache, userId));
}

personalBaselineReader(async () => {
  const userId = client.session.getState().userId;
  if (userId === null) return;
  const cut = capturePeopleHint(queryClient);
  const before = queryClient.getQueryData<MeBootstrapReply>(shellBootstrapKey(userId));
  await queryClient.cancelQueries({ queryKey: shellBootstrapKey(userId), exact: true });
  const data = await queryClient.query({ ...shellBootstrapQuery(queryClient, userId), ...READ_NOW });
  await repairAfterBaseline(queryClient, before, data, cut);
});

export function useShellBootstrap(userId: string | null) {
  const cache = useQueryClient();
  return useQuery({ ...shellBootstrapQuery(cache, userId ?? ''), enabled: userId !== null });
}

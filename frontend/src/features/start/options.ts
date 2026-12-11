/** The server's answer to what a thread of a place could be bound to, shared by the dialog and inline starter.
 *
 * The dialog and the inline starter read one answer through this, so that they say the same of the same place. A
 * profile whose harness has never said what it is cannot be placed, and the server lists it as such.
 * The confirmed option set remains while resources change; Retry reads one current placement plan.
 */
import { skipToken, useQuery, useQueryClient, type UseQueryResult } from '@tanstack/react-query';
import { useEffect, useState } from 'react';
import { useStore } from 'zustand';

import { ApiError, client } from '@/api/client';
import { freshnessOf } from '@/api/freshness';
import { nodeKey } from '@/api/nodes';
import { startOptionsQuery } from '@/api/start';
import type { Node } from '@/generated/api-types';

import { canUseEnvironment, CHOOSE_EXISTING_ENVIRONMENT, type Mode, NEW_ENVIRONMENT, NO_PICKS, type Picks, resolve, type Resolved } from './choices';
import { useLastSetupObservation, type LastSetupObservation } from './lastSetup';
import type { CreationAccessContext, StartOptions } from '@/api/start';

export interface Started {
  setupObservation?: LastSetupObservation;
  /** Native loading/retry state for callers using the shared read skeleton. */
  read: UseQueryResult<StartOptions>;
  /** The answer, or `null` before the first one. */
  options: StartOptions | null;
  resolved: Resolved | null;
  /** Retained choices for display after a refusal; never evidence that submission is ready. */
  preview: Resolved | null;
  loading: boolean;
  failed: unknown;
  /** The answer shown is the one for another environment, and the one for this is on its way. */
  refreshing: boolean;
  retry: () => void;
}

interface BindingState {
  implicit: { scope: string; environment: string | null };
  held: { scope: string; options: StartOptions } | null;
  refused: { scope: string; environment: string; error: unknown } | null;
}

/**
 * The choice form with the full entry of each provider that was asked for beside it, and the previews of the page a thread would
 * start with, which the full form of one provider carries as the whole answer does.
 */
function withProviders(base: StartOptions, extras: readonly StartOptions[]): StartOptions {
  if (extras.length === 0) return base;
  const full = new Map(extras.flatMap((extra) => extra.providers.map((entry) => [entry.provider.id, entry] as const)));
  const { agent_access, environment_readers } = extras[0] ?? base;
  return { ...base, providers: base.providers.map((entry) => full.get(entry.provider.id) ?? entry),
    ...(agent_access === undefined ? {} : { agent_access }), ...(environment_readers === undefined ? {} : { environment_readers }) };
}

/** What a thread made in a topic, or in a topic made in a project, could be bound to, and what the person's picks make of it. */
/** `beside`: the starter stands beside the page's own content (a place's quick start), which is shown without waiting for it.
 * `choiceFirst`: the place is asked in the choice form (what a picker draws), and the provider the choices rest on once more in full
 * (its models' declarations, every agent's arrangements, the previews of the page a thread would start with): the whole form is never
 * read for every provider. */
export function useStartOptions(nodeId: string, picks: Picks, mode: Mode, enabled = true, context?: CreationAccessContext, knownEnvironment?: string | null, beside = false, choiceFirst = false): Started {
  const reader = useStore(client.session, (state) => `${state.userId}:${state.readerVersion}:${state.status}`);
  const [last, setupObservation] = useLastSetupObservation();
  const previous = last === null ? NO_PICKS : { ...last.picks, environment: last.place === nodeId ? last.picks.environment : null };
  // Metadata is owned by the addressed page. Observe its flight without issuing a
  // competing plain-node request before that page can use its native opening.
  const nodeRead = useQuery<Node>({ queryKey: nodeKey(nodeId), queryFn: skipToken });
  const node = nodeRead.data;
  const seed = knownEnvironment ?? (node?.kind === 'topic' ? node.default_environment_id : null) ?? previous.environment;
  const scope = JSON.stringify([reader, startOptionsQuery(nodeId, null, context).queryKey]);
  const [committed, setCommitted] = useState<string | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let current = true;
    // Parent query observers subscribe in this same commit. Let those subscriptions
    // establish their metadata flight before an automatic unqualified binding read.
    queueMicrotask(() => { if (current) setCommitted(scope); });
    return () => { current = false; };
  }, [enabled, scope]);
  const seedScope = JSON.stringify([scope, seed]);
  const [binding, setBinding] = useState<BindingState>(() => ({
    implicit: { scope: seedScope, environment: seed }, held: null, refused: null,
  }));
  const { implicit, held, refused } = binding;
  const environment = picks.environment === CHOOSE_EXISTING_ENVIRONMENT ? null : picks.environment
    ?? (implicit.scope === seedScope ? implicit.environment : seed);
  const waitingForNode = picks.environment === null && knownEnvironment === undefined && node === undefined && nodeRead.isFetching;
  const settling = picks.environment === null && knownEnvironment === undefined && node === undefined && committed !== scope;
  const paused = waitingForNode || settling;
  // The whole form of this very place, environment and audience, where the page under a dialog has read it already (a
  // topic's own start box does): it holds all that the choice form and a provider's full entry bring, so a dialog that
  // asks choice first is drawn from it at once. Both forms are still read behind it and take its place as they answer;
  // nothing waits for them. Without it a dialog stood empty for two requests, one after the other.
  const queryClient = useQueryClient();
  const whole = choiceFirst && enabled && !paused
    ? queryClient.getQueryState<StartOptions>(startOptionsQuery(nodeId, environment, context, picks.newEnvironment).queryKey) : undefined;
  const drawnFrom = whole?.status === 'success' && whole.data !== undefined ? { initialData: whole.data, initialDataUpdatedAt: whole.dataUpdatedAt } : {};
  // What a dialog reads of a place is a status read: an answer as young as those may be shown is current. The press
  // that opens the dialog asks ahead of its drawing (`readStartOptionsAhead`), and this is what makes that answer the
  // dialog's own read, not one asked a second time as the dialog is drawn; the same holds for a whole form the page
  // read a moment ago.
  const ownRead = choiceFirst ? { staleTime: freshnessOf('status') } : {};
  const query = useQuery({ ...startOptionsQuery(nodeId, environment, context, picks.newEnvironment, choiceFirst ? { level: 'choice' } : undefined), enabled: enabled && !paused,
    ...(beside ? { meta: { afterContent: true } } : {}), ...drawnFrom, ...ownRead });
  // Preserve the loaded form while its newly chosen environment is being checked.
  // A different place, audience or reader never inherits that display snapshot.
  const base = query.data ?? (held?.scope === scope ? held.options : null);
  const viewer = useStore(client.session, (state) => state.userId);
  const baseJudged = base === null ? null : resolve(base, picks, { ...mode, viewer }, previous);
  const desiredBase = baseJudged?.fresh ? NEW_ENVIRONMENT : baseJudged?.environment?.environment.id ?? null;
  const nativeBase = base?.environment_default === 'shared'
    ? base.environments.find((row) => row.is_default && canUseEnvironment(row))?.environment.id : undefined;
  // The environment is settled by the choice form alone; the provider's full entry is asked for that environment.
  const settledBase = query.data !== undefined && (picks.environment !== null || desiredBase === null || desiredBase === (environment ?? nativeBase ?? NEW_ENVIRONMENT));
  // A query that is not asked has a key of its own, so that it never shows the data of another reader of the same place.
  const fullFor = (provider: string | null) => choiceFirst && settledBase && provider !== null && enabled && !paused
    ? { ...startOptionsQuery(nodeId, environment, context, picks.newEnvironment, { level: 'full', providerId: provider }), enabled: true, retry: false, ...drawnFrom, ...ownRead } : { ...startOptionsQuery(nodeId, environment, context, picks.newEnvironment, { level: 'full', providerId: '' }), enabled: false };
  const firstId = base === null ? null : picks.provider ?? base.defaults.provider_id ?? baseJudged?.provider?.id ?? null;
  // The provider the person chose, or used last, is nearly always the one the choices come to rest on: its full entry is
  // asked beside the choice form and not after it, which cost a second round trip before a thread could be made. It is
  // one read: once the choice form names the same provider for the same environment the answer on its way is the
  // answer wanted, and where it names another, that one is read as before and this answer is left unused.
  const likely = choiceFirst && enabled && !paused ? picks.provider ?? previous.provider : null;
  const readId = firstId !== null && settledBase ? firstId : likely;
  const first = useQuery(readId === null || readId === firstId ? fullFor(firstId)
    : { ...startOptionsQuery(nodeId, environment, context, picks.newEnvironment, { level: 'full', providerId: readId }), enabled: true, retry: false, ...drawnFrom, ...ownRead });
  // An answer read ahead for another provider than the one the choices rest on is not part of the form, and neither is
  // its failure: a provider used last that is gone by now fails nothing here.
  const firstData = readId === firstId ? first.data : undefined;
  const firstFailed = readId === firstId && first.isError;
  const afterFirst = base === null || firstId === null || firstData === undefined ? null : resolve(withProviders(base, [firstData]), picks, { ...mode, viewer }, previous);
  const secondId = afterFirst?.provider?.id !== undefined && afterFirst.provider.id !== firstId ? afterFirst.provider.id : null;
  const second = useQuery(fullFor(secondId));
  const loaded = [firstData, second.data].filter((entry): entry is StartOptions => entry !== undefined);
  const options = base === null ? null : withProviders(base, loaded);
  const complete = !choiceFirst || (settledBase && (firstId === null || firstData !== undefined && (secondId === null || second.data !== undefined)));
  const incomplete = choiceFirst && base !== null && !complete && !firstFailed && !second.isError;
  const judged = options === null ? null : resolve(options, picks, { ...mode, viewer }, previous);
  const desired = !complete ? desiredBase : judged?.fresh ? NEW_ENVIRONMENT : judged?.environment?.environment.id ?? null;
  const nativeDefault = options?.environment_default === 'shared'
    ? options.environments.find((row) => row.is_default && canUseEnvironment(row))?.environment.id : undefined;
  const actual = environment ?? nativeDefault ?? NEW_ENVIRONMENT;
  const automatic = picks.environment === null;
  const rejectedChoice = automatic && refused?.scope === scope && refused.environment === desired ? refused.error : null;
  const redirect = automatic && query.data !== undefined && desired !== null && desired !== actual && rejectedChoice === null;
  // A loaded default or remembered id is a hint, never proof of current Use.
  // If that hint was removed or is no longer permitted, read the ordinary default once.
  const fallback = automatic && environment !== null && query.error instanceof ApiError
    && (query.error.is('environment.none_usable') || [403, 404, 410].includes(query.error.status));
  // Reconcile stable query outcomes before commit, together with their scoped display facts.
  let next = binding;
  if (enabled && !paused && !query.isFetching) {
    if (fallback) {
      next = { ...binding, refused: { scope, environment, error: query.error },
        implicit: { scope: seedScope, environment: null } };
    } else {
      const nextHeld = query.data !== undefined && (held?.scope !== scope || held.options !== query.data)
        ? { scope, options: query.data } : held;
      const nextRefused = query.data !== undefined && refused?.scope === scope && refused.environment === environment ? null : refused;
      const nextImplicit = redirect ? { scope: seedScope, environment: desired } : implicit;
      if (nextHeld !== held || nextRefused !== refused || nextImplicit !== implicit) {
        next = { implicit: nextImplicit, held: nextHeld, refused: nextRefused };
      }
    }
  }
  if (next !== binding) setBinding(next);
  const failed = paused && query.data === undefined ? null : query.isError ? query.error : firstFailed ? first.error : second.isError ? second.error : rejectedChoice;
  return {
    setupObservation,
    read: query,
    options,
    resolved: failed === null ? judged : null,
    preview: judged,
    loading: (paused || query.isPending) && options === null,
    failed,
    refreshing: waitingForNode || (settling && options === null) || fallback || redirect || incomplete || (query.isPending && options !== null),
    retry: () => { if (enabled && !paused) {
      setBinding((state) => state.refused === null ? state : { ...state, refused: null });
      void query.refetch();
      if (firstFailed) void first.refetch();
      if (second.isError) void second.refetch();
    } },
  };
}

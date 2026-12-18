/** API client for Timeline, input, side threads, binding, exports, what the caller lacks to give input, and the limits in a turn's way with letting an input past them.
 *
 * What the screen of a thread asks of the API: the whole of a thread or what changed since a
 * sequence, older items and a stretch around one, one item and the tail of a command's output; what
 * is said to the agent, changed in the queue, taken back, and the turn stopped; the limits that stand
 * in a turn's way; pinning; the draft kept for the composer; how far the person has read; the model
 * and effort the thread is set to; and making a thread in a topic.
 *
 * Every request that creates carries the key of the act, and an input carries its own `client_id`, so
 * that a second attempt after a lost answer makes nothing twice. A change to something with a
 * revision names the revision the person saw.
 */
import { takeLandingThread } from '@/api/landingOpening';
import { treeWriter } from '@/realtime/stores/tree';
import { infiniteQueryOptions, queryOptions, type QueryClient } from '@tanstack/react-query';

import { NetworkError } from '@/lib/requests';
import { ApiError, api, client, done, ok, repeatable } from '@/api/client';
import { threadGatewayQuery } from '@/api/gateways';
import { seedPendingAgentSchedules } from '@/api/inputSchedules';
import { applyThread, isCompleteThread } from '@/api/cache';
import { queryClient } from '@/api/query';
import { assertThreadRead, captureThreadExecution, captureThreadRead, isCurrentThreadRead, readInThread,
  receiveThreadRead, stampThreadRows, threadAct, threadStopAct, threadQueryRead, threadReadQueryKey, threadReadSelector, type ThreadReadCapture } from '@/api/threadRead';
import { isDefaultThreadRead, sameThreadRead, threadReadTarget, type ThreadReadTarget, planThreadOpening, stampThreadReceipt, threadReadChanged } from '@/realtime/threadScope';
export { captureThreadRead, isCurrentThreadRead, selectThreadContinuation, threadReadQueryKey, threadReadSelector } from '@/api/threadRead';
import type {
  Catchup,
  ContentPart,
  NativeInvocation,
  CreateThread,
  Delivery,
  Draft,
  Item,
  LimitBypassRequest,
  NodeSettingSetBody,
  RawCall,
  Turn,
  ThreadOutlinePage,
  OutlineSelection,
  ThreadSegmentPage,
  ThreadTurnPage,
  ResolvedSetting,
  Thread,
  ThreadInput,
  ThreadPlanDecideBody,
  ThreadPlanDecideReply,
  ThreadInputCreateReply,
  ThreadInputUpdateReply,
  ThreadItemListReply,
  ThreadLimits,
  ThreadOpening,
  ThreadScreenFacts,
  ThreadParameters,
  OrchToolsPage,
  ThreadQueue,
  ThreadStop,
  ThreadSync,
} from '@/generated/api-types';
import { THREAD_INPUT_PAGE_SIZE, threadViewOf, threadWriter } from '@/realtime/stores/thread';

export const threadKeys = {
  parameters: (id: string) => ['thread-parameters', id] as const,
  draft: (id: string) => ['thread-draft', id] as const,
  limits: (id: string) => ['thread-limits', id] as const,
  catchup: (target: ThreadReadTarget, since: number) => threadReadQueryKey(target, ['thread-catchup', threadReadTarget(target).threadId, since]),
  outline: (target: ThreadReadTarget) => threadReadQueryKey(target, ['thread-outline', threadReadTarget(target).threadId]),
};

/** The incremental read budget; the opening chooses its configured first screen on the server. */
export const TAIL_ITEMS = 200;
/** How many older items a scroll to the top reads. */
export const OLDER_ITEMS = 100;

/** Activity and answer policy are independent of model metadata and of an unopened settings panel. */
export const threadScreenFactsQuery = (id: string) => queryOptions({
  queryKey: ['thread-screen-facts', id] as const,
  queryFn: ({ signal }): Promise<ThreadScreenFacts> => ok(api.GET('/threads/{id}/screen-facts', { params: { path: { id } }, signal })),
  staleTime: Infinity,
});

/** Install the screen's native projections before its thread is published to mounted controls. */
export function hydrateThreadOpening(cache: QueryClient, opening: ThreadOpening, captured?: ThreadReadCapture): void {
  if (!isCompleteThread(opening.sync.thread)) throw new Error('The opening did not carry a complete thread view');
  const id = opening.sync.thread.id;
  if (captured !== undefined) {
    assertThreadRead(captured);
    if (captured.threadId !== id) throw threadReadChanged();
  }
  if (opening.screen.status === 'ready') cache.setQueryData(threadScreenFactsQuery(id).queryKey, opening.screen.data);
  else if (opening.screen.status === 'failed') cache.getQueryCache().build(cache, { queryKey: threadScreenFactsQuery(id).queryKey }).setState({
    data: undefined, status: 'error', fetchStatus: 'idle',
    error: new ApiError(opening.screen.problem, opening.screen.retry_after === null ? null : new Date(Date.now() + opening.screen.retry_after * 1000)),
  });
  if (captured !== undefined) {
    if (!isDefaultThreadRead(captured.ref) && (captured.ref.controls !== true || captured.scope.selection !== null)) {
      // Read-only previews publish history only; full content tabs share the normal controls.
      return;
    }
  }
  // The composer is not a history page; switching a read must not replace a dirty cached draft. A draft that a control has made room for
  // without reading it (a disabled reader builds its query before the opening has come) is no draft held: the opening brings it.
  if (captured === undefined || isDefaultThreadRead(captured.ref) && !captured.scope.switched && captured.scope.selection === null
    || cache.getQueryData(threadKeys.draft(id)) === undefined) cache.setQueryData(threadKeys.draft(id), opening.draft);
  if (opening.parameters !== null) cache.setQueryData(threadKeys.parameters(id), opening.parameters);
  else cache.removeQueries({ queryKey: threadKeys.parameters(id), exact: true });
  if (opening.limits !== null) cache.setQueryData([...threadKeys.limits(id), null], opening.limits);
  else cache.removeQueries({ queryKey: [...threadKeys.limits(id), null], exact: true });
  const gateway = opening.gateway;
  if (gateway?.status === 'ready') {
    cache.setQueryData(threadGatewayQuery(id, opening.sync.thread.execution_revision).queryKey, gateway.data);
  } else if (gateway?.status === 'failed') {
    cache.getQueryCache().build(cache, { queryKey: threadGatewayQuery(id, opening.sync.thread.execution_revision).queryKey }).setState({
      data: undefined, status: 'error', fetchStatus: 'idle',
      error: new ApiError(gateway.problem, gateway.retry_after === null ? null : new Date(Date.now() + gateway.retry_after * 1000)),
    });
  }
  if (opening.sync.projection === undefined || opening.sync.projection === null || opening.sync.projection.follows_active) {
    seedPendingAgentSchedules(cache, id, opening.sync.thread.topic_id,
      'pending_agent_schedules' in opening ? opening.pending_agent_schedules : undefined);
    applyThread(cache, opening.sync.thread);
  }
}

/** The whole thread (`since` is `null`: its newest part), or what changed after a sequence. */
export async function fetchThreadSync(target: ThreadReadTarget, since: number | null, signal?: AbortSignal): Promise<ThreadSync> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  if (since === null) {
    const captured = threadWriter.beginRead(ref, client.session.getState().readerVersion);
    const opening = await readInThread(captured, async (readSignal) => {
      const landing = takeLandingThread(client.session.getState().userId, captured.scope.reader, id);
      const first = captured.scope.selection === null && !captured.scope.switched && !captured.scope.ready;
      if (landing !== null && first) return landing;
      const ahead = first ? takeOpeningAskedAhead(client.session.getState().userId, captured.scope.reader, id) : null;
      const ask = () => ok(api.GET('/threads/{id}/opening', {
        params: { path: { id }, query: { ...threadReadSelector(captured, false) } },
        signal: readSignal,
      }));
      return ahead === null ? ask() : ahead.catch(ask);
    }, signal, true);
    if (opening.sync.thread.id !== id) throw new Error('The opening belongs to a different thread');
    if (!isCompleteThread(opening.sync.thread)) throw new Error('The opening did not carry a complete thread view');
    if (!opening.sync.complete) throw new Error('The full thread opening was incomplete');
    const planned = planThreadOpening(captured.scope, opening.sync.projection ?? null);
    if (planned === null) throw threadReadChanged();
    hydrateThreadOpening(queryClient, opening, captured);
    const accepted = threadWriter.reset(ref, opening.sync, opening.sync.has_older, captured, planned);
    if (accepted === null) throw threadReadChanged();
    return stampThreadRows(opening.sync, accepted);
  }
  const captured = captureThreadRead(ref);
  const reply = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/sync', {
    params: { path: { id }, query: { since, limit: TAIL_ITEMS, ...threadReadSelector(captured) } },
    signal: readSignal,
  })), signal);
  if (!isCompleteThread(reply.thread) || reply.thread.id !== id) {
    const error = new Error('The sync did not carry this complete thread view');
    threadWriter.refused(ref,error,captured);
    throw error;
  }
  const accepted = receiveThreadRead(captured, reply.projection, signal);
  return stampThreadRows(reply, accepted);
}

/** Items before a sequence, after it, or around an item. */
export type ItemWindow = ({ before: number } | { after: number } | { around: string } | { turn: number } | { retained_inputs_cursor: string }) & { stream?: string };

export async function fetchItems(target: ThreadReadTarget, window: ItemWindow, limit: number = OLDER_ITEMS, signal?: AbortSignal): Promise<ThreadItemListReply> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const captured = captureThreadRead(ref);
  const reply = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/items', {
    params: { path: { id }, query: { ...window, limit, ...threadReadSelector(captured) } },
    signal: readSignal,
  })), signal);
  const accepted = receiveThreadRead(captured, reply.projection, signal);
  stampThreadRows(reply, accepted);
  threadWriter.apply(ref, { turns: reply.turns, segments: reply.segments }, accepted);
  return reply;
}

/** A child stream's newest page, or the page before its oldest displayed sequence. */
export function fetchSubagentItems(target: ThreadReadTarget, stream: string, before: number, signal?: AbortSignal): Promise<ThreadItemListReply> {
  return fetchItems(target, { stream, before }, OLDER_ITEMS, signal);
}

export async function fetchItem(target: ThreadReadTarget, itemId: string, signal?: AbortSignal, captured = captureThreadRead(target)): Promise<Item> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  if (!sameThreadRead(captured.ref,ref)) throw threadReadChanged();
  const item = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/items/{item_id}', {
    params: { path: { id, item_id: itemId }, query: threadReadSelector(captured) },
    signal: readSignal,
  })), signal);
  return stampThreadReceipt(item, captured);
}

/** A stretch of a command's whole output, as text, under the same captured history. */
export function fetchOutput(target: ThreadReadTarget, itemId: string, offset: number, limit: number, signal?: AbortSignal,
  captured = captureThreadRead(target), expectedBlob?: string): Promise<string> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  if (!sameThreadRead(captured.ref,ref)) return Promise.reject(threadReadChanged());
  return readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/items/{item_id}/output', {
    params: { path: { id, item_id: itemId }, query: { offset, limit, ...(expectedBlob === undefined ? {} : { expected_blob: expectedBlob }), ...threadReadSelector(captured) } },
    parseAs: 'text', signal: readSignal,
  })), signal);
}

/** A tool call exactly as its harness made it, which a thread's items leave out: read when a person opens it, under the same captured history. */
export function fetchRaw(target: ThreadReadTarget, itemId: string, signal?: AbortSignal,
  captured = captureThreadRead(target)): Promise<RawCall> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  if (!sameThreadRead(captured.ref,ref)) return Promise.reject(threadReadChanged());
  return readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/items/{item_id}/raw', {
    params: { path: { id, item_id: itemId }, query: threadReadSelector(captured) },
    signal: readSignal,
  })), signal);
}

/** Counts and pages bind the query key and its request to the same immutable local read ticket. */
export const catchupQuery = (target: ThreadReadTarget, since: number) => {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const reading = threadQueryRead(ref, ['thread-catchup', id, since]);
  return queryOptions({
    queryKey: reading.key,
    enabled: reading.enabled,
    queryFn: async ({ signal }): Promise<Catchup> => {
      const captured = await reading.capture(signal);
      const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/catchup', {
        params: { path: { id }, query: { since, ...threadReadSelector(captured) } }, signal: readSignal,
      })), signal);
      const accepted = receiveThreadRead(captured, page.projection, signal);
      return stampThreadReceipt(page, accepted);
    },
    staleTime: Infinity,
  });
};

export interface OutlineOptions {
  kinds?: string;
  selection?: OutlineSelection;
  q?: string;
}

export const outlineQuery = (target: ThreadReadTarget, options: OutlineOptions = {}) => {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const selected = options.selection ?? 'conversation';
  const kinds = options.kinds;
  const q = options.q?.trim() ?? '';
  const reading = threadQueryRead(ref, ['thread-outline', id, ...(selected === 'conversation' && q === '' && kinds === undefined ? [] : [selected, q, ...(kinds === undefined ? [] : [kinds])])]);
  return infiniteQueryOptions({
    queryKey: reading.key,
    enabled: reading.enabled,
    initialPageParam: null as number | null,
    queryFn: async ({ signal, pageParam }): Promise<ThreadOutlinePage> => {
      const captured = await reading.capture(signal, pageParam !== null);
      let before = pageParam;
      const seen = new Set<number>();
      for (;;) {
      const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/outline', {
        params: { path: { id }, query: { limit: TAIL_ITEMS, ...threadReadSelector(captured),
          ...(selected === 'conversation' ? {} : { selection: selected }), ...(q === '' ? {} : { q }),
          ...(kinds === undefined ? {} : { kinds }), ...(before === null ? {} : { before }) } }, signal: readSignal,
      })), signal);
      const accepted = receiveThreadRead(captured, page.projection, signal);
      if ((q !== '' || kinds !== undefined) && page.entries.length === 0 && page.next_before !== null) {
        if (seen.has(page.next_before) || before === page.next_before) throw new NetworkError('malformed');
        seen.add(page.next_before); before = page.next_before; continue;
      }
      return stampThreadReceipt(page, accepted);
      }
    },
    getNextPageParam: (page) => page.next_before ?? undefined,
    staleTime: Infinity,
  });
};

/** The anchor and its immediate human neighbors; three positions express the neighborhood, not a history limit. */
export async function fetchMessageNeighbors(target: ThreadReadTarget, around: string, signal?: AbortSignal): Promise<ThreadOutlinePage> {
  const captured = captureThreadRead(target);
  const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/outline', {
    params: { path: { id: captured.threadId }, query: { selection: 'messages', around, limit: 3, include_changes: false, ...threadReadSelector(captured) } }, signal: readSignal,
  })), signal);
  const accepted = receiveThreadRead(captured, page.projection, signal);
  return stampThreadReceipt(page, accepted);
}

/** Historical references remain explicitly pageable, even for turns with no timeline items. */
export const segmentsQuery = (target: ThreadReadTarget, q = '') => {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const reading = threadQueryRead(ref, ['thread-segments', id, q]);
  return infiniteQueryOptions({
    queryKey: reading.key,
    enabled: reading.enabled,
    initialPageParam: null as number | null,
    queryFn: async ({ signal, pageParam }): Promise<ThreadSegmentPage> => {
      const captured = await reading.capture(signal, pageParam !== null);
      let before = pageParam;
      const seen = new Set<number>();
      for (;;) {
      const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/segments', {
        params: { path: { id }, query: { limit: OLDER_ITEMS, ...(q === '' ? {} : { q }), ...threadReadSelector(captured),
          ...(before === null ? {} : { before }) } }, signal: readSignal,
      })), signal);
      const accepted = receiveThreadRead(captured, page.projection, signal);
      stampThreadRows(page, accepted);
      threadWriter.apply(ref, { segments: page.segments }, accepted);
      if (q !== '' && page.segments.length === 0 && page.next_before !== null) {
        if (seen.has(page.next_before) || before === page.next_before) throw new NetworkError('malformed');
        seen.add(page.next_before); before = page.next_before; continue;
      }
      return page;
      }
    },
    getNextPageParam: (page) => page.next_before ?? undefined,
    staleTime: Infinity,
  });
};

export const turnsQuery = (target: ThreadReadTarget) => {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const reading = threadQueryRead(ref, ['thread-turns', id]);
  return infiniteQueryOptions({
    queryKey: reading.key,
    enabled: reading.enabled,
    initialPageParam: null as number | null,
    queryFn: async ({ signal, pageParam }): Promise<ThreadTurnPage> => {
      const captured = await reading.capture(signal, pageParam !== null);
      const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/turns', {
        params: { path: { id }, query: { limit: OLDER_ITEMS, ...threadReadSelector(captured),
          ...(pageParam === null ? {} : { before: pageParam }) } }, signal: readSignal,
      })), signal);
      const accepted = receiveThreadRead(captured, page.projection, signal);
      stampThreadRows(page, accepted);
      threadWriter.apply(ref, { turns: page.turns, segments: page.segments }, accepted);
      return page;
    },
    getNextPageParam: (page) => page.next_before ?? undefined,
    staleTime: Infinity,
  });
};

export type TurnChoice = Pick<Turn, 'id' | 'ordinal'>;
export interface TurnChoicePage { turns: TurnChoice[]; next_before: number | null }

/** History choices retain only native positions, including empty turns, without publishing old turn bodies. */
export const turnChoicesQuery = (target: ThreadReadTarget) => {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const reading = threadQueryRead(ref, ['thread-turn-choices', id]);
  return infiniteQueryOptions({
    queryKey: reading.key,
    enabled: reading.enabled,
    initialPageParam: null as number | null,
    queryFn: async ({ signal, pageParam }): Promise<TurnChoicePage> => {
      const captured = await reading.capture(signal, pageParam !== null);
      const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/turns', {
        params: { path: { id }, query: { limit: OLDER_ITEMS, ...threadReadSelector(captured),
          ...(pageParam === null ? {} : { before: pageParam }) } }, signal: readSignal,
      })), signal);
      const accepted = receiveThreadRead(captured, page.projection, signal);
      return stampThreadReceipt({ turns: page.turns.map(({ id, ordinal }) => ({ id, ordinal })), next_before: page.next_before }, accepted);
    },
    getNextPageParam: (page) => page.next_before ?? undefined,
    staleTime: Infinity,
    retry: false,
  });
};

/** Explicit lazy queue demand only; never walk delivered inputs or automatically drain pages. */
export function loadNextThreadInputs(target: ThreadReadTarget, signal?: AbortSignal): Promise<void> {
  return loadThreadInputs(target, false, signal);
}

/** A completed pending edit/cancel refreshes only its owning queue, with the original view ticket. */
export async function refreshThreadInputs(captured: ThreadReadCapture): Promise<void> {
  assertThreadRead(captured);
  return loadThreadInputs(captured.ref, true);
}

async function loadThreadInputs(target: ThreadReadTarget, restart: boolean, signal?: AbortSignal): Promise<void> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const captured = captureThreadRead(ref);
  const held = threadViewOf(ref).queuePage;
  if (!restart && (held.loading || held.revision === null || held.nextAfter === null && !held.restartRequired)) return;
  if (captured.scope.projection === null) throw threadReadChanged();
  const first = restart || held.restartRequired;
  const request = {};
  threadWriter.queueLoading(ref, captured, request);
  try {
    const page = await readInThread(captured, (readSignal) => ok(api.GET('/threads/{id}/inputs', {
      params: { path: { id }, query: { limit: THREAD_INPUT_PAGE_SIZE, ...threadReadSelector(captured),
        ...(first ? {} : { after: held.nextAfter, queue_revision: held.revision }) } },
      signal: readSignal,
    })), signal);
    const accepted = receiveThreadRead(captured, page.projection, signal);
    if (!first && (page.queue_revision !== held.revision || threadViewOf(ref).queuePage.revision !== held.revision)) throw threadReadChanged();
    threadWriter.queueLoaded(ref, page, accepted, first, request);
  } catch (error) {
    if (isCurrentThreadRead(captured)) {
      if (signal?.aborted === true) threadWriter.queueCancelled(ref, captured, request);
      else threadWriter.queueFailed(ref, error, captured, request);
    }
    throw error;
  }
}

// ---------------------------------------------------------------- inputs

export interface InputBody {
  content: ContentPart[];
  delivery: Delivery;
  /** The value that makes sending it again safe. */
  clientId: string;
  bypass?: LimitBypassRequest;
  /** Worked in plan mode: the agent proposes a plan and changes nothing until somebody proceeds. */
  plan?: boolean;
  /** The person's own saved draft held exactly this: the server drops it with the input. */
  draftSent?: boolean;
}

/** Says something to the agent: queued, steered into the turn that runs, or sent over it. */
export function sendInput(target: ThreadReadTarget, body: InputBody): Promise<ThreadInputCreateReply> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadAct(ref, () => ok(
    api.POST('/threads/{id}/inputs', {
      params: { path: { id } },
      body: {
        content: body.content,
        delivery: body.delivery,
        client_id: body.clientId,
        ...(body.bypass === undefined ? {} : { bypass: body.bypass }),
        ...(body.plan === true ? { plan: true } : {}),
        ...(body.draftSent === true ? { draft_sent: true } : {}),
      },
    }),
  ), (reply) => [reply.input]);
}

/** Changes a waiting input; the answer includes every neighbor renumbered by the same act. */
export async function updateInput(
  target: ThreadReadTarget,
  inputId: string,
  body: { content?: ContentPart[]; afterInputId?: string | null; delivery?: Delivery },
): Promise<ThreadInputUpdateReply> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const contentOnly = body.content !== undefined && body.afterInputId === undefined && body.delivery === undefined;
  const captured = contentOnly ? captureThreadRead(ref) : captureThreadExecution(ref);
  const reply = await readInThread(captured, () => ok(
    api.PATCH('/threads/{id}/inputs/{input_id}', {
      params: { path: { id, input_id: inputId } },
      body: {
        ...(body.content === undefined ? {} : { content: body.content }),
        ...(body.afterInputId === undefined ? {} : { after_input_id: body.afterInputId }),
        ...(body.delivery === undefined ? {} : { delivery: body.delivery }),
      },
    }),
  ));
  // The server's neighbor patch is for selected execution, never an inactive queue.
  const scoped = captured.scope.selection === null ? reply : { ...reply, inputs: [] };
  stampThreadRows({ inputs: [...scoped.inputs, scoped.input] }, captured);
  return stampThreadReceipt(scoped, captured);
}

/** Removes pending words by their immutable input ID without activating their continuation. */
export async function cancelInput(target: ThreadReadTarget, inputId: string): Promise<ThreadInput> {
  const captured = captureThreadRead(target);
  const reply = await readInThread(captured, () => ok(api.DELETE('/threads/{id}/inputs/{input_id}', {
    params: { path: { id: captured.threadId, input_id: inputId } },
  })));
  return stampThreadReceipt(reply, captured);
}

/** Stops a turn, or, with none to name, the start of the thread's next turn (the files being recorded or written before it
 * exists). The answer comes at once and says that the thread is stopping until the program has stopped. */
export function interruptTurn(target: ThreadReadTarget, turnId: string | null): Promise<ThreadStop> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadStopAct(ref, () => ok(api.POST('/threads/{id}/interrupt', { params: { path: { id } }, body: turnId === null ? {} : { turn_id: turnId } })), (reply) => reply.turn === null || reply.turn === undefined ? [] : [reply.turn]);
}

/** Tries again, for its author, the files that hold an input: the same input, held again if they still cannot go. */
export function retryInput(target: ThreadReadTarget, inputId: string): Promise<ThreadInput> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadAct(ref, () => ok(api.POST('/threads/{id}/inputs/{input_id}/retry', { params: { path: { id, input_id: inputId } } })));
}

/** Resumes what a Stop held, naming the revision of the queue that was seen. */
export function resumeQueue(target: ThreadReadTarget, revision: number): Promise<ThreadQueue> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadAct(ref, () => ok(api.POST('/threads/{id}/queue/resume', { params: { path: { id } }, body: { revision } })));
}

/** Queues a copy of the input of a turn that failed or was stopped. */
export function retryTurn(target: ThreadReadTarget, turnId: string, clientId: string, bypass?: LimitBypassRequest): Promise<ThreadInputCreateReply> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadAct(ref, () => ok(
    api.POST('/threads/{id}/turns/{turn_id}/retry', {
      params: { path: { id, turn_id: turnId } },
      body: { client_id: clientId, ...(bypass === undefined ? {} : { bypass }) },
    }),
  ), (reply) => [reply.input]);
}

/** Lets a waiting input past the limits that hold it. */
export function bypassInput(target: ThreadReadTarget, inputId: string, body: LimitBypassRequest): Promise<ThreadInput> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadAct(ref, () => ok(api.POST('/threads/{id}/inputs/{input_id}/bypass', { params: { path: { id, input_id: inputId } }, body })));
}

/** Runs a message that waits for somebody who may use the thread's model on the caller's own access. */
export function runInput(target: ThreadReadTarget, inputId: string): Promise<ThreadInput> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  return threadAct(ref, () => ok(api.POST('/threads/{id}/inputs/{input_id}/run', { params: { path: { id, input_id: inputId } } })));
}

/** Answers a proposed plan once under the same current read and execution fence as an input. */
export function decidePlan(target:ThreadReadTarget,itemId:string,body:ThreadPlanDecideBody):Promise<ThreadPlanDecideReply> {
  const ref=threadReadTarget(target);
  return threadAct(ref,()=>ok(api.POST('/threads/{id}/plans/{item_id}/decision',{params:{path:{id:ref.threadId,item_id:itemId}},body})),(reply)=>[reply.input]);
}

/** The limits that stand in the way of the next turn, and who may let it past. */
export const limitsQuery = (id: string, inputId?: string) =>
  queryOptions({
    queryKey: [...threadKeys.limits(id), inputId ?? null] as const,
    queryFn: ({ signal }): Promise<ThreadLimits> =>
      ok(api.GET('/threads/{id}/limits', { params: { path: { id }, query: inputId === undefined ? {} : { input_id: inputId } }, signal })),
    staleTime: Infinity,
  });

export async function pinItem(target: ThreadReadTarget, itemId: string, pinned: boolean): Promise<Item> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const captured = captureThreadExecution(ref);
  const row = await readInThread(captured, () => pinned
    ? ok(api.PUT('/threads/{id}/items/{item_id}/pin', { params: { path: { id, item_id: itemId } } }))
    : ok(api.DELETE('/threads/{id}/items/{item_id}/pin', { params: { path: { id, item_id: itemId } } })));
  const held = threadViewOf(ref).items.get(itemId);
  const projection = captured.scope.projection;
  if (projection !== null && row.continuation_id !== projection.viewed_continuation_id && held === undefined) {
    // This answer has no frozen payload to preserve. Repair only this exact admitted item,
    // never a whole list, instead of publishing the former owner's current body.
    return fetchItem(ref, itemId, undefined, captured);
  }
  // Native inherited reads freeze bodies while pin/quote metadata remains shared. An ordinary
  // pin receipt cannot replace that frozen payload with the former owner's current body.
  const projected = projection !== null && held !== undefined && held.continuation_id !== projection.viewed_continuation_id
    ? { ...held, pinned: row.pinned, chat_refs: row.chat_refs, seq_updated: row.seq_updated, updated_at: row.updated_at } : row;
  return stampThreadReceipt(projected, captured);
}

// ---------------------------------------------------------------- the draft and the read position

/** The draft kept for the person on the server, or nothing. */
export const draftQuery = (id: string) =>
  queryOptions({
    queryKey: threadKeys.draft(id),
    queryFn: ({ signal }): Promise<Draft | null> => ok(api.GET('/threads/{id}/draft', { params: { path: { id } }, signal })),
    staleTime: Infinity,
  });

export function saveDraft(id: string, content: ContentPart[], delivery: Delivery, nativeAction?: NativeInvocation | null): Promise<Draft> {
  return ok(api.PUT('/threads/{id}/draft', { params: { path: { id } }, body: { content, delivery, ...(nativeAction === undefined ? {} : { native_action: nativeAction }) } }));
}

export function deleteDraft(id: string): Promise<void> {
  return done(api.DELETE('/threads/{id}/draft', { params: { path: { id } } }));
}

/** Says how far the person has read; the stored value is the larger of the old and the new. */
export async function markRead(target: ThreadReadTarget, seq: number): Promise<number> {
  const ref = threadReadTarget(target);
  const id = ref.threadId;
  const captured = captureThreadRead(ref);
  const reply = await readInThread(captured, (readSignal) => ok(api.POST('/threads/{id}/read', {
    params: { path: { id } }, body: { seq, ...threadReadSelector(captured) }, signal: readSignal,
  })));
  const accepted = receiveThreadRead(captured, reply.projection);
  threadWriter.readStateAll(id, accepted.scope.projection?.viewed_continuation_id ?? null, reply.last_read_seq);
  if (reply.thread_display !== null && reply.thread_display !== undefined) { threadWriter.display(id, reply.thread_display); treeWriter.display(id, reply.thread_display); }
  return reply.last_read_seq;
}

// ---------------------------------------------------------------- the model, the effort and the settings

/** What can be set on the agent of a thread, and what it is now. */
export const parametersQuery = (id: string, choices = false) =>
  queryOptions({
    queryKey: threadKeys.parameters(id),
    queryFn: ({ signal }): Promise<ThreadParameters> => ok(api.GET('/threads/{id}/parameters', { params: { path: { id } }, signal })),
    staleTime: (query) => choices && query.state.data?.model.options_partial === true ? 0 : Infinity,
  });

/** Details are read only while their current native session subject is open. */
export const orchToolsQuery = (id: string, revision: string | null, search: string, reader: string) => infiniteQueryOptions({
  queryKey: ['accepted-orch-tools', id, revision, search, reader] as const,
  initialPageParam: null as string | null,
  queryFn: ({ pageParam, signal }): Promise<OrchToolsPage> => ok(api.GET('/threads/{id}/orch-tools', {
    params: { path: { id }, query: { session_revision: null, cursor: pageParam, search: search === '' ? null : search } }, signal,
  })),
  getNextPageParam: (page) => page.tools.next_cursor ?? undefined,
  staleTime: 0, retry: false, refetchOnMount: 'always', refetchOnWindowFocus: false, refetchOnReconnect: false,
});

/** Writes one setting of the thread itself: the model and the effort are two of them, and apply from the next turn. */
export function setThreadSetting(id: string, key: string, body: NodeSettingSetBody): Promise<ResolvedSetting> {
  return ok(api.PUT('/nodes/{id}/settings/{key}', { params: { path: { id, key } }, body }));
}

/** Gives the title or the description back to automation. */
export function resumeAutomatic(id: string, field: 'title' | 'tags', action: 'resume' | 'refresh' = 'resume'): Promise<Thread> {
  return ok(api.POST('/nodes/{id}/auto', { params: { path: { id } }, body: { field, action } })).then((node) => {
    if (node.kind !== 'thread') throw new Error('the node is not a thread');
    return node;
  });
}

// ---------------------------------------------------------------- making a thread

/** The threads this page has just made, until the page that opens one takes it: what the answer to a creation says (the environment the thread
 * runs in) is what the first reads of the new thread's page would otherwise learn only from the opening, a stage later. */
const made = new Map<string, Thread>();

/** The openings of the threads made here, asked as their creation was answered, until the page that opens one takes the answer. */
const askedAhead = new Map<string, { user: string | null; reader: number | undefined; opening: Promise<ThreadOpening> }>();

/**
 * Remembers a thread this page has just made and asks its opening at once. The page that opens it is drawn only after the dialog that made it
 * has gone and the screen's first drawing is done (the better part of half a second of the main thread), and asked its opening after that: the
 * opening, which is the page's whole first wait, goes out as the creation is answered and the page takes its answer.
 */
export function rememberMadeThread(thread: Thread): void {
  made.set(thread.id, thread);
  const { userId, readerVersion } = client.session.getState();
  const opening = ok(api.GET('/threads/{id}/opening', { params: { path: { id: thread.id }, query: {} } }));
  // A failed ask is the page's to say: it asks again itself.
  opening.catch(() => undefined);
  askedAhead.set(thread.id, { user: userId, reader: readerVersion, opening });
}

/** The opening asked ahead for a thread made here, once, if it was asked for this reader. */
function takeOpeningAskedAhead(user: string | null, reader: number | undefined, id: string): Promise<ThreadOpening> | null {
  const held = askedAhead.get(id);
  askedAhead.delete(id);
  return held?.user === user && held.reader === reader ? held.opening : null;
}

/** The thread made here with this id, once: the page that opens it asks the reads that its answer already lets it ask. */
export function takeMadeThread(id: string): Thread | undefined {
  const thread = made.get(id);
  made.delete(id);
  return thread;
}

/** Makes a thread in a topic. The key of the act is made once, when the person acts. */
export function createThread(topicId: string, body: CreateThread, key: string): Promise<Thread> {
  return ok(api.POST('/topics/{id}/threads', { params: { path: { id: topicId } }, body, ...repeatable(key) }));
}

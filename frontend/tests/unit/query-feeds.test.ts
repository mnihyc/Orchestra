/** Native machine/job snapshots update only visible cached views; reconnects use the held cursor and never HTTP. */
import { QueryClient, QueryObserver } from '@tanstack/react-query';
import { describe, expect, it, vi } from 'vitest';
import { applyQueryFrame, installQueryFeeds, queryFeed, waitForJob } from '@/realtime/queryFeeds';
import type { FeedFrame, FeedListener, RealtimeSocket } from '@/realtime/socket';
import type { Job } from '@/generated/api-types';
import { deliverLiveValue, liveValue } from '@/api/liveValue';
import { feedSequences } from '@/api/cache';
import { detailEnvironment } from '../component/resource-detail-fixtures';
import { NetworkError } from '@/lib/requests';

function wire() {
  const listeners = new Map<string, FeedListener>();
  const unsubscribe = vi.fn();
  const subscribe = vi.fn((feed: string, listener: FeedListener) => { listeners.set(feed, listener); return { unsubscribe }; });
  return { listeners, subscribe, unsubscribe, socket: { subscribe } as unknown as RealtimeSocket };
}
const event = (data: Record<string, unknown>): Extract<FeedFrame, { op: 'event' }> => ({ op: 'event', id: 1, feed: 'env:e1:procs', data });
const sync = (seq: number, data: Record<string, unknown>): Extract<FeedFrame, { op: 'sync' }> => ({ op: 'sync', id: 1, feed: 'env:e1:procs', prev: seq - 1, seq, data });

it('reports an unavailable Ports read and clears the old snapshot', () => {
  const cache = new QueryClient(), live = wire();
  const key = ['environment-ports', 'ports-unavailable'];
  const feed = 'env:ports-unavailable:ports';
  const snapshot = { ports: [{ port: 3000 }] };
  cache.setQueryData(key, snapshot);
  const read = vi.fn(() => Promise.resolve(snapshot));
  const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
  const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
  try {
    expect(live.listeners.has(feed)).toBe(true);
    live.listeners.get(feed)?.onFrame({ op: 'error', id: 1, code: 'read_unavailable', detail: feed });
    expect(cache.getQueryState(key)?.error).toMatchObject({ status: 503, problem: { code: 'ports.unavailable' } });
    expect(cache.getQueryData(key)).toBeUndefined();
    expect(read).not.toHaveBeenCalled();
  } finally {
    off();
    stop();
    cache.clear();
  }
});

it('rereads schedule content on native topic changes without resubscribing in a loop or accepting a frame as a schedule', async () => {
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
  const key = ['topic-schedules', 'schedule-topic', ['reader', 1]], feed = 'topic:schedule-topic';
  const first = [{ id: 'schedule', revision: 1 }], next = [{ id: 'schedule', revision: 2 }];
  cache.setQueryData(key, first);
  const read = vi.fn(() => Promise.resolve(next));
  const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
  const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
  expect(queryFeed(key)).toEqual({ feed, invalidate: true }); expect(live.subscribe).toHaveBeenCalledOnce();
  live.listeners.get(feed)?.onFrame({ ...sync(2, { input_schedules: [{ id: 'forged-frame-content' }] }), feed });
  expect(cache.getQueryData(key)).toEqual(first);
  await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  expect(read).toHaveBeenCalledOnce(); expect(cache.getQueryData(key)).toEqual(next);
  expect(live.subscribe).toHaveBeenCalledOnce(); expect(live.listeners.get(feed)?.since()).toBe(2);
  live.listeners.get(feed)?.onFrame({ ...sync(2, {}), feed });
  expect(read).toHaveBeenCalledOnce();
  live.listeners.get(feed)?.onFrame({ ...sync(3, {}), feed });
  await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  expect(read).toHaveBeenCalledTimes(2); expect(live.subscribe).toHaveBeenCalledOnce();
  off(); await Promise.resolve(); stop(); cache.clear(); feedSequences.delete(feed);
});

it('does not read a topic\'s schedules again for a first frame that carries the very list the page holds', async () => {
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
  const key = ['topic-schedules', 'held-topic', ['reader', 1]], feed = 'topic:held-topic';
  const held = [{ id: 'schedule', revision: 1 }], changed = [{ id: 'schedule', revision: 2 }];
  cache.setQueryData(key, held);
  const read = vi.fn(() => Promise.resolve(changed));
  const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
  const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
  live.listeners.get(feed)?.onFrame({ ...sync(1, { input_schedules: held, complete: true }), feed });
  for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
  expect(read).not.toHaveBeenCalled(); expect(cache.getQueryData(key)).toEqual(held);
  // A frame that lists something else is only a signal: the page reads the list again.
  live.listeners.get(feed)?.onFrame({ ...sync(2, { input_schedules: changed, complete: true }), feed });
  for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
  expect(read).toHaveBeenCalledOnce(); expect(cache.getQueryData(key)).toEqual(changed);
  off(); stop(); cache.clear(); feedSequences.delete(feed);
});

it('uses an opening schedule cut as the subscription baseline and rereads only newer native content', async () => {
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
  const key = ['thread-pending-agent-schedules', 'thread', 'pending-topic', ['reader', 1]], feed = 'topic:pending-topic';
  const first = { seq: 4, items: [{ id: 'pending' }] }, next = { seq: 5, items: [] };
  cache.setQueryData(key, first); feedSequences.set(feed, 4);
  const read = vi.fn(() => Promise.resolve(next));
  const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
  const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
  expect(live.listeners.get(feed)?.since()).toBe(4);
  live.listeners.get(feed)?.onFrame({ ...sync(4, { input_schedules: [] }), feed });
  expect(read).not.toHaveBeenCalled(); expect(cache.getQueryData(key)).toEqual(first);
  live.listeners.get(feed)?.onFrame({ ...sync(5, { input_schedules: [{ id: 'unadmitted-content' }] }), feed });
  expect(cache.getQueryData(key)).toEqual(first);
  for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
  expect(read).toHaveBeenCalledOnce(); expect(cache.getQueryData(key)).toEqual(next);
  expect(live.subscribe).toHaveBeenCalledOnce();
  off(); stop(); cache.clear(); feedSequences.delete(feed);
});

it('repairs a pending subset behind an already advanced topic once per cut without retrying stale answers forever', async () => {
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
  const key = ['thread-pending-agent-schedules', 'thread', 'lagging-topic', ['reader', 1]], feed = 'topic:lagging-topic';
  const older = { seq: 3, items: [] }; cache.setQueryData(key, older); feedSequences.set(feed, 6);
  const read = vi.fn(() => Promise.resolve(older));
  const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
  const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
  for (let turn = 0; turn < 30; turn += 1) await Promise.resolve();
  expect(read).toHaveBeenCalledOnce(); expect(cache.getQueryState(key)?.fetchStatus).toBe('idle');
  expect(cache.getQueryData(key)).toEqual(older);
  off(); stop(); cache.clear(); feedSequences.delete(feed);
});

it('compares a newly visible pending subset with a newer HTTP cut even when a held socket cursor is older', async () => {
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
  const feed = 'topic:http-ahead-topic';
  const first = ['thread-pending-agent-schedules', 'first', 'http-ahead-topic', ['reader', 1]];
  const second = ['thread-pending-agent-schedules', 'second', 'http-ahead-topic', ['reader', 1]];
  let seq = 4; cache.setQueryData(first, { seq, items: [] }); feedSequences.set(feed, seq);
  const one = new QueryObserver(cache, { queryKey: first, queryFn: () => Promise.resolve({ seq, items: [] }), staleTime: Infinity });
  const offOne = one.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
  seq = 5; live.listeners.get(feed)?.onFrame({ ...sync(seq, {}), feed });
  for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
  seq = 8; feedSequences.set(feed, seq); cache.setQueryData(second, { seq: 6, items: [] });
  const read = vi.fn(() => Promise.resolve({ seq, items: [] }));
  const two = new QueryObserver(cache, { queryKey: second, queryFn: read, staleTime: Infinity });
  const offTwo = two.subscribe(() => undefined);
  for (let turn = 0; turn < 18; turn += 1) await Promise.resolve();
  expect(read).toHaveBeenCalledOnce(); expect(cache.getQueryData(second)).toEqual({ seq: 8, items: [] });
  offOne(); offTwo(); stop(); cache.clear(); feedSequences.delete(feed);
});

describe('visible subscriptions', () => {
  it('shares one canonical environment feed across two panes and rejects late HTTP and older native rows', async () => {
    const cache = new QueryClient(), live = wire(), key = ['environment', detailEnvironment.id];
    let finish!: (value: typeof detailEnvironment) => void;
    let aborted = false;
    const read = vi.fn(({ signal }: { signal: AbortSignal }) => {
      signal.addEventListener('abort', () => { aborted = true; });
      return new Promise<typeof detailEnvironment>((resolve) => { finish = resolve; });
    });
    const one = new QueryObserver(cache, { queryKey: key, queryFn: read });
    const two = new QueryObserver(cache, { queryKey: key, queryFn: read });
    const offOne = one.subscribe(() => undefined), offTwo = two.subscribe(() => undefined);
    const stop = installQueryFeeds(live.socket, cache), name = `env:${detailEnvironment.id}`;
    expect(live.subscribe).toHaveBeenCalledTimes(1); expect(read).toHaveBeenCalledTimes(1);
    const current = { ...detailEnvironment, generation: 2, revision: 2, seq: 2 };
    live.listeners.get(name)?.onFrame(sync(2, { environment: current, jobs: [] }));
    expect(aborted).toBe(true);
    finish(detailEnvironment); await Promise.resolve(); await Promise.resolve();
    live.listeners.get(name)?.onFrame(sync(1, { environment: detailEnvironment }));
    expect(cache.getQueryData(key)).toEqual(current);
    expect(live.listeners.get(name)?.since()).toBe(2);
    offOne(); await Promise.resolve(); expect(live.unsubscribe).not.toHaveBeenCalled();
    offTwo(); await Promise.resolve(); expect(live.unsubscribe).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledTimes(1);
    stop(); cache.clear(); feedSequences.delete(name);
  });
  it('retires a native authority projection at once, keeps the shown environment, and reloads its cut before resubscribing', async () => {
    const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
    const key = ['environment', detailEnvironment.id], name = `env:${detailEnvironment.id}`;
    const reads: { signal: AbortSignal; resolve: (value: typeof detailEnvironment) => void }[] = [];
    const read = vi.fn(({ signal }: { signal: AbortSignal }) => new Promise<typeof detailEnvironment>((resolve) => reads.push({ signal, resolve })));
    cache.setQueryData(key, detailEnvironment); feedSequences.set(name, 1);
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    const former = reads[0]!;
    live.listeners.get(name)?.onFrame({ op: 'resync', id: 1, feed: name, reload: true });
    expect(former.signal.aborted).toBe(true);
    // What the page shows stays on screen until the fresh cut replaces it.
    expect(cache.getQueryData(key)).toEqual(detailEnvironment);
    expect(reads).toHaveLength(2);
    expect(live.subscribe).toHaveBeenCalledTimes(1);
    former.resolve({ ...detailEnvironment, name: 'late answer of the former authority' });
    for (let turn = 0; turn < 8; turn += 1) await Promise.resolve();
    expect(cache.getQueryData(key)).toEqual(detailEnvironment);
    const current = { ...detailEnvironment, generation: 2, revision: 2, seq: 2 };
    feedSequences.set(name, 2); reads[1]!.resolve(current);
    for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
    expect(cache.getQueryData(key)).toEqual(current);
    expect(live.subscribe).toHaveBeenCalledTimes(2);
    expect(live.listeners.get(name)?.since()).toBe(2);
    off(); stop(); cache.clear(); feedSequences.delete(name);
  });

  it('takes an environment out of the lists that hold it when its feed says it is gone, and leaves the other rows', () => {
    const cache = new QueryClient(), live = wire();
    const key = ['environment', detailEnvironment.id], name = `env:${detailEnvironment.id}`;
    const other = { ...detailEnvironment, id: 'another-environment', name: 'Another workspace' };
    cache.setQueryData(['environments'], [detailEnvironment, other]);
    cache.setQueryData(key, detailEnvironment);
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: vi.fn(() => Promise.resolve(detailEnvironment)), staleTime: Infinity });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    live.listeners.get(name)?.onFrame({ op: 'closed', id: 1, feed: name, reason: 'deleted' });
    expect(cache.getQueryData<{ id: string }[]>(['environments'])?.map((row) => row.id)).toEqual(['another-environment']);
    expect(cache.getQueryState(key)?.error).toMatchObject({ status: 404 });
    off(); stop(); cache.clear(); feedSequences.delete(name);
  });

  it('rejoins a complete native snapshot at the same sequence without HTTP, keeps the shown one until then and removes hidden former projections', () => {
    const cache = new QueryClient(), live = wire();
    const key = ['processes', 'e1'], hidden = ['processes', 'e1', 'hidden'], other = ['processes', 'e2'];
    const former = { as_of: 'before', processes: [{ pid: 12 }] };
    const current = { as_of: 'now', processes: [] };
    const read = vi.fn(() => Promise.resolve(former));
    for (const one of [key, hidden, other]) cache.setQueryData(one, former);
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    live.listeners.get('env:e1:procs')?.onFrame(sync(7, former));
    live.listeners.get('env:e1:procs')?.onFrame({ op: 'resync', id: 1, feed: 'env:e1:procs', reload: true });
    expect(cache.getQueryData(key)).toEqual(former);
    expect(cache.getQueryData(hidden)).toBeUndefined();
    expect(cache.getQueryData(other)).toEqual(former);
    expect(live.listeners.get('env:e1:procs')?.since()).toBeNull();
    live.listeners.get('env:e1:procs')?.onFrame(sync(7, current));
    expect(cache.getQueryData(key)).toEqual(current);
    expect(read).not.toHaveBeenCalled();
    off(); stop(); cache.clear();
  });

  it('waits for an already pending HTTP baseline on reload acknowledgement and never starts a duplicate read', async () => {
    const cache = new QueryClient(), live = wire(), key = ['environment', detailEnvironment.id], name = `env:${detailEnvironment.id}`;
    let finish!: (value: typeof detailEnvironment) => void;
    const read = vi.fn(() => new Promise<typeof detailEnvironment>((resolve) => { finish = resolve; }));
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    live.listeners.get(name)?.onFrame({ op: 'subscribed', id: 1, feed: name, seq: 1, mode: 'reload' });
    expect(read).toHaveBeenCalledTimes(1);
    feedSequences.set(name, 1); finish(detailEnvironment);
    for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
    expect(live.subscribe).toHaveBeenCalledTimes(2);
    expect(live.listeners.get(name)?.since()).toBe(1);
    expect(read).toHaveBeenCalledTimes(1);
    off(); stop(); cache.clear(); feedSequences.delete(name);
  });

  it('keeps a refused authority baseline empty without a repair loop until the visible owner retries', async () => {
    const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
    const key = ['environment', detailEnvironment.id], name = `env:${detailEnvironment.id}`;
    cache.setQueryData(key, detailEnvironment); feedSequences.set(name, 1);
    const read = vi.fn().mockRejectedValueOnce(new Error('reader refused')).mockResolvedValue(detailEnvironment);
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    live.listeners.get(name)?.onFrame({ op: 'resync', id: 1, feed: name, reload: true });
    for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
    expect(cache.getQueryData(key)).toBeUndefined();
    expect(cache.getQueryState(key)?.status).toBe('error');
    expect(read).toHaveBeenCalledTimes(1);
    expect(live.subscribe).toHaveBeenCalledTimes(1);
    await observer.refetch();
    for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
    expect(cache.getQueryData(key)).toEqual(detailEnvironment);
    expect(read).toHaveBeenCalledTimes(2);
    off(); stop(); cache.clear(); feedSequences.delete(name);
  });

  it('keeps the shown environment when its authority re-read fails for the line, and says that it failed', async () => {
    const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } }), live = wire();
    const key = ['environment', detailEnvironment.id], name = `env:${detailEnvironment.id}`;
    cache.setQueryData(key, detailEnvironment); feedSequences.set(name, 1);
    const read = vi.fn().mockRejectedValueOnce(new NetworkError('failed'));
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    live.listeners.get(name)?.onFrame({ op: 'resync', id: 1, feed: name, reload: true });
    for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
    expect(cache.getQueryData(key)).toEqual(detailEnvironment);
    expect(cache.getQueryState(key)?.error).toBeInstanceOf(NetworkError);
    off(); stop(); cache.clear(); feedSequences.delete(name);
  });

  it('refreshes the browser capability baseline before partial native lists can reuse an old privileged view', async () => {
    const cache = new QueryClient(), live = wire(), key = ['environment-browsers', 'e1'];
    const previous = { support: { programs: ['old-private-program'] }, browsers: [], profiles: [{ id: 'private' }],
      presets: [], profiles_dir: '/private', off: null, limit: { open: 0, max: 3 } };
    const current = { ...previous, support: { programs: [] }, profiles: [], profiles_dir: null, limit: { open: 0, max: 0 } };
    cache.setQueryData(key, previous);
    const read = vi.fn(() => Promise.resolve(current));
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
    const off = observer.subscribe(() => undefined), stop = installQueryFeeds(live.socket, cache);
    live.listeners.get('env:e1:browsers')?.onFrame({ op: 'resync', id: 1, feed: 'env:e1:browsers', reload: true });
    // Shown until the fresh baseline replaces it; no partial frame is merged into it meanwhile (the feed rejoins after the read).
    expect(cache.getQueryData(key)).toEqual(previous);
    expect(live.subscribe).toHaveBeenCalledTimes(1);
    for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
    expect(read).toHaveBeenCalledTimes(1);
    expect(cache.getQueryData(key)).toEqual(current);
    live.listeners.get('env:e1:browsers')?.onFrame(event({ browsers: [], profiles: [] }));
    expect(cache.getQueryData(key)).toEqual(current);
    off(); stop(); cache.clear();
  });

  it('answers the initial read over the native subscription and releases a closed view’s pending read', async () => {
    const cache=new QueryClient();const live=wire();const key=['processes','e1'];
    const initial=liveValue(key,new AbortController().signal);
    const observer=new QueryObserver(cache,{queryKey:key,queryFn:()=>initial});
    const off=observer.subscribe(()=>undefined);const stop=installQueryFeeds(live.socket,cache);
    const value={as_of:'now',processes:[{pid:12}]};
    live.listeners.get('env:e1:procs')?.onFrame(event(value));
    await expect(initial).resolves.toEqual(value);
    const abort=new AbortController();const pending=liveValue(['job','cancelled-view'],abort.signal);
    const refused=expect(pending).rejects.toMatchObject({name:'AbortError'});abort.abort();await refused;
    deliverLiveValue(['job','cancelled-view'],{id:'late'});
    off();stop();cache.clear();
  });

  it('keeps health on its own lightweight scoped feed and never subscribes to request rows', () => {
    const cache=new QueryClient();const key=['usage','health','p1'];
    expect(queryFeed(key)?.feed).toBe('usage:provider:p1:health');
    const health={since:'now',recent:{requests:12},baseline:{requests:32},errors:false,first_output:true};
    applyQueryFrame(cache,key,event({health}));
    expect(cache.getQueryData(key)).toEqual(health);
    expect(queryFeed(['workspace-git','e1','t1'])?.feed).toBe('thread:t1:git');
    cache.clear();
  });

  it('shares a source, stops it as soon as hidden, and resumes from its last sequence', async () => {
    const cache = new QueryClient(); const live = wire();
    const key = ['processes', 'e1', 't1'];
    const read = vi.fn(() => Promise.resolve({ as_of: 'before', processes: [] }));
    cache.setQueryData(key, { as_of: 'before', processes: [] });
    const one = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
    const two = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: Infinity });
    const offOne = one.subscribe(() => undefined); const offTwo = two.subscribe(() => undefined);
    const stop = installQueryFeeds(live.socket, cache);
    expect(live.subscribe).toHaveBeenCalledTimes(1);
    live.listeners.get('env:e1:procs')?.onFrame(sync(7, { as_of: 'now', processes: [{ pid: 12 }] }));
    expect(cache.getQueryData(key)).toEqual({ as_of: 'now', processes: [{ pid: 12 }] });
    expect(live.listeners.get('env:e1:procs')?.since()).toBe(7);
    offOne(); offTwo(); await Promise.resolve();
    expect(live.unsubscribe).toHaveBeenCalledTimes(1);
    const offAgain = one.subscribe(() => undefined); await Promise.resolve();
    expect(live.subscribe).toHaveBeenCalledTimes(2);
    expect(live.listeners.get('env:e1:procs')?.since()).toBe(7);
    expect(read).not.toHaveBeenCalled();
    offAgain(); stop(); cache.clear();
  });

  it('subscribes no query whose observer is disabled', () => {
    const cache = new QueryClient(); const live = wire();
    const observer = new QueryObserver(cache, { queryKey: ['processes', 'e1', null], queryFn: () => Promise.resolve([]), enabled: false });
    const off = observer.subscribe(() => undefined); const stop = installQueryFeeds(live.socket, cache);
    expect(live.subscribe).not.toHaveBeenCalled();
    off(); stop(); cache.clear();
  });

  it('decodes the native terminal pages and appends resource samples without dropping history', () => {
    const cache = new QueryClient();
    const open = ['terminals', 'e1', 't1']; const closed = [...open, 'closed'];
    const terminal = { id: 'shell-1' };
    const frame = event({ open: { items: [terminal], next_cursor: null }, closed: { items: [], next_cursor: null } });
    applyQueryFrame(cache, open, frame); applyQueryFrame(cache, closed, frame);
    expect(cache.getQueryData(open)).toEqual([terminal]); expect(cache.getQueryData(closed)).toEqual([]);
    const key = ['resources', 'e1', 't1', 60];
    const first = { at: '2026-10-15T15:30:00Z', cpu_percent: 10 };
    const next = { at: '2026-10-15T15:30:05Z', cpu_percent: 20 };
    cache.setQueryData(key, [first]);
    applyQueryFrame(cache, key, event(next)); applyQueryFrame(cache, key, event(next));
    expect(cache.getQueryData(key)).toEqual([first, next]);
    expect(queryFeed(['workspace-git', 'e1'])?.feed).toBe('env:e1:git:');
    cache.clear();
  });

  it('waits for a fork’s own job result without a timer or another request', async () => {
    const cache = new QueryClient(); const live = wire();
    const job = { id: 'j1', state: 'running', progress: { percent: 1, phase: 'copy' }, result: null } as unknown as Job;
    const stop = installQueryFeeds(live.socket, cache);
    const waiting = waitForJob(cache, job);
    await Promise.resolve();
    const ended = { ...job, state: 'succeeded', progress: { percent: 100, phase: 'done' } };
    live.listeners.get('job:j1')?.onFrame(sync(8, { job: ended }));
    expect(await waiting).toEqual(ended);
    expect(live.unsubscribe).toHaveBeenCalledTimes(1);
    expect(cache.getQueryData(['job', 'j1'])).toEqual(ended);
    stop(); cache.clear();
  });
});

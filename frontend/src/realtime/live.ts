/** The live connection of the application: its one socket, tied to the session, and the feeds that views follow through it.
 *
 * The socket lives as long as somebody is signed in: it starts when they sign in, says who it is
 * again whenever their token is renewed, and ends, with everything it delivered, when they sign
 * out. A view says which feed it shows by a hook, and the feed is followed for as long as any view
 * does.
 */
import { QueryObserver, useQueryClient } from '@tanstack/react-query';
import { supersededRead } from '@/api/reads';
import { isThreadDisplay } from '@/lib/threadDisplay';
import { useCallback, useEffect, useMemo, useRef } from 'react';
import { useStore } from 'zustand';

import { applyChanges, type Change, followWith, people, resourceChanges, threadMcpChanges, threadRowChanges, treeChanges, userEventChanges } from '@/api/acts';
import { feedSequences, record } from '@/api/cache';
import { client, serverAnswers } from '@/api/client';
import { capturePeopleHint } from '@/api/peopleChanges';
import { scheduledReads } from '@/api/readScheduler';
import { admittedOrOffline, dispatchPersonalEvent, followPersonalSource, retakePersonalBaseline, retirePersonalEvents } from '@/realtime/personalSource';
import { fetchTreePage, treePageKey, type TreeReply, type TreeSelection } from '@/api/nodes';
import { readFreshness } from '@/api/freshness';
import { useAppearance } from '@/lib/appearance';
import { openAheadOf } from '@/features/navigation/beginning';
import { createHierarchyFeeds, hierarchySearchKey } from '@/realtime/treeFeed';
import { fetchDocumentSync } from '@/api/documents';
import { adoptDocumentSummaryOpening } from '@/api/summarySnapshots';
import { summaryReaderKey } from '@/api/summaryReader';
import { fetchNotifications, fetchSummary } from '@/api/notifications';
import { queryClient } from '@/api/query';
import { sayDeleted } from '@/api/shortcuts';
import { wantedResourceFeeds } from '@/realtime/resourceWants';
import { sessionsQuery } from '@/api/users';
import { fetchItem, parametersQuery } from '@/api/threads';
import { captureThreadRead } from '@/api/threadRead';
import { useThreadReadRef } from '@/realtime/threadReadContext';
import { isDefaultThreadRead, threadReadRegistryKey, threadReadTarget, type ThreadReadTarget } from '@/realtime/threadScope';
import { applyThreadFeedRows, coordinateThreadReads, createThreadReadFeed, forgetThreadRead as forgetRead, type ThreadFeedData } from '@/realtime/threadFeed';
import type { HierarchySort, NodeKind, DocumentBlock, DocumentDiscussion, DocumentRef, Meta, Notification, PersonalRevision, Thread, ThreadParameters, UserRef } from '@/generated/api-types';
import { createRealtimeSocket, type SocketStatus, type Subscription } from '@/realtime/socket';
import { type DocumentRows, documentStateNow, documentWriter } from '@/realtime/stores/document';
import { useViewReadsReady } from '@/features/workbench/KeptQueries';
import { useKeptModel } from '@/features/workbench/KeptModels';
import { useViewShown } from '@/features/workbench/viewOpening';
import { setGapHandler, tellThreadsReturned, threadReadOnly, threadsClosedIn, threadViewOf, threadWriter } from '@/realtime/stores/thread';
import { treeWriter, useOrgStructure, useTreeStore } from '@/realtime/stores/tree';
import { type Counters, onUserEvent, tellUserEvent, useUserStore, userWriter } from '@/realtime/stores/user';
import { outsideQuery } from '@/api/away';
import { type DurableFeed, FeedRegistry, followFeed, loadWithRetries, UNSUBSCRIBE_AFTER_MS } from '@/realtime/sync';
import { installQueryFeeds } from '@/realtime/queryFeeds';
import { readAgainFollows } from '@/api/readAgain';
import { clearResourceFollowing, setResourceFollowing } from '@/realtime/resourceFollowing';

export const socket = createRealtimeSocket({
  quality: () => queryClient.getQueryData<Meta>(['meta'])?.interface_defaults.connection_quality,
  token: client.accessToken,
  renew: client.renew,
  // The session is over on the server: asking for a token finds that out, and the page follows.
  onSuspended: () => void client.renew().catch(() => undefined),
  // While the line is down, the API's health address says when the server answers again.
  probe: serverAnswers,
});

const hierarchy=createHierarchyFeeds(socket,(org,rows,parent)=>{
  const held=useTreeStore.getState().byOrg.get(org);
  if(held?.loaded!==true)return;
  // What the open branch held that its page has no more: moved, deleted, or no longer the reader's to see.
  const now=new Set(rows.map((row)=>row.id));
  settle(treeChanges(held.nodes,rows,[...held.branches?.get(parent)?.rows??[]].filter((id)=>!now.has(id))));
},(org)=>openAheadOf(client.session.getState().userId,org));

// A wait that only the live connection can end reads again by itself, and reads more often while the connection is not up.
readAgainFollows(() => socket.status.getState().phase === 'ready');

export const feeds = new FeedRegistry();
let stopQueryFeeds = installQueryFeeds(socket, queryClient);

client.onSession((event) => {
  if (event.type === 'signed_in') {
    // adopt() can replace a person without an intervening signed_out event. A subscription
    // captured for the new reader must never travel on the former person's authenticated socket.
    personalSource?.stop(); personalSource = null; retirePersonalEvents();
    personalJoined = false; personalRevision = null; firstJoin = false;
    scheduledReads.advance();
    socket.stop();
    stopQueryFeeds();
    feedSequences.clear();
    threadWriter.rebaseAll(client.session.getState().readerVersion);
    feeds.rebase();
    stopQueryFeeds = installQueryFeeds(socket, queryClient);
    socket.start();
  }
  else if (event.type === 'renewed') socket.reauth();
  else {
    personalSource?.stop(); personalSource = null; retirePersonalEvents();
    personalJoined = false; personalRevision = null; firstJoin = false;
    scheduledReads.advance();
    socket.stop();
    stopQueryFeeds();
    feedSequences.clear();
    feeds.clear();
    treeWriter.clear();
    threadWriter.clear();
    documentWriter.clear();
    userWriter.clear();
  }
});

// Proof updates the same server-side session the socket uses. Its recorded access refusals
// identify the feeds to ask for again; an ordinary token renewal grants no such retry.
client.onAct((act) => {
  if (act.method === 'POST' && (act.path === '/me/second-step/verify' || act.path === '/me/totp/enable')) socket.retryRefused();
});

// A session that was found before this module arrived is a session all the same.
if (client.session.getState().status === 'signed_in') socket.start();

if (typeof window !== 'undefined') {
  // The browser says the line is back: connect now, and do not wait out the pause.
  window.addEventListener('online', () => socket.wake());
}

/** How the connection stands: for the status bar and the notice above the work. */
export function useSocketStatus(): SocketStatus {
  return useStore(socket.status);
}

// ---------------------------------------------------------------- what others changed, told to the views

/**
 * How long changes told by the live connection are collected before the views ask again: a burst of frames (a
 * thread that runs restamps its row many times a second) is one question. The same pause as a person's typing
 * in a search is waited for, which nobody notices as a delay.
 */
const SETTLE_MS = 400;

let settling: Change[] = [];
let settlingReader: number | undefined;
let settleTimer: ReturnType<typeof setTimeout> | undefined;

/** Applies what the live connection says changed, through the registry of acts, once a burst has settled. */
function settle(changes: readonly Change[]): void {
  if (changes.length === 0) return;
  const reader = client.session.getState().readerVersion;
  if (reader !== settlingReader) { settling = []; settlingReader = reader; }
  settling.push(...changes.map((change) => 'people' in change ? { ...change, cut: capturePeopleHint(queryClient) } : change));
  if (settleTimer !== undefined) return;
  settleTimer = setTimeout(() => {
    const gathered = settling;
    settling = [];
    settleTimer = undefined;
    if (client.session.getState().readerVersion === settlingReader) void applyChanges(gathered);
  }, SETTLE_MS);
}

/**
 * What a person changed in how a thread runs (its model, its effort, a setting) is read again at once, the reads together. A control
 * of another window may be showing it open, and a choice is made once: it has no burst to gather, and the pause that gathers one
 * (a running thread restamps its row many times a second) would stand between the person who chose and the person who looks.
 */
function settleAtOnce(changes: readonly Change[]): void {
  for (const change of changes) void applyChanges([change]);
}

/**
 * The model and the effort that the row carries are written into the parameters held of the thread, so that a control open on them
 * shows them as the row does and does not wait for the read; what depends on them (the speed, the access, the context) is read again.
 */
function carryChoice(row: Thread, earlier: Thread): void {
  if (row.model === earlier.model && row.effort === earlier.effort) return;
  queryClient.setQueryData<ThreadParameters>(parametersQuery(row.id).queryKey, (held) => held === undefined ? undefined : {
    ...held,
    ...(row.model === earlier.model ? {} : { model: { ...held.model, value: row.model } }),
    ...(row.effort === earlier.effort ? {} : { effort: { ...held.effort, value: row.effort } }),
  });
}

/** How long a feed that was started ahead of its view is held for it, unless the view takes it over or lets go sooner. */
export const WARM_HOLD_MS = 30_000;

/** A release that happens once: at the call, or when `ms` have passed. */
function holdFor(release: () => void, ms: number): () => void {
  const timer = setTimeout(release, ms);
  return () => { clearTimeout(timer); release(); };
}

const treeKey = (orgId: string) => `org:${orgId}`;

function treeFeed(orgId:string) {
  const stop=hierarchy.watch(orgId,orgId);
  return {stop,lastSeq:()=>useTreeStore.getState().byOrg.get(orgId)?.lastSeq ?? null,
    reload:()=>hierarchy.refresh(orgId),refresh:()=>hierarchy.refresh(orgId)};
}

/** Names the places a view will open in the tree of `orgId`, and the kinds a first visit opens: the next first read of a
 * branch of that org brings their first pages too. */
export function openOrgTreeAhead(orgId: string, open: { places: readonly string[]; kinds: readonly string[] }): void {
  hierarchy.openAhead(orgId, open.places, open.kinds);
}

/** Names the places whose first pages ride in the root's next first read of `orgId`, in its own request: what the page in view lists of its own place. */
export function openOrgTreeWith(orgId: string, places: readonly string[]): void {
  hierarchy.openWith(orgId, places);
}

/** Follows the tree of a root org for as long as the calling view is shown. */
export function useOrgTreeFeed(orgId: string | null,orderSignal?:string): void {
  // The reader's language as their session gave it, before its words have come: the tree's first read (made at the start)
  // and this view ask in the same language, so the tree is read once.
  const locale=useAppearance((state)=>state.locale);
  useKeptModel(orgId, retainOrgTree);
  const ready = useViewReadsReady();
  useEffect(() => {
    if (orgId === null || !ready) return;
    hierarchy.configure(orgId,{sort:'navigation',locale},orderSignal);
    return feeds.use(
      treeKey(orgId),
      () => treeFeed(orgId),
      () => treeWriter.evict(orgId),
    );
  }, [orgId, ready,locale,orderSignal]);
}

/** Keeps an open view's tree rows without following or polling them. */
export function retainOrgTree(orgId: string): () => void {
  return feeds.hold(treeKey(orgId), () => treeWriter.evict(orgId));
}

/**
 * Starts following a root org's tree before any view shows it, and keeps it for `holdMs` for the view that comes: the left
 * bar finds it under way, or loaded, instead of starting it. What is returned lets go of it earlier; the registry then keeps
 * the follower a little longer for a view that is about to show it.
 */
export function warmOrgTree(orgId: string, holdMs = WARM_HOLD_MS, open?: { places: readonly string[]; kinds: readonly string[] }): () => void {
  hierarchy.configure(orgId,{sort:'navigation',locale:useAppearance.getState().locale});
  // The tree's first read brings the places the view will open, instead of one level after another.
  if(open!==undefined)hierarchy.openAhead(orgId,open.places,open.kinds);
  const reader = client.session.getState();
  const release = feeds.use(treeKey(orgId), () => treeFeed(orgId), () => treeWriter.evict(orgId));
  let stop: () => void = () => undefined;
  const retire = holdFor(() => { stop(); release(); }, holdMs);
  stop = client.session.subscribe((state) => {
    if (state.userId !== reader.userId || state.readerVersion !== reader.readerVersion) retire();
  });
  return retire;
}

/** Loads a tree again from nothing, when its reader asks after a failure. */
export function reloadOrgTree(orgId: string): void {
  feeds.reload(treeKey(orgId));
}

/**
 * Asks a followed tree for what changed since it was last read. A screen does this after an act of
 * its own, so that the left bar shows it whether or not the live connection says the same.
 */
export function refreshOrgTree(orgId: string): void {
  feeds.refresh(treeKey(orgId));
}

/** Follows the places named for as long as the calling view is shown, so that the rows in them (a list of recent threads, say) are kept current as the tree's own rows are. */
export function useFollowedPlaces(orgId:string|null, places:string):void {
  const ready=useViewReadsReady();
  useEffect(()=>{
    if(orgId===null||!ready||places==='')return;
    const stops=places.split(',').map((id)=>hierarchy.watch(orgId,id));
    return()=>{for(const stop of stops)stop();};
  },[orgId,ready,places]);
}

/** Only visible expanded paths own descendants; hidden views retain their last shape without reads. */
export function useScopedTreeBranches(orgId:string|null, expanded:ReadonlySet<string>, currentId:string|null, filter:string, addressBranches:readonly string[] = [], openKinds:readonly string[] = []):void {
  const cache = useQueryClient();
  // The tree as it stood when its structure last changed: what is read of it is where each place lies, and a thread's state is none of it.
  const structure=useOrgStructure(orgId);
  const tree=orgId===null?undefined:structure;
  const watching=useRef(new Map<string,{org:string;release:()=>void}>());
  // A branch the view lets go while it repaints, or while the rows above it are replaced, is mostly wanted again at once:
  // it is kept for as long as a followed feed is, and only then let go, so that its read is neither cut off nor asked again.
  const leaving=useRef(new Map<string,ReturnType<typeof setTimeout>>());
  const ready=useViewReadsReady();
  const readyNow=useRef(ready);
  useEffect(()=>{readyNow.current=ready;},[ready]);
  const reader=useStore(client.session,(state)=>state.readerVersion);
  const revealedAddress=useRef<{address:string;opening:object|undefined}|null>(null);
  const wantedKey=[...expanded].sort().join(',');
  // What the effect below reads of the tree is where each open place lies, so a write that changes nothing of that (a place's
  // folded facts, say, which a change far below makes in every window above it) does not run it again.
  const nodes=tree?.nodes;
  const laysKey=useMemo(()=>{
    let key='';
    for(const id of expanded){const node=nodes?.get(id);key+=`${id}>${node===undefined?'?':node.parent_id??'-'}|`;}
    return key;
  },[expanded,nodes]);
  const addressKey = addressBranches.join(',');
  const kindsKey = openKinds.join(',');
  const needle=filter.trim();
  useEffect(()=>{
    const held=watching.current;
    const wanted=new Map<string,()=>()=>void>();
    if(orgId!==null && ready) {
      // The places this view keeps open come with the next branch read of the org, instead of one level after another.
      hierarchy.openAhead(orgId,[...new Set([...addressKey.split(','),...wantedKey.split(',')].filter((id)=>id!==''&&id!==orgId))],openKinds.length===0?[]:kindsKey.split(','));
      for(const id of wantedKey.split(',').filter(Boolean)) {
        const node=tree?.nodes.get(id);if(node===undefined)continue;
        let at=node.parent_id,visible=true;const seen=new Set<string>();
        while(at!==null && at!==orgId && !seen.has(at)) {
          if(!expanded.has(at)){visible=false;break;}seen.add(at);at=tree?.nodes.get(at)?.parent_id??null;
        }
        if(visible && id!==orgId)wanted.set(id,()=>hierarchy.watch(orgId,id));
      }
      for(const id of addressKey.split(',').filter(Boolean))wanted.set(id,()=>hierarchy.watch(orgId,id));
      if(needle!=='') {const key=hierarchySearchKey(needle);wanted.set(key,()=>hierarchy.watch(orgId,key,{q:needle}));}
    }
    const retired=[...held].filter(([id,item])=>item.org!==orgId || !wanted.has(id));
    for(const [id,item] of retired) {
      // A view that is only hidden (no org shown) lets its branches go after the same grace as a repaint, so that showing it
      // again at once finds them followed and current instead of reading them anew; another org's branches go at once.
      if(orgId!==null && item.org!==orgId || id.startsWith('search:')) {
        clearTimeout(leaving.current.get(id));leaving.current.delete(id);
        item.release();held.delete(id);
        if(orgId!==null && ready && item.org===orgId)treeWriter.forgetBranch(orgId,id);
        continue;
      }
      if(leaving.current.has(id))continue;
      const org=item.org,hidden=orgId===null;
      leaving.current.set(id,setTimeout(()=>{
        leaving.current.delete(id);
        const current=held.get(id);
        if(current?.org!==org)return;
        current.release();held.delete(id);
        if(readyNow.current&&!hidden)treeWriter.releaseBranch(org,id);
      },UNSUBSCRIBE_AFTER_MS));
    }
    for(const [id,start] of wanted) {
      clearTimeout(leaving.current.get(id));leaving.current.delete(id);
      if(!held.has(id) && orgId!==null)held.set(id,{org:orgId,release:start()});
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `laysKey` stands for the parts of `tree.nodes` and `expanded` it reads.
  },[orgId,ready,wantedKey,needle,laysKey,addressKey,kindsKey,openKinds.length]);
  useEffect(()=>()=>{
    for(const timer of leaving.current.values())clearTimeout(timer);
    leaving.current.clear();
    // A view paused while it is hidden lets its places go after the same grace as a repaint, so that showing it again at once finds them followed.
    for(const [id,item] of watching.current)leaving.current.set(id,setTimeout(()=>{
      leaving.current.delete(id);
      if(watching.current.get(id)===item){item.release();watching.current.delete(id);}
    },UNSUBSCRIBE_AFTER_MS));
  },[]);
  useEffect(()=>{
    if(orgId===null||currentId===null||currentId===orgId||!ready)return;
    const address=JSON.stringify([reader,orgId,currentId]);
    const current=useTreeStore.getState().byOrg.get(orgId),opening=tree?.opening;
    const previous=revealedAddress.current;
    if(previous?.address===address&&previous.opening===opening)return;
    if(opening!==undefined&&current?.nodes.has(currentId)&&previous?.address!==address){revealedAddress.current={address,opening};return;}
    if(opening===undefined){treeWriter.begin(orgId);return;}
    const selection={path_to:currentId},key=treePageKey(orgId,selection,reader);
    const observer=new QueryObserver(cache,{
      queryKey:key,
      queryFn:({signal})=>fetchTreePage(orgId,selection,signal),
      enabled:false,retry:false,
    });
    let watching=true;
    const stop=observer.subscribe(()=>undefined);
    // The thread's own icon reads the same way to it: an answer still current by the reads' own freshness is taken as it is,
    // and either reader's read on its way is shared, so that the way is asked once.
    const known=cache.getQueryState(key);
    const answer:Promise<{error:unknown;data:TreeReply|undefined}>=known?.status==='success'&&Date.now()-known.dataUpdatedAt<readFreshness(key)
      ?Promise.resolve({error:null,data:cache.getQueryData<TreeReply>(key)})
      :observer.refetch({cancelRefetch:false}).then((result)=>({error:result.isError?result.error:null,data:result.data}));
    void answer.then(({error,data})=>{
      if(!watching || reader!==client.session.getState().readerVersion || useTreeStore.getState().byOrg.get(orgId)?.opening!==opening)return;
      if(error!==null){revealedAddress.current=null;treeWriter.failed(orgId,error);}
      else if(data){revealedAddress.current={address,opening};treeWriter.reveal(orgId,data.nodes,data.seq);}
    });
    return()=>{watching=false;stop();};
  },[orgId,currentId,ready,tree?.opening,reader,cache]);
}

export function loadMoreTree(orgId:string,parent:string):void {hierarchy.more(orgId,parent);}

/** What one watch of "everything below a place" is, as the screens that share it see it. */
export interface TreeBelow { loaded: boolean; complete: boolean; error: unknown }
export interface TreeBelowOptions { kind?: NodeKind; sort?: HierarchySort; limit?: number; pages?: number }
/** The pages read for one place by default: the bound the Export dialog already puts on its documents. */
const BELOW_PAGES = 10;

/** The key of the branch that holds the rows below a place: one per place, kind and order, whoever asks. */
export const treeBelowKey = (placeId: string, options: Pick<TreeBelowOptions, 'kind' | 'sort'> = {}): string =>
  `below:${placeId}${options.kind === undefined ? '' : `:${options.kind}`}${options.sort === undefined ? '' : `:${options.sort}`}`;

const belowUsers = new Map<string, { users: number; release: () => void; asked: number; askedFrom: string | null }>();

/** One watch per org and key, shared by every user of it; its rows go when the last user leaves, as a search's do. */
function watchBelow(orgId: string, key: string, selection: TreeSelection): () => void {
  const id = JSON.stringify([orgId, key]);
  let entry = belowUsers.get(id);
  if (entry === undefined) { entry = { users: 0, release: hierarchy.watch(orgId, key, selection), asked: 1, askedFrom: null }; belowUsers.set(id, entry); }
  entry.users += 1;
  const held = entry;
  let active = true;
  return () => {
    if (!active) return;
    active = false;
    held.users -= 1;
    if (held.users > 0) return;
    belowUsers.delete(id);
    held.release();
    // A place the left bar (or another view) still follows keeps its level.
    if (!hierarchy.followed(orgId, key)) treeWriter.forgetBranch(orgId, key);
  };
}

/**
 * Follows everything below a place (its threads, its folders, its topics), whether or not the left bar has that place
 * open, for as long as the calling view is shown. The rows land in the org's tree store, with the places that lead to them.
 * It reads further pages by itself, up to `pages` (ten), and says whether it has everything or stopped at the bound.
 */
export function useTreeBelow(orgId: string | null, placeId: string | null, options: TreeBelowOptions = {}): TreeBelow {
  const { kind, sort, limit, pages = BELOW_PAGES } = options;
  const key = placeId === null ? null : treeBelowKey(placeId, { ...(kind === undefined ? {} : { kind }), ...(sort === undefined ? {} : { sort }) });
  const selection = useMemo(() => placeId === null ? null : { below_id: placeId, ...(kind === undefined ? {} : { kind }), ...(sort === undefined ? {} : { sort }), ...(limit === undefined ? {} : { limit }) }, [placeId, kind, sort, limit]);
  return useBranchWatch(orgId, key, selection, pages);
}

/**
 * Follows the places directly in a place (a topic's threads), whether or not the left bar has that place open, for as long as
 * the calling view is shown. It is the branch the left bar holds for the place when it is open, so the two share one read; and
 * where the page's first visit of an org names the place (`openOrgTreeWith`), that read came with the root's own.
 */
export function useTreeChildren(orgId: string | null, placeId: string | null, options: Pick<TreeBelowOptions, 'pages'> = {}): TreeBelow {
  const selection = useMemo(() => placeId === null ? null : { parent_id: placeId }, [placeId]);
  return useBranchWatch(orgId, placeId, selection, options.pages ?? BELOW_PAGES);
}

/**
 * Follows the places of an org whose names hold the words (the first page of what the server finds: the person narrows the
 * words), for as long as the calling view is shown. Nothing is read for empty words.
 */
export function useTreeFind(orgId: string | null, words: string, options: { kind?: NodeKind } = {}): TreeBelow {
  const needle = words.trim();
  const { kind } = options;
  const key = needle === '' ? null : `find:${needle}${kind === undefined ? '' : `:${kind}`}`;
  const selection = useMemo(() => needle === '' ? null : { q: needle, ...(kind === undefined ? {} : { kind }) }, [needle, kind]);
  return useBranchWatch(orgId, key, selection, 1);
}

/** The watch of one branch of the org's tree under a key of its own, with the pages it reads and what it has come to. */
function useBranchWatch(orgId: string | null, key: string | null, selection: TreeSelection | null, pages: number): TreeBelow {
  const ready = useViewReadsReady();
  const active = orgId !== null && key !== null && selection !== null && ready;
  const branch = useTreeStore((state) => orgId === null || key === null ? undefined : state.byOrg.get(orgId)?.branches?.get(key));
  useEffect(() => {
    if (!active) return;
    // The org's reads carry its order and language before any branch starts, so that the first read is the only one: a
    // configuration that comes after a started branch would read it again.
    hierarchy.configure(orgId, { sort: 'navigation', locale: useAppearance.getState().locale });
    return watchBelow(orgId, key, selection);
  }, [active, orgId, key, selection]);
  // A first page has come when the branch carries its order; a branch that only says "pending" has not had one.
  const loaded = branch?.orderStamp !== undefined;
  const more = loaded && branch.cursor !== null && branch.pending !== true && (branch.error ?? null) === null;
  useEffect(() => {
    if (!active || !more) return;
    const entry = belowUsers.get(JSON.stringify([orgId, key]));
    // One page is asked once, however many views share the watch: each of them sees the same cursor.
    if (entry === undefined || entry.asked >= pages || entry.askedFrom === branch.cursor) return;
    entry.askedFrom = branch.cursor;
    entry.asked += 1;
    hierarchy.more(orgId, key);
  }, [active, more, orgId, key, pages, branch?.cursor]);
  return { loaded, complete: loaded && branch.cursor === null, error: branch?.error ?? null };
}

// ---------------------------------------------------------------- a thread

const threadKey = (threadId: ThreadReadTarget) => threadReadRegistryKey(threadId);

/** The threads that a view shows at the moment, so that the server is told what is on screen. */
const shown = new Map<string, number>();

function tellVisible(threadId: string): void {
  const on = (shown.get(threadId) ?? 0) > 0 && typeof document !== 'undefined' && document.visibilityState === 'visible';
  socket.visible(`thread:${threadId}`, on);
}

/**
 * Whether a frame of a thread changed what is held of how it runs (its settings, and the composer's facts read from
 * them): its model, its effort or its session changed, a setting was recorded in its history, or a block cleared.
 * A block clears when something it depended on was mended, a place's setting say, which leaves no line in the thread;
 * the composer's tool access line, read before the block, would otherwise keep saying what no longer holds.
 */
export function choicesChanged(earlier: Thread, now: Thread, settingRecorded: boolean): boolean {
  return now.model !== earlier.model || now.effort !== earlier.effort || now.execution_revision !== earlier.execution_revision
    || settingRecorded || earlier.state === 'blocked' && now.state !== 'blocked';
}

function takeThreadRows(threadId: ThreadReadTarget, data: ThreadFeedData, reset: boolean): void {
  const before = applyThreadFeedRows(threadId, data, reset);
  if (before === null) return;
  const previous = before.thread?.seq;
  const current = threadViewOf(threadId);
  const active = isDefaultThreadRead(threadId) && (current.read?.selection === null || current.read === null);
  const changes: Change[] = [];
  const chosen: Change[] = [];
  const row = data.thread;
  if (active && row !== undefined && row !== null && (previous === undefined || row.seq > previous)) changes.push(
    { thread: row },
    { missing: [{ key: ['thread-shared', row.id], exact: true }], cancelPending: true },
  );
  const earlier = before.thread;
  const now = current.thread;
  // Current workbench tabs have their own read keys and share the native choice readers.
  if (earlier !== null && now !== null && !threadReadOnly(current) && current.read?.projection?.follows_active !== false) {
    const settingRecorded = !reset && data.items?.some((item) =>
      item.kind === 'marker' && (item.payload.marker === 'setting_changed' || item.payload.marker === 'model_changed')
      && !before.items.has(item.id) && current.items.has(item.id)) === true;
    if (choicesChanged(earlier, now, settingRecorded)) chosen.push(...threadRowChanges(now.id));
    const observed = data.items?.filter((item) => current.items.get(item.id) !== before.items.get(item.id)
      && current.items.get(item.id)?.seq_updated === item.seq_updated) ?? [];
    chosen.push(...threadMcpChanges(now, earlier, observed));
    carryChoice(now, earlier);
  }
  settle(changes);
  settleAtOnce(chosen);
  const running = active ? data.turns?.find((turn) => turn.state === 'running' && turn.id === current.thread?.current_turn_id) : undefined;
  if (running !== undefined && before.turns.get(running.id)?.state !== 'running') {
    if (!reset) {
      // The current thread frame does not carry these stored model-input/instruction projections.
      // Repair only the exact visible thread/turn, once when a new turn actually starts.
      for (const query of queryClient.getQueryCache().getAll()) {
        const key = query.queryKey;
        if (!query.isActive() || key[1] !== threadReadTarget(threadId).threadId) continue;
        if (key[0] === 'thread-instructions' || key[0] === 'adopt-history' || key[0] === 'model-inputs' && (key[2] === null || key[2] === running.id)) void queryClient.refetchQueries({ queryKey: key, exact: true });
      }
    }
  }
}

/** Thread read scopes share the ordinary thread feed registry lifetime. */
function threadFeed(threadId: ThreadReadTarget): DurableFeed<ThreadFeedData> {
  return createThreadReadFeed(threadId, {
    rows: (data, reset) => takeThreadRows(threadId, data, reset),
    subscribed: () => tellVisible(threadReadTarget(threadId).threadId),
  });
}

// Streaming and visible HTTP-only demand share the same cache/opening coordinator.
const reloadThreadRead = coordinateThreadReads(feeds,(_threadId,ref) => ({
  rows: (data,reset) => takeThreadRows(ref,data,reset),
}));

// A gap's HTTP body belongs to the same selected observation that requested it.
setGapHandler((threadId, itemId, original) => {
  const captured = original ?? captureThreadRead(threadId);
  fetchItem(captured.ref, itemId, undefined, captured).then(
    (item) => threadWriter.itemFetched(captured.ref, item, captured),
    () => threadWriter.gapFailed(captured.ref, itemId, captured),
  );
});

if (typeof document !== 'undefined') {
  // The tab is shown or hidden: the server counts who is looking by it.
  document.addEventListener('visibilitychange', () => {
    for (const threadId of shown.keys()) tellVisible(threadId);
  });
}

/** Retains a scoped native model even while Activity pauses its readers. */
export function useRetainedThread(target: ThreadReadTarget | null): void {
  const ref = useThreadReadRef(target ?? '');
  const hold = useCallback(() => feeds.hold(threadKey(ref), () => threadWriter.evict(ref), () => reloadThreadRead.rebase(ref)), [ref]);
  useKeptModel(target === null ? null : threadKey(ref), hold);
}

/** Transport and watching belong only to a displayed view, independently of its retained model. */
export function useThreadFeed(threadId: ThreadReadTarget | null, reportVisible = true): void {
  const ref = useThreadReadRef(threadId ?? '');
  useRetainedThread(threadId === null ? null : ref);
  const ready = useViewReadsReady(), shownHere = useViewShown();
  useEffect(() => {
    if (threadId === null || !ready || !shownHere) return;
    const actual = ref.threadId;
    const release = feeds.use(
      threadKey(ref),
      () => followFeed(socket, threadFeed(ref)),
      () => threadWriter.evict(ref),
      () => reloadThreadRead.rebase(ref),
      true,
    );
    if (reportVisible) {
      shown.set(actual, (shown.get(actual) ?? 0) + 1);
      tellVisible(actual);
    }
    return () => {
      if (reportVisible) {
        const left = (shown.get(actual) ?? 1) - 1;
        if (left <= 0) shown.delete(actual);
        else shown.set(actual, left);
        socket.visible(`thread:${actual}`, left > 0);
      }
      release();
    };
  }, [threadId, ref, reportVisible, ready, shownHere]);
}

/**
 * Starts following a thread, as its screen will, from the moment its tab is opened for it and before the screen is drawn:
 * the screen's own use of the feed finds it under way. It is kept for `holdMs`; what is returned lets go of it earlier.
 */
export function warmThread(threadId: ThreadReadTarget, holdMs = WARM_HOLD_MS): (() => void) & { shown: (shown: boolean) => void } {
  const ref = threadReadTarget(threadId);
  const hold = feeds.hold(threadKey(ref), () => threadWriter.evict(ref), () => reloadThreadRead.rebase(ref));
  const follow = () => feeds.use(
    threadKey(ref),
    () => followFeed(socket, threadFeed(ref)),
    () => threadWriter.evict(ref),
    () => reloadThreadRead.rebase(ref),
    true,
  );
  let release: (() => void) | null = follow(), stopped = false;
  const stop = holdFor(() => { stopped = true; release?.(); release = null; hold(); }, holdMs);
  return Object.assign(stop, { shown: (shown: boolean) => {
    if (stopped) return;
    if (!shown) { release?.(); release = null; }
    else release ??= follow();
  } });
}

/** Explicit latest/activation reads replace the window; connection recovery can preserve its cut. */
export function reloadThread(threadId: ThreadReadTarget, keepWindow = false): void {
  reloadThreadRead(threadId, !keepWindow);
}

/** Destroy one local window on true tab close; other views of its native thread stay owned. */
export function forgetThreadRead(target: ThreadReadTarget): void {
  forgetRead(feeds,target);
}

/** Asks a followed thread for what changed since it was last read: after an act of the person's own. */
export function refreshThread(threadId: ThreadReadTarget): void {
  feeds.refresh(threadKey(threadId));
}

// ---------------------------------------------------------------- documents

const documentKey = (id: string) => `doc:${id}`;

function documentFeed(id: string): DurableFeed<DocumentRows> {
  return {
    feed: documentKey(id),
    initial: () => {
      const state = documentStateNow(id);
      return state.loaded && state.ended === null ? { seq: state.lastSeq, complete: true, data: {} } : null;
    },
    // A full resync reads the document again whole; its blocks stay on screen until that answer replaces them.
    load: async (since, signal) => {
      const reader = summaryReaderKey();
      const reply = await loadWithRetries(() => fetchDocumentSync(id, since, signal, since === null), signal);
      signal.throwIfAborted();
      if (since === null) adoptDocumentSummaryOpening(queryClient, reply, id, reader);
      return { seq: reply.seq, complete: reply.complete, data: { document: reply.document, blocks: reply.blocks, discussions: reply.discussions } };
    },
    reset: (rows, seq) => documentWriter.reset(id, rows, seq),
    apply: (rows, seq) => documentWriter.apply(id, rows, seq),
    read: (data) => ({
      document: (data.document ?? null) as DocumentRef | null,
      blocks: Array.isArray(data.blocks) ? (data.blocks as DocumentBlock[]) : [],
      discussions: Array.isArray(data.discussions) ? (data.discussions as DocumentDiscussion[]) : [],
    }),
    failed: (error) => documentWriter.failed(id, error),
    closed: (reason) => documentWriter.ended(id, reason),
    other: (frame) => {
      if (frame.op === 'presence') documentWriter.presence(id, frame.users);
      else if (frame.op === 'event' && frame.data.what === 'typing' && typeof frame.data.at === 'string') {
        documentWriter.typing(id, frame.data.user as UserRef, frame.data.at, Date.now());
      }
    },
  };
}

/** Follows a document's rows, who has it open and who is writing, for as long as the calling view is shown. */
export function useDocumentFeed(id: string | null): void {
  useKeptModel(id, retainDocument);
  const ready = useViewReadsReady();
  useEffect(() => {
    if (id === null || !ready) return;
    return feeds.use(
      documentKey(id),
      () => followFeed(socket, documentFeed(id)),
      () => documentWriter.evict(id),
    );
  }, [id, ready]);
}

/** A retained editor owns rows, without a subscription, polling or presence. */
export function retainDocument(id: string): () => void {
  return feeds.hold(documentKey(id), () => documentWriter.evict(id));
}

/** The address starts the document's same native feed before its editor code arrives. */
export function warmDocument(id: string): () => void {
  return feeds.use(documentKey(id), () => followFeed(socket, documentFeed(id)), () => documentWriter.evict(id));
}

/** Loads a document again from nothing, when its reader asks after a failure. */
export function reloadDocument(id: string): void {
  feeds.reload(documentKey(id));
}

/** Asks a followed document for what changed since it was last read: after an act of the person's own that the feed may not say. */
export function refreshDocument(id: string): void {
  feeds.refresh(documentKey(id));
}

/** Tells the others that the person is writing in a block of a document. The server passes it on at most every few seconds. */
export function sendWriting(id: string, block: string): void {
  socket.typing(documentKey(id), block);
}

// ---------------------------------------------------------------- the person's own feed

const USER_FEED = 'user';
let personalSource: ReturnType<typeof followPersonalSource<UserRows>> | null = null;
let baselineExpected = false;
/** Whether the server has accepted the person's own feed on this page for this reader. */
let personalJoined = false;
let personalRevision: PersonalRevision | null = null;
/**
 * The first join of a page, made beside the first baseline read: the reads of that first wave began before it, and its
 * own acceptance retires none of them. Native change order identifies any gap before the join.
 */
let firstJoin = false;

/** Whether the person's own feed has been accepted by the server since this reader signed in. */
export function personalSourceJoined(): boolean { return personalJoined; }
/** The native cut of the currently accepted personal source, never a former session's cut. */
export function personalSourceRevision(): PersonalRevision | null { return personalRevision; }

export async function ensurePersonalSource(willReadBaseline = false): Promise<void> {
  baselineExpected ||= willReadBaseline;
  if (personalSource === null) {
    firstJoin = willReadBaseline && !personalJoined;
    feeds.use(USER_FEED, () => {
      const source = followPersonalSource(socket, userFeed(), () => { personalRevision = null; if (!firstJoin) scheduledReads.advance(); });
      personalSource = source;
      return { ...source, stop: () => { source.stop(); if (personalSource === source) personalSource = null; personalRevision = null; baselineExpected = false; firstJoin = false; } };
    }, () => userWriter.clear());
  }
  const source = personalSource;
  if (source === null) throw new Error('The personal source has no owner');
  const accepted = await admittedOrOffline(source.ready, socket.status);
  if (!accepted) { baselineExpected = false; firstJoin = false; }
}

const INBOX_FIRST_PAGE = ['inbox', 'first-page'] as const;

/** The confirmed user cut owns this page independently of whether an Inbox pane is open. Its read is retired whole; the
 * rows a shown Inbox draws stay in the user store (`userWriter.retire`) until the next first page replaces them. */
function retireInboxPage(): void {
  const query = queryClient.getQueryCache().find({ queryKey: INBOX_FIRST_PAGE, exact: true });
  if (query !== undefined) void query.cancel({ revert: false, silent: true });
  queryClient.removeQueries({ queryKey: INBOX_FIRST_PAGE, exact: true });
}

/** Both first-page consumers share the query and check its identity before publishing. */
function readInboxPage(staleTime: number) {
  const promise = queryClient.query({ queryKey: INBOX_FIRST_PAGE, queryFn: ({ signal }) => fetchNotifications({}, signal), staleTime });
  const owner = queryClient.getQueryCache().find({ queryKey: INBOX_FIRST_PAGE, exact: true });
  return { promise, current: () => owner !== undefined && queryClient.getQueryCache().find({ queryKey: INBOX_FIRST_PAGE, exact: true }) === owner };
}


/** What a load of the Inbox, or a frame of its feed, brings: rows, and the counters of that moment when it has them. */
interface UserRows {
  notifications: Notification[];
  counters: Counters | null;
  nextCursor: string | null;
  /** A summary seeds counters without pretending the Inbox's first page has been loaded. */
  page?: boolean;
}

let inboxReaders=0;

const NOTHING: UserRows = { notifications: [], counters: null, nextCursor: null };

/** The counters of a frame, or `null` where it carries none or not in the shape the contract says. */
function countersOf(summary: unknown): Counters | null {
  if (typeof summary !== 'object' || summary === null) return null;
  const { unread, approvals_pending: waiting } = summary as { unread?: unknown; approvals_pending?: unknown };
  return typeof unread === 'number' && typeof waiting === 'number' ? { unread, approvalsPending: waiting } : null;
}

function userFeed(): DurableFeed<UserRows> {
  let subscribed = false;
  return {
    feed: USER_FEED,
    // A full resync reads the counters (and a shown Inbox's first page) again whole: what is shown stays until then.
    invalidated: () => { retireInboxPage(); userWriter.retire(inboxReaders > 0); capturePeopleHint(queryClient); },
    initial: () => {
      const summary = queryClient.getQueryData(outsideQuery().queryKey);
      if (summary === undefined) return null;
      const held = useUserStore.getState();
      const newer=held.lastSeq>summary.seq;
      return { seq: newer?held.lastSeq:summary.seq, complete: true, data: { notifications: [...held.rows.values()], counters: newer?held.counters:{ unread: summary.unread, approvalsPending: summary.approvals_pending }, nextCursor: held.nextCursor } };
    },
    load: async (since, signal) => {
      // What changed after a number cannot be asked for: a repair loads the Inbox again whole, which the follower does when told so.
      if (since !== null) return { seq: since, complete: false, data: NOTHING };
      // The counters go first: the number they come with is where the subscription begins, so a row written between
      // the two requests is told again by it and never lost.
      const summary = await loadWithRetries(() => fetchSummary(signal), signal);
      signal.throwIfAborted();
      queryClient.setQueryData(outsideQuery().queryKey,summary);
      if(inboxReaders===0) return {seq:summary.seq,complete:true,data:{notifications:[],counters:{unread:summary.unread,approvalsPending:summary.approvals_pending},nextCursor:null,page:false}};
      const read = readInboxPage(0);
      const page = await read.promise;
      signal.throwIfAborted();
      if (!read.current()) throw supersededRead();
      return {
        seq: summary.seq,
        complete: true,
        data: {
          notifications: page.items,
          counters: { unread: summary.unread, approvalsPending: summary.approvals_pending },
          nextCursor: page.next_cursor,
          page:true,
        },
      };
    },
    reset: (data, seq) => data.page===false ? userWriter.apply(data.notifications,data.counters,seq) : userWriter.reset(data.notifications, data.counters ?? { unread: 0, approvalsPending: 0 }, seq, data.nextCursor),
    apply: (data, seq) => {
      userWriter.apply(data.notifications,data.counters,seq);
      const summary=queryClient.getQueryData(outsideQuery().queryKey);
      if(summary!==undefined && data.counters!==null) queryClient.setQueryData(outsideQuery().queryKey,{...summary,seq,unread:data.counters.unread,approvals_pending:data.counters.approvalsPending});
    },
    read: (data) => ({
      notifications: Array.isArray(data.notifications) ? (data.notifications as Notification[]) : [],
      counters: countersOf(data.summary),
      nextCursor: null,
    }),
    failed: (error) => userWriter.failed(error),
    // News is never replayed: after every connection, whoever depends on some loads it again.
    subscribed: (frame) => {
      // Reload is a refusal of this cursor, not an admitted source. An accepted
      // source closes the authority gap before initial admission or reconnect:
      // personal events are not replayed and an Inbox sequence is not that cut.
      if (frame.mode === 'reload') return;
      personalRevision = frame.personal_revision ?? null;
      // The first shell aggregate is read beside this join. Its native cut says
      // whether repair is needed. Reconnects retake it before dependent views.
      if (subscribed || !baselineExpected) void retakePersonalBaseline().then((retaken) => { if (!retaken) settle(people(true)); }, (error: unknown) => userWriter.failed(error));
      // News sent while the feed was joined again (an enrollment resets it and sends its notice at once) is never
      // replayed: a view that waits for news reads it again now rather than at its next slow re-read.
      if (subscribed) tellUserEvent('rejoined', {});
      subscribed = true;
      // From here a later join is a change of source again, and retires what was read before it.
      firstJoin = false;
      personalJoined = true;
    },
    other: (frame) => {
      if (frame.op === 'event') {
        const reader = client.session.getState().readerVersion;
        const what = typeof frame.data.what === 'string' ? frame.data.what : '';
        const deliver = () => {
          if (reader !== client.session.getState().readerVersion) return;
          const counters = countersOf(frame.data.summary);
          if (counters !== null) userWriter.counters(counters);
          // Publish a supplied preference once before all its consumers hear it.
          if (what === 'state' || what === 'favorites' || what === 'model_recents') void applyChanges(userEventChanges(what, frame.data));
          tellUserEvent(what, frame.data);
        };
        // The person's baseline holds nothing of an enrollment, and Add machine waits for this notice: it is not held behind
        // the shell's read of that baseline (which every join of the feed retakes, and the enrollment's reset of it causes).
        if (what === 'enrollment' && countersOf(frame.data.summary) === null) deliver(); else dispatchPersonalEvent(deliver);
      }
    },
  };
}

/** Reads the two counters again, for news that moves one of them without a row of the Inbox. */
export function refreshCounters(): void {
  fetchSummary().then(
    (summary) => userWriter.counters({ unread: summary.unread, approvalsPending: summary.approvals_pending }),
    // The next frame or the next connection brings them right.
    () => undefined,
  );
}

/**
 * The person's news that changes what views read, told through the registry of acts: an approval made or left waiting,
 * a route changed without them, their preferences or Inbox changed on another device, a machine or a resource of
 * theirs that changed state, and every new connection (news is never replayed). Their positions, levels, favorites,
 * what the interface keeps and their chats are followed by the left bar and the chats, which read them in place.
 */
const USER_NEWS = ['approvals', 'route', 'notification_prefs', 'notifications_read', 'subscription', 'machines', 'resources', 'org_creation', 'meta_changed', 'connected'] as const;
for (const what of USER_NEWS) onUserEvent(what, (data) => settle(userEventChanges(what, data)));
// An enrollment's notice comes once and alone, and a person is watching Add machine for it: no burst to gather.
onUserEvent('enrollment', (data) => settleAtOnce(userEventChanges('enrollment', data)));
onUserEvent('continuation_read_state', (data) => {
  if (typeof data.thread_id === 'string' && typeof data.continuation_id === 'string' && typeof data.last_read_seq === 'number') {
    threadWriter.readStateAll(data.thread_id, data.continuation_id, data.last_read_seq);
    if (isThreadDisplay(data.thread_display)) { threadWriter.display(data.thread_id, data.thread_display); treeWriter.display(data.thread_id, data.thread_display); }
  }
});
onUserEvent('read_state', (data) => {
  if (typeof data.thread_id === 'string' && typeof data.last_read_seq === 'number') {
    threadWriter.readStateAll(data.thread_id, null, data.last_read_seq);
    if (isThreadDisplay(data.thread_display)) { threadWriter.display(data.thread_id, data.thread_display); treeWriter.display(data.thread_id, data.thread_display); }
  }
});
onUserEvent('admin_mode', (data) => {
  // Other sessions of the same person retain their own switches and live projections.
  if(queryClient.isMutating({mutationKey:['admin-mode']})>0 || queryClient.getQueryData<{as_admin:boolean}>(['admin-mode'])?.as_admin===data.as_admin) return;
  void queryClient.query(sessionsQuery).then((sessions) => {
    if (sessions.some((session) => session.current && session.id === data.session_id)) void applyChanges(userEventChanges('admin_mode', data));
  }).catch(() => undefined);
});

// What an act changed that a live feed keeps is asked of that feed: the trees held, a thread, a document, the counters.
followWith({
  session: () => { socket.reauth(); socket.retryRefused(); feeds.rebase(); },
  trees: () => {
    for (const orgId of useTreeStore.getState().byOrg.keys()) feeds.refresh(treeKey(orgId));
  },
  thread: (id) => refreshThread(id),
  document: (id) => refreshDocument(id),
  counters: () => refreshCounters(),
  // What the reader deleted leaves the left bar at once, with what lies under it, and every shortcut to them says so.
  placeDeleted: (id) => sayDeleted(queryClient, new Set([id, ...treeWriter.drop(id)])),
  placeRestored: (id) => {
    // What it holds is back in the left bar now, read again rather than waited for from the live connection; and a thread
    // that said "Thread unavailable" because its place was deleted shows the thread again.
    for (const orgId of useTreeStore.getState().byOrg.keys()) feeds.refresh(treeKey(orgId));
    const closed = threadsClosedIn(id);
    for (const ref of closed) reloadThread(ref);
    tellThreadsReturned(new Set(closed.map((ref) => threadReadTarget(ref).threadId)));
  },
});

// ---------------------------------------------------------------- the feeds of the resources on screen

/** The feeds of the resources whose pages are on screen, by `kind:id`. */
const resourceFeeds = new Map<string, Subscription>();
const resourceFailures = new WeakSet<Error>();
let reconciling = false;
socket.status.subscribe((status) => { if (status.phase !== 'ready') clearResourceFollowing(); });

/**
 * Follows the feed of every resource a view on screen reads (`resource:<kind>:<id>`), and only those: what its owners
 * or managers change elsewhere arrives as that recipient's native row and updates held views directly.
 * Bare general news defers to this object feed; only a genuinely missing projection needs an exact repair.
 * A refused stream keeps its row and reports recovery on that exact detail.
 */
function reconcileResourceFeeds(): void {
  reconciling = false;
  const wanted = wantedResourceFeeds(queryClient);
  for (const [name, subscription] of resourceFeeds) {
    if (wanted.has(name)) continue;
    subscription.unsubscribe();
    resourceFeeds.delete(name);
    const [kind = '', id = ''] = name.split(':');
    if (kind !== 'provider-row') setResourceFollowing(kind, id, false);
  }
  for (const name of wanted) {
    if (resourceFeeds.has(name)) continue;
    const [kind = '', id = ''] = name.split(':');
    const rowOnly = kind === 'provider-row';
    const entity = rowOnly ? 'provider' : kind;
    let seq: number | null = null;
    let baseline = true;
    resourceFeeds.set(
      name,
      socket.subscribe(rowOnly ? name : `resource:${name}`, {
        since: () => seq,
        onFrame: (frame) => {
          const detail = kind === 'mcp_server' ? 'mcp-server' : kind;
          const query = queryClient.getQueryCache().find({ queryKey: [detail, id], exact: true });
          if (frame.op === 'subscribed') {
            // A row-only feed follows the list's compact row: it neither marks the resource as followed nor settles the
            // detail read's failure, which belong to the detail's own feed.
            if (!rowOnly) {
              setResourceFollowing(kind, id, true);
              if (frame.mode !== 'reload' && query?.state.error instanceof Error && resourceFailures.has(query.state.error)) {
                query.setState({ error: null, status: query.state.data === undefined ? 'pending' : 'success' });
              }
            }
            return;
          }
          if (!rowOnly && (frame.op === 'closed' || frame.op === 'error')) setResourceFollowing(kind, id, false);
          if ((frame.op === 'closed' && frame.reason !== 'unsubscribed') || (frame.op === 'error' && (frame.code === 'forbidden' || frame.code === 'not_found'))) {
            settle([{ row: { kind: entity, id, value: null } }]);
            return;
          }
          if (frame.op === 'error' && query !== undefined) {
            const error = new Error(`resource:${name}: ${frame.code}: ${frame.detail}`);
            if (frame.code === 'too_many_subscriptions') Object.defineProperty(error, 'code', { value: frame.code });
            resourceFailures.add(error);
            query.setState({ error, status: 'error' });
            return;
          }
          if (frame.op === 'sync') { if (seq !== null && frame.seq <= seq) return; seq = frame.seq; }
          if (frame.op !== 'event' && frame.op !== 'sync') return;
          if (rowOnly) {
            if (frame.data.what === 'changed' && (frame.data.provider === null || record(frame.data.provider) && frame.data.provider.id === id)) {
              settle([{ row: { kind: 'provider', id, value: frame.data.provider, partial: true } }]);
            }
            return;
          }
          setResourceFollowing(kind, id, true);
          if (frame.data.what === 'login' && record(frame.data.state)) {
            settle([{ value: { key: ['provider-login', id], data: frame.data.state } }]);
          } else if (record(frame.data.job) && typeof frame.data.job.id === 'string') {
            settle([{ row: { kind: 'job', id: frame.data.job.id, value: frame.data.job } }]);
          } else if (frame.data.what === 'changed' || 'row' in frame.data || 'value' in frame.data || frame.data.deleted === true) {
            const source = baseline ? 'baseline' : undefined;
            baseline = false;
            settle(resourceChanges(kind, id, frame.data, source));
          }
        },
      }),
    );
  }
}

// Which views are on screen changes as they mount and unmount: the feeds follow once the page has settled from it.
queryClient.getQueryCache().subscribe((event) => {
  if (event.type !== 'observerAdded' && event.type !== 'observerRemoved' && event.type !== 'removed' && event.type !== 'updated') return;
  if (reconciling) return;
  reconciling = true;
  queueMicrotask(reconcileResourceFeeds);
});
client.onSession((event) => {
  if (event.type !== 'signed_out' && event.type !== 'signed_in') return;
  for (const subscription of resourceFeeds.values()) subscription.unsubscribe();
  resourceFeeds.clear();
  clearResourceFollowing();
  // stop() retired these subscription objects too; current mounted resources must join the new socket.
  if (event.type === 'signed_in' && !reconciling) { reconciling = true; queueMicrotask(reconcileResourceFeeds); }
});

/** Follows the person's own feed for as long as the calling view is shown: their Inbox and its counters. */
export function useUserFeed(rows = true, enabled = true): void {
  useEffect(()=>{if(!rows || !enabled)return;inboxReaders+=1;return()=>{inboxReaders-=1;};},[rows, enabled]);
  useEffect(() => { if (enabled) void ensurePersonalSource().catch((error: unknown) => userWriter.failed(error)); }, [enabled]);
  useEffect(() => {
    if (!enabled || !rows || useUserStore.getState().loaded) return;
    const abort = new AbortController();
    const read = readInboxPage(Infinity);
    void read.promise.then((page) => {
      if (abort.signal.aborted || !read.current()) return;
      const held = useUserStore.getState();
      userWriter.reset([...page.items, ...held.rows.values()], held.counters, held.lastSeq, page.next_cursor);
    }, (error: unknown) => { if (!abort.signal.aborted && read.current()) userWriter.failed(error); });
    return () => abort.abort();
  }, [rows, enabled]);
}

/** Loads the Inbox again from nothing, when its reader asks after a failure. */
export function reloadUserFeed(): void {
  personalSource?.reload();
}

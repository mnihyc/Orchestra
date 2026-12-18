/** A bounded native page owns one read, one metadata subscription and one reader. */
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { hierarchyFeed } from '@/api/hierarchyFeed';
import { client } from '@/api/client';
import { createHierarchyFeeds } from '@/realtime/treeFeed';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import type { FeedListener, RealtimeSocket } from '@/realtime/socket';
import type { OrgTreeGetReply } from '@/generated/api-types';
import { listedTreeNode } from '../doubles/tree-node';

interface Reply {data:OrgTreeGetReply;response:Response}
const calls=vi.hoisted(()=>({get:vi.fn<()=>Promise<Reply>>()}));
vi.mock('@/api/client',async(load)=>({...await load<object>(),api:{GET:calls.get}}));
const initial=client.session.getState();
const cleanups:(()=>void)[]=[];
const root=listedTreeNode({id:'root',kind:'org',parent_id:null,folded:{has_children:true,small_tree:true,unread:false,waiting:0,mentions:0,urgency:null}});
const project=listedTreeNode({id:'project',kind:'project',parent_id:'root',tree_seq:1});
function reply(name='Original',seq=1):Reply {return {data:{seq,since:null,complete:true,feed:hierarchyFeed(),page_size:50,ancestors:[root],nodes:[{...project,name,tree_seq:seq}]},response:new Response(null,{status:200})};}
function setup() {
  const listeners:FeedListener[]=[],unsub=vi.fn();
  const subscribe=vi.fn<RealtimeSocket['subscribe']>((_feed,listener)=>{listeners.push(listener);return {unsubscribe:unsub};});
  const feeds=createHierarchyFeeds({subscribe});cleanups.push(feeds.dispose);
  return {feeds,listeners,subscribe,unsub};
}
const nodes=()=>useTreeStore.getState().byOrg.get('root')?.nodes;
beforeEach(()=>{calls.get.mockReset();client.session.setState({status:'signed_in',userId:'first-person',readerVersion:(client.session.getState().readerVersion??0)+1});});
afterEach(()=>{for(const cleanup of cleanups.splice(0))cleanup();treeWriter.clear();client.session.setState(initial);});

it('two readers of one open branch share one bounded read and one metadata subscription',async()=>{
  calls.get.mockResolvedValue(reply());const live=setup();
  const first=live.feeds.watch('root','root'),second=live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(live.subscribe).toHaveBeenCalledTimes(1));
  expect(calls.get).toHaveBeenCalledTimes(1);
  first();expect(live.unsub).not.toHaveBeenCalled();second();expect(live.unsub).toHaveBeenCalledTimes(1);
});

it('a retired branch cannot restore rows from its late native answer',async()=>{
  let finish!:(value:Reply)=>void;calls.get.mockReturnValue(new Promise((resolve)=>{finish=resolve;}));
  const live=setup(),release=live.feeds.watch('root','root');release();treeWriter.evict('root');
  finish(reply());await Promise.resolve();await Promise.resolve();
  expect(nodes()).toBeUndefined();expect(live.subscribe).not.toHaveBeenCalled();
});

it('a tree released during a reader change never opens for the replacement reader', async () => {
  calls.get.mockResolvedValue(reply());
  const { feeds } = setup();
  const release = feeds.watch('root', 'root');
  await vi.waitFor(() => expect(nodes()?.has('project')).toBe(true));
  cleanups.push(client.session.subscribe(release));
  client.session.setState({ status: 'signed_in', userId: 'second-person', readerVersion: (client.session.getState().readerVersion ?? 0) + 1 });
  await Promise.resolve();
  expect(calls.get).toHaveBeenCalledTimes(1);
  expect(nodes()).toBeUndefined();
});

it('replacing the reader retires its pending answer and starts a current native opening',async()=>{
  const pending:((value:Reply)=>void)[]=[];calls.get.mockImplementation(()=>new Promise((resolve)=>{pending.push(resolve);}));
  const live=setup();live.feeds.watch('root','root');
  // The first reader's read is on its way (a first read waits one turn for the view's open places) when the reader changes.
  await vi.waitFor(()=>expect(pending).toHaveLength(1));
  client.session.setState({status:'signed_in',userId:'second-person',readerVersion:(client.session.getState().readerVersion??0)+1});
  await vi.waitFor(()=>expect(pending).toHaveLength(2));pending[1]?.(reply('Second reader',2));
  await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('Second reader'));
  pending[0]?.(reply('First reader',1));await Promise.resolve();await Promise.resolve();
  expect(nodes()?.get('project')?.name).toBe('Second reader');
});

it('a late HTTP repair cannot replace a newer live page',async()=>{
  calls.get.mockResolvedValueOnce(reply());const live=setup();live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(live.listeners).toHaveLength(1));
  let finish!:(value:Reply)=>void;calls.get.mockReturnValueOnce(new Promise((resolve)=>{finish=resolve;}));
  live.feeds.refresh('root');
  const listener=live.listeners[0];if(listener===undefined)throw new Error('The metadata source must be open');
  listener.onFrame({op:'event',id:1,feed:hierarchyFeed(),data:{window:listener.hierarchy?.()[0]?.window,hierarchy:reply('Live',2).data}});
  finish(reply('Older repair',1));await Promise.resolve();await Promise.resolve();
  // The live window is drawn at the end of its burst; the older repair never replaces it.
  await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('Live'));
  await new Promise((resolve)=>setTimeout(resolve,10));
  expect(nodes()?.get('project')?.name).toBe('Live');expect(live.subscribe).toHaveBeenCalledTimes(1);
});

it('a live frame of one window reaches only its own branch, and a released branch\'s window is let go',async()=>{
  calls.get.mockImplementation(()=>Promise.resolve(reply()));
  const live=setup();const releases=[live.feeds.watch('root','root'),live.feeds.watch('root','project')];
  await vi.waitFor(()=>expect(calls.get).toHaveBeenCalledTimes(2));
  await vi.waitFor(()=>expect(live.listeners).toHaveLength(1));
  const listener=live.listeners[0];if(listener===undefined)throw new Error('The metadata source must be open');
  const windows=listener.hierarchy?.().map((view)=>view.window)??[];expect(windows).toHaveLength(2);
  const send=(window:number|undefined,name:string)=>listener.onFrame({op:'event',id:1,feed:hierarchyFeed(),data:{window,hierarchy:reply(name,3).data}});
  send(windows[0],'First window');
  await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('First window'));
  releases[0]?.();releases[1]?.();
  // Both branches were released: a frame of either window changes nothing and raises nothing.
  send(windows[0],'After release');send(windows[1],'After release');
  await new Promise((resolve)=>setTimeout(resolve,40));
  expect(nodes()?.get('project')?.name).not.toBe('After release');
});

it('an authority resync keeps the rows on screen until its fresh page replaces them, and cancels its in-flight repair',async()=>{
  calls.get.mockResolvedValueOnce(reply());const live=setup();live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(live.listeners).toHaveLength(1));
  let finish!:(value:Reply)=>void;let fresh!:(value:Reply)=>void;
  calls.get.mockReturnValueOnce(new Promise((resolve)=>{finish=resolve;})).mockReturnValueOnce(new Promise((resolve)=>{fresh=resolve;}));
  live.feeds.refresh('root');live.listeners[0]?.onFrame({op:'resync',id:1,feed:hierarchyFeed(),reload:true});
  // The slow fresh page has not answered: the tree still shows what it showed, marked as being read.
  expect(nodes()?.get('project')?.name).toBe('Original');
  expect(useTreeStore.getState().byOrg.get('root')?.branches?.get('root')?.pending).toBe(true);
  finish(reply('Retired authority',2));await Promise.resolve();await Promise.resolve();
  expect(nodes()?.get('project')?.name).toBe('Original');
  fresh(reply('Current authority',3));
  await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('Current authority'));
  expect(useTreeStore.getState().byOrg.get('root')?.branches?.get('root')?.pending).toBe(false);
});

it('forgets the rows only when the source ends for this reader, and keeps them through a failure of the line',async()=>{
  calls.get.mockResolvedValueOnce(reply());const live=setup();live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(live.listeners).toHaveLength(1));
  live.listeners[0]?.onFrame({op:'error',id:1,code:'read_unavailable',detail:'busy'});
  expect(nodes()?.get('project')?.name).toBe('Original');
  expect(useTreeStore.getState().byOrg.get('root')?.error).toBeInstanceOf(Error);
  calls.get.mockResolvedValueOnce(reply('Again',2));live.feeds.refresh('root');
  await vi.waitFor(()=>expect(live.listeners).toHaveLength(2));
  await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('Again'));
  live.listeners[1]?.onFrame({op:'closed',id:2,feed:hierarchyFeed(),reason:'revoked'});
  expect(nodes()?.size??0).toBe(0);
});

it('retrying an initial failure reads its first page again without requiring another view',async()=>{
  calls.get.mockRejectedValueOnce(new Error('Offline')).mockResolvedValueOnce(reply());
  const live=setup();live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(useTreeStore.getState().byOrg.get('root')?.error).toBeInstanceOf(Error));
  live.feeds.refresh('root');await vi.waitFor(()=>expect(nodes()?.has('project')).toBe(true));
  expect(calls.get).toHaveBeenCalledTimes(2);
});

it('sixty-five open branches use one live source without filling the sockets subscription limit',async()=>{
  calls.get.mockImplementation(()=>{
    return Promise.resolve(reply());
  });
  const active=new Set<string>();
  const subscribe=vi.fn<RealtimeSocket['subscribe']>((feed)=>{active.add(feed);expect(active.size).toBe(1);return {unsubscribe:()=>{active.delete(feed);}};});
  const feeds=createHierarchyFeeds({subscribe});cleanups.push(feeds.dispose);
  const releases=Array.from({length:65},(_,index)=>feeds.watch('root',`branch-${index}`));
  await vi.waitFor(()=>expect(calls.get).toHaveBeenCalledTimes(65));
  await vi.waitFor(()=>expect(active.size).toBe(1));
  for(const release of releases)release();
  expect(active.size).toBe(0);
});

it('retains the last shape while an order change retires its old cursors and opens the new first page',async()=>{
  calls.get.mockResolvedValueOnce(reply());const live=setup();live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('Original'));
  let finish!:(value:Reply)=>void;calls.get.mockReturnValueOnce(new Promise((resolve)=>{finish=resolve;}));
  live.feeds.configure('root',{sort:'navigation',locale:'zh-CN'},'new-order');
  expect(nodes()?.get('project')?.name).toBe('Original');
  finish(reply('New first screen',2));await vi.waitFor(()=>expect(nodes()?.get('project')?.name).toBe('New first screen'));
  expect(calls.get).toHaveBeenCalledTimes(2);
});

it('keeps the visible pages in flight when the sidebar first reports its saved order', async () => {
  let answer!: (value: Reply) => void;
  calls.get.mockReturnValue(new Promise<Reply>((resolve) => { answer = resolve; }));
  const { feeds } = setup();
  const selection = { sort: 'navigation', locale: 'en' } as const;
  feeds.configure('root', selection);
  feeds.watch('root', 'root');
  feeds.watch('root', 'project');
  feeds.configure('root', selection, 'saved order');
  await vi.waitFor(() => expect(calls.get).toHaveBeenCalledTimes(2));
  answer(reply());
  await vi.waitFor(() => expect(nodes()?.has('project')).toBe(true));
  feeds.configure('root', selection, 'changed order');
  await vi.waitFor(() => expect(calls.get).toHaveBeenCalledTimes(4));
});

it('the open places a view names are read beside the next branch read, and each shows from that answer without a read of its own',async()=>{
  const topic=listedTreeNode({id:'topic',kind:'topic',parent_id:'project',tree_seq:1});
  const thread=listedTreeNode({id:'thread',kind:'thread',parent_id:'topic',tree_seq:1});
  const page=(nodes:OrgTreeGetReply['nodes']):OrgTreeGetReply=>({seq:1,since:null,complete:true,feed:hierarchyFeed(),page_size:50,ancestors:[root],nodes});
  const asked:Record<string,unknown>[]=[];
  // The root's own page is answered only after the places beside it: it is shown without waiting for them all the same.
  let answerRoot:()=>void=()=>undefined;
  calls.get.mockImplementation(((_path:string,init:{params:{query:Record<string,unknown>}})=>{
    asked.push(init.params.query);
    const parent=init.params.query.parent_id;
    if(parent==='root')return new Promise((resolve)=>{answerRoot=()=>resolve({data:page([project]),response:new Response(null,{status:200})});});
    const data:OrgTreeGetReply=parent==='project'
      ?{...page([topic]),...(init.params.query.open==='topic'?{open:[{parent_id:'topic',page:page([thread])}]}:{})}
      :page([thread]);
    return Promise.resolve({data,response:new Response(null,{status:200})});
  }) as never);
  const live=setup();
  live.feeds.configure('root',{sort:'navigation',locale:'en'});
  live.feeds.openAhead('root',['project','topic']);
  live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(asked).toHaveLength(2));
  // The root's read goes first, alone; its open places go beside it in one read, the first named as its branch.
  expect(asked).toEqual([
    {sort:'navigation',locale:'en',parent_id:'root'},
    {sort:'navigation',locale:'en',parent_id:'project',open:'topic'},
  ]);
  answerRoot();
  await vi.waitFor(()=>expect(nodes()?.has('project')).toBe(true));
  // The branches open as the view reaches them, one level after another, from the answer already here.
  live.feeds.watch('root','project');
  await vi.waitFor(()=>expect(nodes()?.has('topic')).toBe(true));
  live.feeds.watch('root','topic');
  await vi.waitFor(()=>expect(nodes()?.has('thread')).toBe(true));
  expect(asked).toHaveLength(2);
  // Each open branch keeps a live window of its own, under its own query.
  await vi.waitFor(()=>expect(live.listeners).toHaveLength(1));
  expect(live.listeners[0]?.hierarchy?.().map((window)=>window.query)).toEqual([
    {sort:'navigation',locale:'en',parent_id:'root'},
    {sort:'navigation',locale:'en',parent_id:'project'},
    {sort:'navigation',locale:'en',parent_id:'topic'},
  ]);
});

it('a branch whose page the carried read did not bring reads it alone, and a search never carries places',async()=>{
  const asked:Record<string,unknown>[]=[];
  calls.get.mockImplementation(((_path:string,init:{params:{query:Record<string,unknown>}})=>{
    asked.push(init.params.query);
    return Promise.resolve(reply());
  }) as never);
  const live=setup();
  live.feeds.openAhead('root',['gone','also']);
  live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(asked).toHaveLength(2));
  expect(asked).toEqual([{parent_id:'root'},{parent_id:'gone',open:'also'}]);
  // The read beside it answered for its own branch only: that one shows from it, the other place is read alone when opened.
  live.feeds.watch('root','gone');
  live.feeds.watch('root','also');
  await vi.waitFor(()=>expect(asked).toHaveLength(3));
  expect(asked[2]).toEqual({parent_id:'also'});
  live.feeds.openAhead('root',['other']);
  live.feeds.watch('root','search:x',{q:'x'});
  await vi.waitFor(()=>expect(asked).toHaveLength(4));
  expect(asked[3]).toEqual({q:'x'});
});

it('a first visit asks the kinds it opens with the root\'s first read, and the branches it then opens read nothing more',async()=>{
  const topic=listedTreeNode({id:'topic',kind:'topic',parent_id:'project',tree_seq:1});
  const page=(nodes:OrgTreeGetReply['nodes']):OrgTreeGetReply=>({seq:1,since:null,complete:true,feed:hierarchyFeed(),page_size:50,ancestors:[root],nodes});
  const asked:Record<string,unknown>[]=[];
  calls.get.mockImplementation(((_path:string,init:{params:{query:Record<string,unknown>}})=>{
    asked.push(init.params.query);
    const data:OrgTreeGetReply=init.params.query.parent_id==='root'?{...page([project]),open:[{parent_id:'project',page:page([topic])}]}:page([topic]);
    return Promise.resolve({data,response:new Response(null,{status:200})});
  }) as never);
  const live=setup();
  live.feeds.openAhead('root',[],['org','project']);
  live.feeds.watch('root','root');
  await vi.waitFor(()=>expect(nodes()?.has('project')).toBe(true));
  live.feeds.watch('root','project');
  await vi.waitFor(()=>expect(nodes()?.has('topic')).toBe(true));
  expect(asked).toEqual([{parent_id:'root',open_kinds:'org,project'}]);
  // A later branch read of the same org takes no kinds along: they belong to the root's first page.
  live.feeds.watch('root','topic');
  await vi.waitFor(()=>expect(asked).toHaveLength(2));
  expect(asked[1]).toEqual({parent_id:'topic'});
});

it('a page that follows the tree before any view names its open places asks the first read as the left bar would, and a named view replaces it',async()=>{
  const page=(nodes:OrgTreeGetReply['nodes']):OrgTreeGetReply=>({seq:1,since:null,complete:true,feed:hierarchyFeed(),page_size:50,ancestors:[root],nodes});
  const asked:Record<string,unknown>[]=[];
  calls.get.mockImplementation(((_path:string,init:{params:{query:Record<string,unknown>}})=>{
    asked.push(init.params.query);
    return Promise.resolve({data:page([project]),response:new Response(null,{status:200})});
  }) as never);
  const listeners:FeedListener[]=[];
  const feeds=createHierarchyFeeds({subscribe:(_feed,listener)=>{listeners.push(listener);return {unsubscribe:vi.fn()};}},undefined,()=>({places:[],kinds:['org','project']}));cleanups.push(feeds.dispose);
  feeds.watch('root','root');
  await vi.waitFor(()=>expect(nodes()?.has('project')).toBe(true));
  expect(asked).toEqual([{parent_id:'root',open_kinds:'org,project'}]);
  // A view that names nothing to open (the device keeps its places open) is what the next first read follows.
  feeds.openAhead('root',['elsewhere'],[]);
  feeds.refresh('root');
  feeds.watch('root','topic');
  await vi.waitFor(()=>expect(asked.some((query)=>query.parent_id==='topic')).toBe(true));
  expect(asked.filter((query)=>query.open_kinds!==undefined)).toHaveLength(1);
});

it('the windows of one burst that carry the same places above their rows keep one object for each place', async () => {
  calls.get.mockResolvedValue(reply());
  const live = setup();
  live.feeds.watch('root', 'root');
  live.feeds.watch('root', 'project');
  await vi.waitFor(() => expect(live.listeners.at(-1)?.hierarchy?.()).toHaveLength(2));
  await vi.waitFor(() => expect(nodes()?.has('project')).toBe(true));
  const written = vi.spyOn(treeWriter, 'branches');
  const listener = live.listeners.at(-1);
  if (listener === undefined) throw new Error('The metadata source must be open');
  const windows = listener.hierarchy?.() ?? [];
  // Every window is parsed anew from its own frame: the place above is another object in each.
  for (const window of windows) listener.onFrame({ op: 'event', id: 2, feed: hierarchyFeed(), data: { window: window.window, hierarchy: structuredClone(reply('Original', 2).data) } });
  await vi.waitFor(() => expect(written).toHaveBeenCalled());
  const above = written.mock.calls.flatMap(([, writes]) => writes.map((write) => write.ancestors?.[0]));
  expect(above).toHaveLength(2);
  expect(above[0]).toBeDefined();
  expect(above[0]).toBe(above[1]);
});

it('the place a page lists rides in the root\'s own first read, and the page\'s watch of it reads nothing more', async () => {
  const topic = listedTreeNode({ id: 'topic', kind: 'topic', parent_id: 'project', tree_seq: 1 });
  const thread = listedTreeNode({ id: 'thread', kind: 'thread', parent_id: 'topic', tree_seq: 1 });
  const page = (nodes: OrgTreeGetReply['nodes']): OrgTreeGetReply => ({ seq: 1, since: null, complete: true, feed: hierarchyFeed(), page_size: 50, ancestors: [root], nodes });
  const asked: Record<string, unknown>[] = [];
  let answerRoot: () => void = () => undefined;
  calls.get.mockImplementation(((_path: string, init: { params: { query: Record<string, unknown> } }) => {
    asked.push(init.params.query);
    if (init.params.query.parent_id !== 'root') return Promise.resolve({ data: page([thread]), response: new Response(null, { status: 200 }) });
    return new Promise((resolve) => { answerRoot = () => resolve({ data: { ...page([project, topic]), open: [{ parent_id: 'topic', page: page([thread]) }] }, response: new Response(null, { status: 200 }) }); });
  }) as never);
  const live = setup();
  live.feeds.configure('root', { sort: 'navigation', locale: 'en' });
  live.feeds.openWith('root', ['topic']);
  live.feeds.watch('root', 'root');
  await vi.waitFor(() => expect(asked).toHaveLength(1));
  expect(asked).toEqual([{ sort: 'navigation', locale: 'en', parent_id: 'root', open: 'topic' }]);
  // The page watches its place while the root's read is still on its way: it waits for it and asks nothing of its own.
  live.feeds.watch('root', 'topic');
  answerRoot();
  await vi.waitFor(() => expect(nodes()?.has('thread')).toBe(true));
  expect(asked).toHaveLength(1);
  // The branch stays followed by the page.
  expect(live.feeds.followed('root', 'topic')).toBe(true);
});

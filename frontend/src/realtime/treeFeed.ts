/** Open hierarchy pages share one source in the document metadata protocol per root. */
import { ApiError, client } from '@/api/client';
import { hierarchyFeed, readHierarchyFeed } from '@/api/hierarchyFeed';
import { fetchTreePage, splitListed, readTreeOrdering, type TreeReply, type TreeSelection } from '@/api/nodes';
import { record } from '@/api/cache';
import { followHierarchy } from '@/realtime/hierarchySource';
import { loadWithRetries } from '@/realtime/sync';
import { sameValue, treeWriter, type BranchWrite } from '@/realtime/stores/tree';
import type { TreeNode } from '@/generated/api-types';
import type { FeedFrame, RealtimeSocket, Subscription } from '@/realtime/socket';

interface Page {window:number;data:TreeReply;query:Record<string,unknown>;version:number;error:unknown}
interface Branch {
  org:string;parent:string;selection:TreeSelection;users:number;generation:number;
  reader:number|undefined;pages:Map<string,Page>;controller:AbortController|null;error:unknown;
  /** The read on its way is of a page not shown yet (More), not a re-read of what is shown. */
  next?:boolean;
}
interface Source {feed:string;subscription:Subscription|null}
/** A first page that came beside another branch's read (`open`), kept for that branch's own first read. */
interface Ahead {reader:number|undefined;selection:string;data:TreeReply;at:number}
const FIRST='';
/**
 * How long a page read ahead waits for its branch. A branch shows it at once when its parent's rows come; the live
 * window it then opens brings what changed since, so the bound only keeps pages of places nobody opened from piling up.
 */
const AHEAD_MS=30_000;
/**
 * How much of a read's request line the open places may take: the shipped edge refuses a request line over its 8 KiB
 * header buffer, and the rest of the line (path, order, language, the branch) takes well under a kilobyte. About eighty
 * places; more are read as before.
 */
const OPEN_BYTES=3_000;
/**
 * How many of those places one request asks: the places a read takes along are asked in a few requests beside it,
 * at once, so that neither the read's own page nor any one reply waits for the server's work on all of them.
 */
const OPEN_PER_READ=20;
/**
 * How long the windows of one burst are gathered before they are written into the tree: a frame. The windows that one change
 * refreshes come within a few milliseconds of each other; gathered for a frame they cost one write and one drawing.
 */
const BURST_MS=16;
export const hierarchySearchKey=(query:string)=>`search:${query}`;

function failure(code:string):ApiError {
  const denied=code==='authz.denied'||code==='forbidden'||code==='revoked';
  const missing=code==='not_found'||code==='deleted';
  const problem=denied?'authz.denied':missing?'not_found':'internal';
  return new ApiError({type:`orch:error:${problem}`,code:problem,title:'',detail:'',status:denied?403:missing?404:503,request_id:''},null);
}

const cursorBoundary=(cursor:string|null|undefined):string|null=>{if(!cursor)return null;const parts=cursor.split('|');if(parts.length===5)parts[2]='current';return parts.join('|');};

export function createHierarchyFeeds(socket:Pick<RealtimeSocket,'subscribe'>&Partial<Pick<RealtimeSocket,'status'>>, changed?:(org:string,rows:TreeReply['nodes'],parent:string)=>void,
  /** What an org's first read takes along when no view has named it: the places and kinds the device would open (`openAheadOf`). */
  usual?:(org:string)=>{places:readonly string[];kinds:readonly string[]}) {
  const branches=new Map<string,Branch>(),sources=new Map<string,Source>(),contexts=new Map<string,{selection:TreeSelection;signal:unknown}>();
  // The places a view keeps open (`openAhead`): the next first read of a branch of their org brings their first pages too,
  // so that a left bar asks its open places once instead of one level after another.
  const wanted=new Map<string,{places:readonly string[];kinds:readonly string[]}>(),ahead=new Map<string,Ahead>(),carried=new Map<string,Promise<void>>();
  const aheadReads=new Set<AbortController>();
  // A page that follows the tree without the left bar's own naming (the org's home, a topic) asks the first read as the bar would, so that the
  // read the opening carried for it (kept as it was asked) is the one it asks, whichever effect runs first.
  const wantedOf=(org:string)=>wanted.get(org)??usual?.(org);
  // The places whose first pages ride in the root's own first read (`open` on its request), as the page in view names them: the
  // root is read once, and what the page lists of its own place (a topic's threads) comes with it instead of in a read of its own.
  const alongside=new Map<string,readonly string[]>();
  let nextWindow=1;
  const key=(org:string,parent:string)=>JSON.stringify([org,parent]);
  const current=(branch:Branch,generation:number)=>branch.users>0&&branch.generation===generation&&branch.reader===client.session.getState().readerVersion;
  const inOrg=(org:string)=>[...branches.values()].filter((branch)=>branch.org===org&&branch.users>0);
  /** The branch a window belongs to: a change far away refreshes a window for each branch below the place whose facts it
   * carries, hundreds in one frame of the line, and each is found here instead of by a scan of every branch. */
  const ownerOf=new Map<number,Branch>();
  const owned=(branch:Branch,window:number)=>{ownerOf.set(window,branch);return window;};

  /** What a branch's pages say, as one write of the tree with the state of its read; `null` for a branch with no page yet. */
  function writeOf(branch:Branch):BranchWrite|null {
    const pages=[...branch.pages.values()].map((page)=>page.data);
    if(pages.length===0)return null;
    // A branch of one page (the most) says its rows as the page does: the page lists each row once, and what a map would make of them
    // for the write is one list as long as theirs, made again for each window of each change.
    const [only]=pages,single=pages.length===1&&only!==undefined;
    const rows=single?only.nodes:[...new Map(pages.flatMap((page)=>page.nodes.map((row)=>[row.id,row] as const))).values()];
    const hidden=single&&only.hidden.length===0&&(only.ancestorHidden?.length??0)===0?[]
      :[...new Map(pages.flatMap((page)=>[...page.hidden,...page.ancestorHidden??[]].map((row)=>[row.id,row] as const))).values()];
    const ancestors=single?only.ancestors??[]:[...new Map(pages.flatMap((page)=>(page.ancestors??[]).map((row)=>[row.id,row] as const))).values()];
    changed?.(branch.org,[...ancestors,...rows],branch.parent);
    const partError=[...branch.pages.values()].find((page)=>page.error!==null)?.error;
    return {parent:branch.parent,rows,seq:pages.reduce((seq,page)=>Math.max(seq,page.seq),0),minimal:hidden,ancestors,
      cursor:pages.at(-1)?.next_cursor??null,ordering:pages.flatMap((page)=>page.ordering?[page.ordering]:[]),
      state:{pending:branch.controller!==null,error:branch.error??partError??null,next:branch.controller!==null&&branch.next===true}};
  }

  function publish(branch:Branch):void {
    const write=writeOf(branch);
    if(write===null){treeWriter.branchState(branch.org,branch.parent,branch.controller!==null,branch.error,branch.controller!==null&&branch.next===true);return;}
    treeWriter.branches(branch.org,[write]);
  }

  // A change far below refreshes every live window whose rows above it carry its folded facts: the windows of one burst are
  // written into the tree once, at the end of the burst, instead of once for each window.
  const queued=new Set<Branch>();
  let flush:ReturnType<typeof setTimeout>|null=null;
  // The rows of the frames of one burst, by id. Each window of the burst carries the places above its rows, the same places in each
  // and parsed anew in each: a row that says what one already said, or what the tree holds, is that one, so that the hundreds of
  // copies of one place are not kept as many objects, nor compared as many times.
  const brought=new Map<string,TreeNode>();
  const shared=(org:string,list:readonly TreeNode[]):TreeNode[]=>list.map((row)=>{
    const known=brought.get(row.id)??treeWriter.row(org,row.id);
    if(known!==undefined&&sameValue(known,row))return known;
    brought.set(row.id,row);
    return row;
  });
  function publishSoon(branch:Branch):void {
    queued.add(branch);
    flush??=setTimeout(()=>{
      flush=null;brought.clear();
      const byOrg=new Map<string,Branch[]>();
      for(const one of queued)if(one.users>0){const list=byOrg.get(one.org)??[];list.push(one);byOrg.set(one.org,list);}
      queued.clear();
      for(const [org,list] of byOrg) {
        const writes:BranchWrite[]=[];
        for(const one of list){const write=writeOf(one);if(write===null)publish(one);else writes.push(write);}
        treeWriter.branches(org,writes);
      }
    },BURST_MS);
  }

  function stopSource(org:string):void {const source=sources.get(org);sources.delete(org);source?.subscription?.unsubscribe();}
  function stopBranch(branch:Branch):void {
    branch.generation+=1;branch.controller?.abort();branch.controller=null;for(const page of branch.pages.values())ownerOf.delete(page.window);branch.pages.clear();
  }
  /** Retires the source, its cursors and its reads. A reload keeps the rows on screen until each branch's fresh first page
   * replaces them, and so does a failure of the line; only a source that ended for this reader (gone, or no longer theirs)
   * forgets them. */
  function resetOrg(org:string,reload:boolean,error:unknown=null):void {
    stopSource(org);const scoped=inOrg(org);
    for(const branch of scoped){stopBranch(branch);branch.error=error;}
    if(reload){for(const branch of scoped)void read(branch);return;}
    if(error instanceof ApiError&&(error.is('authz.denied')||error.is('not_found')))treeWriter.evict(org);
    treeWriter.branchState(org,org,false,error);
  }

  function receive(org:string,source:Source,frame:FeedFrame):void {
    if(sources.get(org)!==source)return;
    if(frame.op==='resync'){if(frame.reload===true)resetOrg(org,true);else refresh(org);return;}
    if(frame.op==='closed'&&frame.reason!=='unsubscribed'||frame.op==='error'&&frame.code!=='too_many_subscriptions') {
      resetOrg(org,false,failure(frame.op==='closed'?frame.reason:frame.code));return;
    }
    if(frame.op!=='event'&&frame.op!=='sync')return;
    const value=frame.data.hierarchy,window=frame.data.window;
    if(!record(value)||!Array.isArray(value.nodes)||typeof value.seq!=='number'||typeof window!=='number')return;
    // Only a window whose page ends elsewhere changes which windows the feed follows; any other refresh leaves them as they are.
    let views=false;
    const owner=ownerOf.get(window);
    const owners=owner?.org===org&&owner.users>0?[owner]:[];
    for(const branch of owners)for(const [cursor,page] of branch.pages) {
      if(branch.reader!==client.session.getState().readerVersion||page.window!==window)continue;
      const parsedAbove=splitListed(Array.isArray(value.ancestors)?value.ancestors:[]),parsed=splitListed(value.nodes);
      const ancestry={...parsedAbove,nodes:shared(org,parsedAbove.nodes)},rows={...parsed,nodes:shared(org,parsed.nodes)};
      const nextCursor=typeof value.next_cursor==='string'?value.next_cursor:null;
      if(cursorBoundary(page.data.next_cursor)!==cursorBoundary(nextCursor)) {
        views=true;
        let after=false;
        for(const position of branch.pages.keys()){if(after)branch.pages.delete(position);if(position===cursor)after=true;}
        if(branch.controller!==null){branch.controller.abort();branch.controller=null;queueMicrotask(()=>more(org,branch.parent));}
      }
      page.data={...page.data,...rows,ancestors:ancestry.nodes,ancestorHidden:ancestry.hidden,seq:value.seq,complete:value.complete===true,next_cursor:nextCursor,ordering:readTreeOrdering(value.ordering)};
      page.version+=1;page.error=typeof frame.data.problem==='string'?failure(frame.data.problem):null;
      branch.error=null;publishSoon(branch);
    }
    if(views)syncSource(org);
  }

  function syncSource(org:string):void {
    const pages=inOrg(org).flatMap((branch)=>[...branch.pages.values()]);
    if(pages.length===0){stopSource(org);return;}
    const feed=hierarchyFeed();
    if(sources.get(org)?.feed===feed){sources.get(org)?.subscription?.updateViews?.();return;}
    stopSource(org);
    const source:Source={feed,subscription:null};sources.set(org,source);
    source.subscription=followHierarchy(socket,org,{since:()=>null,hierarchy:()=>inOrg(org).flatMap((branch)=>[...branch.pages.values()].map((page)=>({window:page.window,root:org,query:page.query}))),onFrame:(frame)=>receive(org,source,frame)});
  }

  /** The open places a first read of `branch` takes along: wanted, not shown, not on their way, within the line's room. */
  function carry(branch:Branch):string[] {
    // Only a branch's own first page takes places along: a search or a path is a read of its own kind.
    if(Object.keys(branch.selection).join()!=='parent_id')return [];
    const places:string[]=[];let bytes=0;
    for(const parent of wantedOf(branch.org)?.places??[]) {
      const id=key(branch.org,parent),known=branches.get(id);
      if(parent===branch.parent||ahead.has(id)||carried.has(id)||known!==undefined&&(known.pages.size>0||known.controller!==null))continue;
      if(bytes+parent.length+1>OPEN_BYTES)break;
      places.push(parent);bytes+=parent.length+1;
    }
    return places;
  }

  /** Draws a page read ahead for a branch nobody follows yet, as `publish` draws a followed one. */
  function drawAhead(org:string,parent:string,page:TreeReply):void {
    if(branches.get(key(org,parent))?.pages.size)return;
    const ancestors=page.ancestors??[];
    changed?.(org,[...ancestors,...page.nodes],parent);
    treeWriter.branch(org,parent,page.nodes,page.seq,[...page.hidden,...page.ancestorHidden??[]],ancestors,page.next_cursor??null,page.ordering?[page.ordering]:[]);
  }

  /**
   * Reads the first pages of `places` beside `branch`'s own first read, `OPEN_PER_READ` places a request, all at once:
   * each place's branch shows its page when it is opened (`takeAhead`), and one nobody follows yet is drawn at once
   * (`drawAhead`). A read that fails leaves its places to be read as before, each when it is opened.
   */
  function bringAhead(branch:Branch,selected:Record<string,unknown>,places:readonly string[]):void {
    const {org,reader}=branch;
    for(let at=0;at<places.length;at+=OPEN_PER_READ) {
      const chunk=places.slice(at,at+OPEN_PER_READ),[first,...rest]=chunk;
      if(first===undefined)continue;
      let release:()=>void=()=>undefined;
      const done=new Promise<void>((resolve)=>{release=resolve;});
      for(const parent of chunk)carried.set(key(org,parent),done);
      const controller=new AbortController();aheadReads.add(controller);
      void (async()=>{
        try {
          const asked={...selected,parent_id:first,...(rest.length===0?{}:{open:rest.join(',')})};
          const data=await loadWithRetries(()=>fetchTreePage(org,asked,controller.signal),controller.signal);
          if(controller.signal.aborted||reader!==client.session.getState().readerVersion)return;
          const {open:beside,...page}=data;
          const pages=[{parent_id:first,page},...beside??[]];
          for(const one of pages)ahead.set(key(org,one.parent_id),{reader,selection:JSON.stringify({...selected,parent_id:one.parent_id}),data:one.page,at:Date.now()});
          // Parents before children, so that the tree opens in one pass.
          for(const one of pages.sort((a,b)=>(a.page.ancestors?.length??0)-(b.page.ancestors?.length??0)))drawAhead(org,one.parent_id,one.page);
        } catch {
          // Its places are read as before, each when it is opened.
        } finally {
          aheadReads.delete(controller);
          for(const parent of chunk)if(carried.get(key(org,parent))===done)carried.delete(key(org,parent));
          release();
        }
      })();
    }
  }

  /** Shows the first page read ahead for `branch`, if one waits for it under this reader and order. */
  function takeAhead(branch:Branch,selection:Record<string,unknown>):boolean {
    const id=key(branch.org,branch.parent),kept=ahead.get(id);
    if(kept===undefined)return false;
    ahead.delete(id);
    if(kept.reader!==branch.reader||kept.selection!==JSON.stringify(selection)||Date.now()-kept.at>AHEAD_MS||!kept.data.feed||readHierarchyFeed(kept.data.feed)===null)return false;
    branch.pages.set(FIRST,{window:owned(branch,nextWindow++),data:kept.data,query:selection,version:0,error:null});publish(branch);syncSource(branch.org);
    return true;
  }

  async function read(branch:Branch,cursor=FIRST):Promise<void> {
    if(branch.controller!==null)return;
    const generation=branch.generation,controller=new AbortController(),held=branch.pages.get(cursor),version=held?.version;
    branch.controller=controller;branch.error=null;branch.next=cursor!==FIRST&&held===undefined;
    treeWriter.branchState(branch.org,branch.parent,true,null,branch.next);
    const bringing:string[]=[],kinds:string[]=[],inline:string[]=[];
    let finish:()=>void=()=>undefined;
    const done=new Promise<void>((resolve)=>{finish=resolve;});
    try {
      const selected={...contexts.get(branch.org)?.selection,...branch.selection,...(cursor===FIRST?{}:{cursor})};
      if(cursor===FIRST&&held===undefined) {
        // The view's effects of the same commit run before this continues: its open places are known to `carry` then.
        await Promise.resolve();
        if(!current(branch,generation)||branch.controller!==controller)return;
        // A read on its way that brings this page is waited for, then the page it brought is shown.
        const coming=carried.get(key(branch.org,branch.parent));
        if(coming!==undefined){await coming;if(!current(branch,generation)||branch.controller!==controller)return;}
        if(takeAhead(branch,selected))return;
        // The places the page in view names ride in the root's own request.
        if(branch.parent===branch.org&&Object.keys(branch.selection).join()==='parent_id') {
          for(const id of alongside.get(branch.org)??[]) {
            const at=key(branch.org,id);
            if(id===branch.org||ahead.has(at)||carried.has(at)||branches.get(at)?.pages.size)continue;
            inline.push(id);carried.set(at,done);
          }
          alongside.delete(branch.org);
        }
        bringing.push(...carry(branch));
        // A first visit of a small tree opens its places of these kinds: the root's first read asks for them all at once.
        if(branch.parent===branch.org&&Object.keys(branch.selection).join()==='parent_id')kinds.push(...wantedOf(branch.org)?.kinds??[]);
      }
      // The kinds ride on this request only: the page's own query (its live window) stays the branch's.
      const asked={...selected,...(kinds.length===0?{}:{open_kinds:kinds.join(',')}),...(inline.length===0?{}:{open:inline.join(',')})};
      const own=loadWithRetries(()=>fetchTreePage(branch.org,asked,controller.signal),controller.signal);
      // The open places are asked beside this read, after it: its page waits for none of them.
      bringAhead(branch,selected,bringing);
      const data=await own;
      for(const one of data.open??[])ahead.set(key(branch.org,one.parent_id),{reader:branch.reader,selection:JSON.stringify({...selected,parent_id:one.parent_id}),data:one.page,at:Date.now()});
      if(!current(branch,generation)||branch.controller!==controller||held!==undefined&&(branch.pages.get(cursor)!==held||held.version!==version))return;
      const locator=data.feed?readHierarchyFeed(data.feed):null;
      if(locator===null)throw failure('internal');
      if(held!==undefined&&cursorBoundary(held.data.next_cursor)!==cursorBoundary(data.next_cursor)){
        let later=false;for(const key of branch.pages.keys()){if(later)branch.pages.delete(key);if(key===cursor)later=true;}
      }
      const {open:_brought,...page}=data;
      branch.pages.set(cursor,{window:held?.window??owned(branch,nextWindow++),data:page,query:selected,version:0,error:null});publish(branch);syncSource(branch.org);
      // The pages that came along are drawn at once, parents before children, so that the tree opens in one pass: each
      // branch the view then opens shows the same page (`takeAhead`) and follows it live from there.
      for(const one of [...data.open??[]].sort((a,b)=>(a.page.ancestors?.length??0)-(b.page.ancestors?.length??0)))drawAhead(branch.org,one.parent_id,one.page);
    } catch(error) {
      if(!current(branch,generation)||controller.signal.aborted)return;
      branch.error=error;
      if(error instanceof ApiError&&(error.is('authz.denied')||error.is('not_found'))){
        branch.pages.clear();treeWriter.releaseBranch(branch.org,branch.parent);syncSource(branch.org);
        // A place whose contents are not found is gone (deleted, by anyone): it leaves the tree rather than standing there
        // with Try again under it. A restore's newer row brings it back.
        if(error.is('not_found')&&branch.parent!==branch.org)treeWriter.drop(branch.parent);
      }
    } finally {
      for(const id of inline)if(carried.get(key(branch.org,id))===done)carried.delete(key(branch.org,id));
      finish();
      if(current(branch,generation)&&branch.controller===controller){branch.controller=null;publish(branch);}
    }
  }

  /** The places `org`'s view keeps open, and the kinds a first visit opens; the next first read of one of its branches
   * brings their first pages too (the root's for the kinds). */
  function openAhead(org:string,parents:readonly string[],kinds:readonly string[]=[]):void {
    if(parents.length===0&&kinds.length===0)wanted.delete(org);else wanted.set(org,{places:parents,kinds});
  }

  /** Names the places whose first pages ride in the next first read of `org`'s root, beside its own page. */
  function openWith(org:string,places:readonly string[]):void {
    if(places.length===0)alongside.delete(org);else alongside.set(org,places);
  }
  /** Whether a view still follows the branch of `parent`, as the left bar or a page does. */
  const followed=(org:string,parent:string)=>(branches.get(key(org,parent))?.users??0)>0;
  function configure(org:string,selection:TreeSelection,signal?:unknown):void {
    const before=contexts.get(org);const nextSignal=signal??before?.signal;
    contexts.set(org,{selection,signal:nextSignal});
    // The first report describes the native order already requested by the warm reader.
    if(before!==undefined && JSON.stringify(before.selection)===JSON.stringify(selection)
      && (before.signal===undefined || before.signal===nextSignal))return;
    stopSource(org);
    for(const branch of inOrg(org)){stopBranch(branch);branch.error=null;void read(branch);}
  }
  function watch(org:string,parent:string,selection:TreeSelection={parent_id:parent}):()=>void {
    const id=key(org,parent);let branch=branches.get(id);
    if(branch===undefined){branch={org,parent,selection,users:0,generation:0,reader:client.session.getState().readerVersion,pages:new Map(),controller:null,error:null};branches.set(id,branch);}
    branch.users+=1;if(branch.users===1)void read(branch);
    const held=branch;let active=true;
    return()=>{if(!active)return;active=false;held.users-=1;if(held.users>0)return;stopBranch(held);branches.delete(id);syncSource(org);if(inOrg(org).length===0)contexts.delete(org);};
  }
  function more(org:string,parent:string):void {
    const branch=branches.get(key(org,parent));if(branch===undefined)return;
    const last=[...branch.pages.values()].at(-1);
    if(branch.error!==null||last?.error!==null&&last?.error!==undefined){void read(branch,[...branch.pages.keys()].at(-1)??FIRST);return;}
    if(last?.data.next_cursor)void read(branch,last.data.next_cursor);
  }
  function refresh(org:string):void {
    for(const branch of inOrg(org)){if(branch.pages.size===0)void read(branch);else for(const cursor of branch.pages.keys())void read(branch,cursor);}
  }
  const stopStatus=socket.status?.subscribe((next,previous)=>{
    if(next.phase==='ready'&&previous.phase!=='ready')for(const org of new Set([...branches.values()].filter((branch)=>branch.error!==null).map((branch)=>branch.org)))refresh(org);
  });
  const stopReader=client.session.subscribe((next,previous)=>{
    if(next.readerVersion===previous.readerVersion)return;
    for(const read of aheadReads)read.abort();
    queued.clear();
    ahead.clear();
    const orgs=new Set([...branches.values()].map((branch)=>branch.org));
    for(const org of orgs)stopSource(org);treeWriter.clear();
    for (const branch of branches.values()) {
      stopBranch(branch);
      branch.reader = next.readerVersion;
      branch.error = null;
      if (next.status === 'signed_in') {
        // Let the reader's session listeners release hidden trees before opening any remaining branch.
        const generation = branch.generation;
        queueMicrotask(() => {
          if (current(branch, generation) && branch.pages.size === 0) void read(branch);
        });
      }
    }
    if(next.status==='signed_out')branches.clear();
  });
  const dispose=()=>{stopStatus?.();stopReader();for(const read of aheadReads)read.abort();queued.clear();if(flush!==null){clearTimeout(flush);flush=null;}for(const org of sources.keys())stopSource(org);for(const branch of branches.values())stopBranch(branch);branches.clear();contexts.clear();wanted.clear();alongside.clear();ahead.clear();};
  return {watch,more,refresh,configure,openAhead,openWith,followed,dispose};
}

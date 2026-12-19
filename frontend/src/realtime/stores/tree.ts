/** Tree live state; the socket client owns live updates.
 *
 * The nodes of each root org's tree that the reader may view, as the live feed keeps them: orgs
 * inside the org, projects, topics and threads, each a row with the sequence at which it last
 * changed. Open branches own their pages. A closed branch keeps its own folded row and releases
 * its descendants; native page replacements also remove moved or revoked rows.
 *
 * Components read through the hooks at the end. The writers are for the live connection alone.
 */
import { useMemo, useSyncExternalStore } from 'react';
import { create } from 'zustand';
import { useStoreWithEqualityFn } from 'zustand/traditional';

import { currentThreadDisplay } from '@/lib/threadDisplay';
import type { HiddenItem, TreeNode, ThreadDisplay, HierarchyOrdering } from '@/generated/api-types';
import { changedRows, RowTable } from '@/realtime/stores/treeTable';

export interface TreeBranch {
  ordering?:readonly HierarchyOrdering[];
  orderStamp?:string;
  rows: ReadonlySet<string>;
  hidden: ReadonlySet<string>;
  cursor: string | null;
  ancestors?: ReadonlySet<string>;
  pending?: boolean;
  /** The pending read is of a page not shown yet (More); a re-read of shown pages keeps them as they are, quietly. */
  next?: boolean;
  error?: unknown;
}

export interface OrgTree {
  ordering?:HierarchyOrdering;
  orderVersion?:object;
  /** Default-open folders belong to the initial small-tree cut, never to later creations. */
  initialOpen?:ReadonlySet<string>|null;
  openingSeq?:number;
  /** Identity of the current native opening, independent of names, read counts or equal tree sequences. */
  opening?:object;
  /** Only the pages retained by open branches; absent in the saved shell shape. */
  branches?: ReadonlyMap<string, TreeBranch>;

  /**
   * The tree's structure as one identity. It is replaced only when what laying the tree out reads has changed: a row added, removed,
   * moved, renamed or reordered, a place opened or closed to its children, a document or shortcut counted, an error or a first load,
   * a level read in another way. A thread's state changing (its display, its activity, the facts a place carries of the work below
   * it) leaves it as it was, so that what is made from the structure alone is not made again for it.
   */
  shape?: object;
  /**
   * The tree's names as one identity: replaced only when a row's name, kind, place, address, deletion or archiving changes, or a row
   * comes or goes. What reads names alone (a place's label, the record kept of the tree) asks whether two states have the same one,
   * however many writes lie between them, and does not read a row.
   */
  names?: object;
  /** Every row the feed delivered, deleted ones included, by id. */
  nodes: ReadonlyMap<string, TreeNode>;
  /**
   * The minimal rows of private places the reader administers and may not view, by id: where each lies,
   * its kind, name and first owner, and nothing else. A place is in one map or the other, never both.
   * Absent from a tree that was put together from other rows than the feed's.
   */
  hidden?: ReadonlyMap<string, HiddenItem>;
  /** The tree sequence the rows are as of. */
  lastSeq: number;
  /** Whether the first visible level was loaded at least once. */
  loaded: boolean;
  /** What the last attempt to load it failed with, while nothing newer has succeeded. */
  error: unknown;
}

interface TreeStore {
  byOrg: ReadonlyMap<string, OrgTree>;
}

/** The level that holds the rows a page read in a place the tree shows, once the page has left (see `forgetBranch`). */
const KEPT = 'kept';

/**
 * The rows the levels hold. What a page left in the level of kept rows is held only while its place has no level of its own: an
 * open place's own read is the one that says what leaves it (a deleted or moved row goes at once).
 */
function heldRows(branches: ReadonlyMap<string, TreeBranch>, nodes: ReadonlyMap<string, TreeNode>, withHidden: boolean): Set<string> {
  const held = new Set<string>();
  for (const [key, branch] of branches) {
    for (const id of branch.rows) {
      const parent = key === KEPT ? nodes.get(id)?.parent_id : undefined;
      if (parent !== undefined && parent !== null && branches.has(parent)) continue;
      held.add(id);
    }
    if (withHidden) for (const id of branch.hidden) held.add(id);
    for (const id of branch.ancestors ?? []) held.add(id);
  }
  return held;
}

const NO_ROWS: ReadonlyMap<string, TreeNode> = new Map();
const EMPTY: OrgTree = { nodes: NO_ROWS, hidden: new Map(), lastSeq: 0, loaded: false, error: null };

export const useTreeStore = create<TreeStore>(() => ({ byOrg: new Map() }));

function update(orgId: string, change: (tree: OrgTree) => OrgTree): void {
  useTreeStore.setState((state) => {
    const before = state.byOrg.get(orgId) ?? EMPTY;
    const made = change(before);
    if (made === before) return state;
    // Which rows are not the objects they were is asked once for the structure and the names both.
    let changed: string[] | undefined;
    const rowsChanged = () => (changed ??= changedRows(before.nodes, made.nodes));
    const same = before.shape !== undefined && sameStructure(before, made, rowsChanged);
    const after: OrgTree = { ...made, shape: same ? before.shape : {}, names: same || sameNames(before, made, rowsChanged) ? before.names ?? {} : {} };
    const byOrg = new Map(state.byOrg);
    byOrg.set(orgId, after);
    return { byOrg };
  });
}

/** Whether a row has the name, kind, place, address and standing it had. */
function sameName(held: TreeNode, row: TreeNode): boolean {
  return held.kind === row.kind && held.name === row.name && held.parent_id === row.parent_id && held.address === row.address
    && held.deleted === row.deleted && held.archived === row.archived;
}

/** Whether two states of a tree have the same names (see `OrgTree.names`): the rows that are not the objects they were are asked, no others. */
function sameNames(before: OrgTree, after: OrgTree, rowsChanged: () => readonly string[]): boolean {
  if (before.names === undefined || before.nodes.size !== after.nodes.size) return false;
  for (const id of rowsChanged()) {
    const held = before.nodes.get(id), row = after.nodes.get(id);
    if (held === undefined || row === undefined || !sameName(held, row)) return false;
  }
  return true;
}

/** Whether two states of a tree lay out the same: the whole of what a layout reads, which is all of a row but the state of the work in it. */
function sameStructure(before: OrgTree, after: OrgTree, rowsChanged: () => readonly string[]): boolean {
  if (before.loaded !== after.loaded || before.error !== after.error || before.initialOpen !== after.initialOpen
    || before.opening !== after.opening || before.orderVersion !== after.orderVersion || !sameValue(before.ordering, after.ordering)) return false;
  return sameHidden(before.hidden, after.hidden) && sameLevels(before.branches, after.branches) && sameNodeStructure(before.nodes, after.nodes, rowsChanged);
}

function sameHidden(before: ReadonlyMap<string, HiddenItem> | undefined, after: ReadonlyMap<string, HiddenItem> | undefined): boolean {
  if (before === after) return true;
  if (before?.size !== after?.size || before === undefined || after === undefined) return false;
  for (const [id, row] of after) if (!sameValue(before.get(id), row)) return false;
  return true;
}

function sameLevels(before: ReadonlyMap<string, TreeBranch> | undefined, after: ReadonlyMap<string, TreeBranch> | undefined): boolean {
  if (before === after) return true;
  if (before?.size !== after?.size || before === undefined || after === undefined) return false;
  for (const [id, level] of after) {
    const held = before.get(id);
    if (held === level) continue;
    if (held?.rows !== level.rows || held.hidden !== level.hidden || held.ancestors !== level.ancestors || held.cursor !== level.cursor
      || held.pending !== level.pending || held.next !== level.next || held.error !== level.error || held.orderStamp !== level.orderStamp) return false;
  }
  return true;
}

/** Whether every row stands as it stood. A thread that changed its state under a place that carries no facts of the work below it is
 * not the same: such a place is laid out by walking the rows below it, so the walk is made again. Only the rows that are not the
 * objects they were are asked (`changedRows`: a few for a change of one thread, whatever the tree holds). */
function sameNodeStructure(before: ReadonlyMap<string, TreeNode>, after: ReadonlyMap<string, TreeNode>, rowsChanged: () => readonly string[]): boolean {
  if (before === after) return true;
  if (before.size !== after.size) return false;
  let changed: TreeNode[] | null = null;
  for (const id of rowsChanged()) {
    const held = before.get(id), row = after.get(id);
    if (held === undefined || row === undefined || !sameRowStructure(held, row)) return false;
    if (row.thread !== null) (changed ??= []).push(row);
  }
  for (const row of changed ?? []) {
    let at = row.parent_id === null ? undefined : after.get(row.parent_id);
    for (let steps = 0; at !== undefined && steps <= after.size; steps += 1) {
      if (at.folded === undefined || at.folded === null) return false;
      at = at.parent_id === null ? undefined : after.get(at.parent_id);
    }
  }
  return true;
}

/** The fields of a row that are the state of the work in it, which a layout shows through the row and does not lay out by. */
function sameRowStructure(before: TreeNode, after: TreeNode): boolean {
  const left = before as unknown as Record<string, unknown>, right = after as unknown as Record<string, unknown>;
  // A place that carries no facts of the work below it is laid out by walking the rows below it: all of what it holds is its structure.
  const walked = after.kind !== 'thread' && (after.folded ?? null) === null;
  // Every field of either row, by plain loops: asked of each row a change brings, it makes no list of keys.
  for (const key in left) if (!sameField(key, before, after, walked)) return false;
  for (const key in right) if (!(key in left) && !sameField(key, before, after, walked)) return false;
  return true;
}

function sameField(key: string, before: TreeNode, after: TreeNode, walked: boolean): boolean {
  const left = before as unknown as Record<string, unknown>, right = after as unknown as Record<string, unknown>;
  switch (key) {
    case 'tree_seq':
    case 'activity_at':
      return !walked || left[key] === right[key];
    case 'thread':
      return (before.thread === null) === (after.thread === null);
    case 'folded': {
      const one = before.folded ?? null, other = after.folded ?? null;
      if ((one === null) !== (other === null)) return false;
      return one === null || other === null || !(one.has_children !== other.has_children || one.small_tree !== other.small_tree
        || (one.archived ?? null) === null !== ((other.archived ?? null) === null)
        || (one.archived ?? null)?.has_children !== (other.archived ?? null)?.has_children);
    }
    case 'chat':
      // How far a place's chat has said it is what the row of that chat is laid out by (whether it has a row, and whether it is unread).
      return before.chat.id === after.chat.id && before.chat.seq === after.chat.seq;
    default:
      return sameValue(left[key], right[key]);
  }
}

/** Context can own a row without replacing a newer direct projection of that same row. A row the reader saw deleted is not
 * brought back by a page read before the deletion: only a newer row (a restore's) brings it back. */
function mergeNode(current:TreeNode|undefined,incoming:TreeNode,contextBehindDirect=false):TreeNode {
  if(current!==undefined&&(incoming.tree_seq<current.tree_seq||(contextBehindDirect||current.deleted&&!incoming.deleted)&&incoming.tree_seq===current.tree_seq))return current;
  const display=currentThreadDisplay(incoming.thread?.display,current?.thread?.display);
  const folded=incoming.folded??current?.folded;
  // The row as it came, unless it says nothing of what lies below it and the one held does: that is kept (a row that says it itself is not copied).
  const retained=folded===undefined||folded===incoming.folded?incoming:{...incoming,folded};
  // Its own display is kept as it came: no copy of the row, nor of its thread, is made for what is already so.
  const merged=incoming.thread===null||display===undefined||display===incoming.thread.display?retained:{...retained,thread:{...incoming.thread,display}};
  // A row that comes again as it was (a live window refreshed for a change elsewhere) keeps its object: what is drawn from it
  // is not laid out or drawn again.
  return current!==undefined&&sameValue(current,merged)?current:merged;
}

/**
 * Whether two values read from the server say the same: plain objects, lists and scalars, compared through and through. A change
 * far away asks it of hundreds of rows in one frame, so it makes no list of keys and no closure for any of them.
 */
export function sameValue(one:unknown,other:unknown):boolean {
  if(one===other)return true;
  if(typeof one!=='object'||typeof other!=='object'||one===null||other===null)return false;
  if(Array.isArray(one)||Array.isArray(other)){
    if(!Array.isArray(one)||!Array.isArray(other)||one.length!==other.length)return false;
    for(let at=0;at<one.length;at+=1)if(!sameValue(one[at],other[at]))return false;
    return true;
  }
  const left=one as Record<string,unknown>,right=other as Record<string,unknown>;
  let counted=0;
  for(const key in left) {
    if(!Object.prototype.hasOwnProperty.call(left,key))continue;
    counted+=1;
    if(!Object.prototype.hasOwnProperty.call(right,key)||!sameValue(left[key],right[key]))return false;
  }
  for(const key in right)if(Object.prototype.hasOwnProperty.call(right,key))counted-=1;
  return counted===0;
}

/** One open level to write, and, where the writer knows it, the state of its read (`branchState`). */
export interface BranchWrite {
  parent: string; rows: readonly TreeNode[]; seq: number; minimal?: readonly HiddenItem[]; ancestors?: readonly TreeNode[];
  cursor?: string | null; ordering?: readonly HierarchyOrdering[]; state?: { pending: boolean; error: unknown; next: boolean };
}

/** The open levels `writes` names, written into `tree` in order, with what they no longer hold let go once, after all of them. */
function writeBranches(tree: OrgTree, orgId: string, writes: readonly BranchWrite[]): OrgTree {
  // What the tree holds is copied when a write first changes it, and not before: a window that is refreshed for a change far away and
  // holds what it held (the most of the hundreds one such change brings) writes nothing, and no copy of the whole tree is made for it.
  // The levels and the hidden rows are copied whole. The rows are not, for a change of a few of them (the thread and the places above
  // it): those are written beside the rows the tree holds and made into a table with them at the end (`RowTable`), unless a write takes a
  // row out, which copies them (`ownRows`).
  let branches = (tree.branches ?? new Map<string, TreeBranch>()) as Map<string, TreeBranch>;
  let hidden = (tree.hidden ?? new Map<string, HiddenItem>()) as Map<string, HiddenItem>;
  let ownBranches = tree.branches === undefined, ownHidden = tree.hidden === undefined;
  // (Written as casts: the closures below assign them, which the compiler does not follow from here.)
  let owned = null as Map<string, TreeNode> | null, written = null as Map<string, TreeNode> | null;
  const nodeOf = (id: string): TreeNode | undefined => owned !== null ? owned.get(id) : written?.get(id) ?? tree.nodes.get(id);
  const setBranch = (id: string, level: TreeBranch) => {
    if (!ownBranches) { branches = new Map(branches); ownBranches = true; }
    branches.set(id, level);
  };
  const setNode = (id: string, row: TreeNode) => {
    if (owned !== null) owned.set(id, row);
    else (written ??= new Map()).set(id, row);
  };
  const ownRows = (): Map<string, TreeNode> => {
    if (owned === null) { owned = RowTable.copy(tree.nodes, written); written = null; }
    return owned;
  };
  const ownAll = () => {
    if (!ownBranches) { branches = new Map(branches); ownBranches = true; }
    ownRows();
    if (!ownHidden) { hidden = new Map(hidden); ownHidden = true; }
  };
  const olds: (TreeBranch | undefined)[] = [];
  let sameOrder = true, currentOrder = tree.ordering, lastSeq = tree.lastSeq, root: BranchWrite | undefined;
  // Whether an open level other than a path's holds a row directly, as the levels stand after the writes before this one: asked
  // only of the rows a level carries as the places above it, a few for each write, instead of counting every row of every level.
  let searches: readonly string[] | null = null;
  const ownedElsewhere = (row: TreeNode, parent: string): boolean => {
    // A row lies directly in the level of its own parent, and in the levels of searches, which hold rows of every place: those are
    // asked, and no other level, so that what is asked for each place above a write's rows does not grow with the levels held.
    const home = row.parent_id;
    if (home !== null && home !== parent && home !== 'path' && branches.get(home)?.rows.has(row.id) === true) return true;
    searches ??= ownBranches ? searchLevels(branches) : searchLevelsOf(tree.branches ?? branches);
    for (const source of searches) if (source !== parent && branches.get(source)?.rows.has(row.id) === true) return true;
    return false;
  };
  // Whether the writes can have let a row go: a level that no longer holds a row, a hidden row or a place above it that it held,
  // a row hidden now, or a row that moved. Only then is every row looked at for whether a level still holds it and its parent is
  // still there; a refreshed window that holds what it held (a change far away) is written without walking the whole tree.
  let released = false, added = false;
  const lost = (before: ReadonlySet<string> | undefined, after: ReadonlySet<string>) => {
    if (before !== undefined) for (const id of before) if (!after.has(id)) return true;
    return false;
  };
  // Whether a level holds the same rows, in the same order, as these: then its sets are kept as they were (a window refreshed for
  // a change of one of its rows holds what it held).
  const sameIds = (held: ReadonlySet<string> | undefined, rows: readonly { id: string }[]): held is ReadonlySet<string> => {
    if (held?.size !== rows.length) return false;
    let at = 0;
    for (const id of held) { if (rows[at]?.id !== id) return false; at += 1; }
    return true;
  };
  for (const write of writes) {
    const { parent, rows, seq, minimal = [], ancestors = [], cursor = null, ordering = [] } = write;
    const old = branches.get(parent);
    const orderStamp=JSON.stringify(ordering);
    const sameRows=sameIds(old?.rows,rows);
    sameOrder&&=old?.orderStamp===orderStamp&&sameRows;
    const direct=sameRows?old.rows:new Set(rows.map((row)=>row.id));
    const hiddenIds=sameIds(old?.hidden,minimal)?old.hidden:new Set(minimal.map((row) => row.id));
    const above=sameIds(old?.ancestors,ancestors)?old.ancestors:new Set(ancestors.map((row)=>row.id));
    released||=lost(old?.rows,direct)||lost(old?.hidden,hiddenIds)||lost(old?.ancestors,above);
    const state = write.state;
    const unchanged = old?.rows === direct && old.hidden === hiddenIds && old.ancestors === above && old.cursor === cursor && old.orderStamp === orderStamp
      && (state === undefined ? old.pending === undefined && old.error === undefined && old.next === undefined : old.pending === state.pending && old.error === state.error && old.next === state.next);
    if (!unchanged) setBranch(parent, { ordering,orderStamp,rows: direct, hidden: hiddenIds, ancestors: above, cursor, ...(state ?? {}) });
    for (const list of [ancestors, rows]) for (const row of list) {
      const ownedDirectly=!direct.has(row.id)&&ownedElsewhere(row,parent);
      const before=nodeOf(row.id);
      if(before===undefined)added=true;else if(before.parent_id!==row.parent_id)released=true;
      const merged=mergeNode(before,row,ownedDirectly);
      if(merged!==before)setNode(row.id,merged);
      if(hidden.has(row.id)){if(!ownHidden){hidden=new Map(hidden);ownHidden=true;}hidden.delete(row.id);}
    }
    for (const row of minimal) {
      if((nodeOf(row.id)?.tree_seq??0)>seq)continue;
      ownAll();
      hidden.set(row.id,row);if(ownRows().delete(row.id))released=true;
    }
    olds.push(old);
    currentOrder=parent===orgId?ordering[0]:currentOrder??ordering[0];
    if (parent === orgId) root = write;
    lastSeq = Math.max(lastSeq, seq);
  }
  if (released) {
    ownAll();
    const held = ownRows();
    const retained = heldRows(branches, held, true);
    for (const old of olds) for (const id of old?.rows ?? []) if (!retained.has(id)) {
      held.delete(id);
      branches.delete(id);
    }
    for (const old of olds) for (const id of old?.hidden ?? []) if (!retained.has(id)) hidden.delete(id);
    for (const id of held.keys()) if (!retained.has(id)) held.delete(id);
    for (const id of hidden.keys()) if (!retained.has(id)) hidden.delete(id);
    // A retained child must still have its parent on a retained path. A moved branch loses its old descendants.
    let changed = true;
    while (changed) {
      changed = false;
      for (const [id,row] of held) if (id !== orgId && row.parent_id !== null && !held.has(row.parent_id) && !hidden.has(row.parent_id)) {
        held.delete(id); branches.delete(id); changed = true;
      }
    }
  }
  // The rows as the tree holds them now: the copy a write made where it took a row out, or the rows it held with those written beside them.
  const nodes: ReadonlyMap<string, TreeNode> = owned ?? (written === null ? tree.nodes : RowTable.derive(tree.nodes, written));
  const openingSeq=tree.openingSeq??writes[0]?.seq??0;
  let initialOpen=tree.initialOpen;
  if(initialOpen===undefined && root!==undefined) {
    const folded = nodes.get(orgId)?.folded;
    initialOpen=folded?.small_tree===true?new Set<string>():null;
  }
  // The places a first visit opens grow only with rows that were not there before.
  if(initialOpen!==undefined && initialOpen!==null && (added || initialOpen!==tree.initialOpen)) {
    const defaults=new Set(initialOpen);
    for(const row of nodes.values())if(row.tree_seq<=openingSeq && (row.kind==='org'||row.kind==='project'))defaults.add(row.id);
    initialOpen=defaults;
  }
  // A write clears the tree's own error; the root's read, where it is written with its state, says its own.
  const error = root?.state === undefined ? null : root.state.error;
  return { ...tree, branches, nodes, hidden,ordering:currentOrder,orderVersion:sameOrder?tree.orderVersion:{},opening:tree.opening??{},openingSeq,...(initialOpen===undefined?{}:{initialOpen}), lastSeq, loaded: true, error };
}

/** The keys of the levels of searches, worked out once for each state of the levels: a change far away asks them of each row it writes. */
const searchKeys = new WeakMap<ReadonlyMap<string, TreeBranch>, readonly string[]>();
function searchLevelsOf(branches: ReadonlyMap<string, TreeBranch>): readonly string[] {
  let held = searchKeys.get(branches);
  if (held === undefined) {
    held = searchLevels(branches);
    searchKeys.set(branches, held);
  }
  return held;
}
function searchLevels(branches: ReadonlyMap<string, TreeBranch>): string[] {
  const keys: string[] = [];
  branches.forEach((_level, key) => {
    if (key.startsWith('search:')) keys.push(key);
  });
  return keys;
}

/** The writers. Only the live connection calls them. */
export const treeWriter = {
  /** Path and root readers share this identity from their first request until eviction. */
  begin(orgId: string): void {
    update(orgId, (tree) => tree.opening === undefined ? { ...tree, opening: {} } : tree);
  },

  /** Replace one open level. Descendants belong to their own explicit branch readers. */
  branch(orgId: string, parent: string, rows: readonly TreeNode[], seq: number, minimal: readonly HiddenItem[] = [], ancestors: readonly TreeNode[] = [], cursor: string | null = null,ordering:readonly HierarchyOrdering[]=[]): void {
    update(orgId, (tree) => writeBranches(tree, orgId, [{ parent, rows, seq, minimal, ancestors, cursor, ordering }]));
  },

  /**
   * Replace several open levels in one write, each with the state of its read: what a burst of live windows brings (a change far
   * below refreshes every window whose rows above it carry its folded facts) is drawn once instead of once for each window.
   */
  branches(orgId: string, writes: readonly BranchWrite[]): void {
    if (writes.length > 0) update(orgId, (tree) => writeBranches(tree, orgId, writes));
  },

  /** Pending and failed parts keep their own line, while previously read rows remain visible. */
  branchState(orgId:string,parent:string,pending:boolean,error:unknown,next=false):void {
    update(orgId,(tree)=>{
      const branches=new Map(tree.branches),held=branches.get(parent) ?? {rows:new Set<string>(),hidden:new Set<string>(),cursor:null};
      branches.set(parent,{...held,pending,next,error});
      return {...tree,branches,...(parent===orgId?{error}: {})};
    });
  },

  /**
   * A search page owns no collapsed descendants and can be released independently. Any other page that leaves (the places below
   * a place, as a home screen reads them) takes with it only what the tree does not show: the rows lying in a place that a level
   * of the tree holds, folded or open, stay known whichever page read them, so that the keys go on through the closed places.
   */
  forgetBranch(orgId:string,parent:string):void {
    update(orgId,(tree)=>{
      const leaving=tree.branches?.get(parent);
      const branches=new Map(tree.branches);branches.delete(parent);
      if(leaving!==undefined && !parent.startsWith('search:') && !parent.startsWith('find:')) {
        const shown=new Set([...branches.values()].flatMap((branch)=>[...branch.rows,...branch.ancestors ?? []]));shown.add(orgId);
        const kept=new Set([...branches.get(KEPT)?.rows ?? []].filter((id)=>tree.nodes.has(id)));
        // The rows the page read, in the order of the tree: each one whose place is shown, or is itself kept, stays.
        for(let grew=true;grew;) {
          grew=false;
          for(const id of leaving.rows) {
            const above=tree.nodes.get(id)?.parent_id ?? null;
            if(above===null || kept.has(id) || shown.has(id)) continue;
            if(shown.has(above) || kept.has(above)) { kept.add(id); grew=true; }
          }
        }
        if(kept.size>0) branches.set(KEPT,{rows:kept,hidden:new Set(),cursor:null});else branches.delete(KEPT);
      }
      const ids=heldRows(branches,tree.nodes,true);ids.add(orgId);
      return {...tree,branches,nodes:new Map([...tree.nodes].filter(([id])=>ids.has(id))),hidden:new Map([...tree.hidden ?? []].filter(([id])=>ids.has(id)))};
    });
  },

  /** An address contributes only its own ancestry, never every sibling along the way. */
  reveal(orgId: string, rows: readonly TreeNode[], seq: number): void {
    update(orgId, (tree) => {
      const branches=new Map(tree.branches);branches.set('path',{rows:new Set(rows.map((row)=>row.id)),hidden:new Set(),cursor:null});
      const retained=heldRows(branches,tree.nodes,false);retained.add(orgId);
      const nodes=new Map(tree.nodes);
      for(const row of rows)nodes.set(row.id,mergeNode(nodes.get(row.id),row));
      for(const id of nodes.keys())if(!retained.has(id))nodes.delete(id);
      return {...tree,branches,nodes,lastSeq:Math.max(tree.lastSeq,seq)};
    });
  },

  /** Closing a branch drops every child page and descendant row immediately. */
  releaseBranch(orgId: string, parent: string): void {
    update(orgId, (tree) => {
      const remove = new Set<string>();
      for (const id of [...tree.nodes.keys(), ...tree.hidden?.keys() ?? []]) {
        let at: string | null | undefined = id;
        const seen = new Set<string>();
        while (at !== null && at !== undefined && !seen.has(at)) {
          if (at === parent) { if (id !== parent) remove.add(id); break; }
          seen.add(at); at = tree.nodes.get(at)?.parent_id ?? tree.hidden?.get(at)?.parent_id;
        }
      }
      const nodes = new Map([...tree.nodes].filter(([id]) => !remove.has(id)));
      const hidden = new Map([...tree.hidden ?? []].filter(([id]) => !remove.has(id)));
      const branches = new Map([...tree.branches ?? []].filter(([id]) => id !== parent && !remove.has(id)));
      return { ...tree, nodes, hidden, branches };
    });
  },

  /**
   * A place the reader just deleted leaves every tree that holds it at once, with everything under it: their rows read
   * deleted, at the sequence they had, until the feed's own rows say how they stand. The deletion's rows are newer and keep
   * them out; a restore's are newer again and bring them back. Nothing waits for the live connection to say it. Answers the
   * rows it took out, the place's own among them where a tree held it.
   */
  drop(placeId: string): string[] {
    const dropped = new Set<string>();
    for (const [orgId, tree] of useTreeStore.getState().byOrg) {
      if (tree.nodes.get(placeId)?.deleted !== false) continue;
      update(orgId, (before) => {
        let nodes: Map<string, TreeNode> | null = null;
        for (const [id, row] of before.nodes) {
          if (row.deleted) continue;
          // The place itself, or a row that has it above.
          let at: string | null = id;
          const seen = new Set<string>();
          while (at !== null && at !== placeId && !seen.has(at)) { seen.add(at); at = before.nodes.get(at)?.parent_id ?? null; }
          if (at !== placeId) continue;
          nodes ??= new Map(before.nodes);
          nodes.set(id, { ...row, deleted: true });
          dropped.add(id);
        }
        return nodes === null ? before : { ...before, nodes };
      });
    }
    return [...dropped];
  },

  /** The row held for an id in an org's tree, deleted or not. */
  row(orgId: string, id: string): TreeNode | undefined {
    return useTreeStore.getState().byOrg.get(orgId)?.nodes.get(id);
  },

  /** Applies a personal icon update only to a thread this live tree already authorizes. */
  display(threadId: string, display: ThreadDisplay): void {
    for (const [orgId, tree] of useTreeStore.getState().byOrg) {
      const row = tree.nodes.get(threadId);
      if (!row?.thread || row.deleted || row.thread.display === display || currentThreadDisplay(display, row.thread.display) !== display) continue;
      const thread = row.thread;
      update(orgId, (before) => ({ ...before, nodes: RowTable.derive(before.nodes, new Map([[threadId, { ...row, thread: { ...thread, display } }]])) }));
    }
  },
  /** Takes a whole tree in place of what was held, with the minimal rows of what the reader administers. */
  reset(orgId: string, nodes: readonly TreeNode[], seq: number, hidden: readonly HiddenItem[] = []): void {
    update(orgId, (before) => ({
      nodes: new Map(nodes.map((node) => {
        const display = currentThreadDisplay(node.thread?.display, before.nodes.get(node.id)?.thread?.display);
        return [node.id, node.thread === null || display === undefined ? node : { ...node, thread: { ...node.thread, display } }];
      })),
      hidden: new Map(hidden.map((row) => [row.id, row])),
      lastSeq: seq,
      loaded: true,
      error: null,
    }));
  },

  /**
   * Takes rows that changed: each readable row replaces the row held only when it is newer. A minimal row
   * carries no sequence of its own: it is as of the frame that brought it, so it replaces what is held of
   * that place when the frame is newer than what was read; a readable row of a place takes it out again.
   */
  apply(orgId: string, rows: readonly TreeNode[], seq: number, hidden: readonly HiddenItem[] = []): void {
    update(orgId, (tree) => {
      let nodes: Map<string, TreeNode> | null = null;
      let minimal: Map<string, HiddenItem> | null = null;
      const heldHidden = tree.hidden ?? new Map<string, HiddenItem>();
      for (const row of rows) {
        const held = tree.nodes.get(row.id);
        if (held !== undefined && held.tree_seq >= row.tree_seq) continue;
        nodes ??= new Map(tree.nodes);
        const display = currentThreadDisplay(row.thread?.display, held?.thread?.display);
        nodes.set(row.id, row.thread === null || display === undefined ? row : { ...row, thread: { ...row.thread, display } });
        if (heldHidden.has(row.id)) {
          minimal ??= new Map(heldHidden);
          minimal.delete(row.id);
        }
      }
      if (seq > tree.lastSeq || tree.lastSeq === 0) {
        for (const row of hidden) {
          minimal ??= new Map(heldHidden);
          minimal.set(row.id, row);
          if ((nodes ?? tree.nodes).has(row.id)) {
            nodes ??= new Map(tree.nodes);
            nodes.delete(row.id);
          }
        }
      }
      if (nodes === null && minimal === null && seq <= tree.lastSeq) return tree;
      return { ...tree, nodes: nodes ?? tree.nodes, hidden: minimal ?? heldHidden, lastSeq: Math.max(tree.lastSeq, seq), error: null };
    });
  },

  /** Records that the tree could not be loaded. What is held stays, to be read greyed. */
  failed(orgId: string, error: unknown): void {
    update(orgId, (tree) => ({ ...tree, error }));
  },

  /** Forgets a tree nobody shows any more. */
  evict(orgId: string): void {
    useTreeStore.setState((state) => {
      if (!state.byOrg.has(orgId)) return state;
      const byOrg = new Map(state.byOrg);
      byOrg.delete(orgId);
      return { byOrg };
    });
  },

  /** Forgets everything: whoever was signed in has left. */
  clear(): void {
    useTreeStore.setState({ byOrg: new Map() });
  },
};

// ---------------------------------------------------------------- reading

/** The tree of a root org as far as it has arrived. */
export function useOrgTree(orgId: string | null): OrgTree {
  return useTreeStore((state) => (orgId === null ? EMPTY : (state.byOrg.get(orgId) ?? EMPTY)));
}

/** The tree of a root org as far as it has arrived, with its rows as they stood when the tree last changed in structure: it is the
 * same object while only the state of the work in its rows changes. What is read from it is what a layout reads (where each row
 * stands, its name, its kind); what a row shows of the work in it is read from the row itself (`useTreeNode`). `live` gives the
 * tree as it stands now, for a reader that lays out by what the work is (done places hidden, the reader's own rows alone, the
 * newest change first). */
export function useOrgStructure(orgId: string | null, live = false): OrgTree {
  return useStoreWithEqualityFn(
    useTreeStore,
    (state) => (orgId === null ? EMPTY : (state.byOrg.get(orgId) ?? EMPTY)),
    live ? Object.is : (before, after) => before === after || (before.shape !== undefined && before.shape === after.shape),
  );
}

/** Who asks to hear of one row, by its id: a change of a row tells only those who read it, and does not ask every row of a
 * tree of thousands whether it was the one. */
const watchers = new Map<string, Set<() => void>>();

useTreeStore.subscribe((state, before) => {
  if (watchers.size === 0) return;
  const tell = (id: string) => {
    const held = watchers.get(id);
    if (held !== undefined) for (const listen of [...held]) listen();
  };
  for (const [orgId, tree] of state.byOrg) {
    const held = before.byOrg.get(orgId)?.nodes;
    if (held === tree.nodes) continue;
    // The rows that are not the objects they were: a few for a change of one thread, whatever the tree holds.
    for (const id of changedRows(held ?? NO_ROWS, tree.nodes)) tell(id);
  }
  for (const [orgId, tree] of before.byOrg) if (!state.byOrg.has(orgId)) for (const id of tree.nodes.keys()) tell(id);
});

function watchRow(id: string): (listen: () => void) => () => void {
  return (listen) => {
    let held = watchers.get(id);
    if (held === undefined) watchers.set(id, (held = new Set()));
    held.add(listen);
    return () => {
      held.delete(listen);
      if (held.size === 0 && watchers.get(id) === held) watchers.delete(id);
    };
  };
}

/** A row by its id, in whichever tree holds it, deleted or not; `undefined` while none does. */
function rowOf(nodeId: string | null | undefined): TreeNode | undefined {
  if (nodeId === null || nodeId === undefined) return undefined;
  for (const tree of useTreeStore.getState().byOrg.values()) {
    const node = tree.nodes.get(nodeId);
    if (node !== undefined) return node;
  }
  return undefined;
}

const NEVER = (): (() => void) => () => undefined;


/** A node by its id, in whichever tree holds it; `null` while none does, or when it was deleted. */
export function useTreeNode(nodeId: string | null | undefined): TreeNode | null {
  const subscribe = useMemo(() => (nodeId === null || nodeId === undefined ? NEVER : watchRow(nodeId)), [nodeId]);
  const node = useSyncExternalStore(subscribe, () => rowOf(nodeId));
  return node === undefined || node.deleted ? null : node;
}

/** Whether a tree holds the node's row as deleted: what was deleted is known to be gone at once, before any list of what
 * points to it is read again. False while no tree holds it. */
export function useTreeNodeDeleted(nodeId: string | null | undefined): boolean {
  return useTreeStore((state) => {
    if (nodeId === null || nodeId === undefined) return false;
    for (const tree of state.byOrg.values()) {
      const node = tree.nodes.get(nodeId);
      if (node !== undefined) return node.deleted;
    }
    return false;
  });
}

/** The nodes from the root org down to a node, the node itself last; empty while the node is not held. */
export function pathTo(tree: OrgTree, nodeId: string): TreeNode[] {
  const path: TreeNode[] = [];
  let at = tree.nodes.get(nodeId);
  // A tree is no deeper than its rows are many; the count guards against a row that names itself above.
  for (let steps = 0; at !== undefined && steps <= tree.nodes.size; steps += 1) {
    path.unshift(at);
    at = at.parent_id === null ? undefined : tree.nodes.get(at.parent_id);
  }
  return path;
}

/** A reader of the owning org stays put when a node in its tree changes. */
export function useNodeOrg(nodeId: string | null | undefined): string | null {
  return useTreeStore(({ byOrg }) => {
    if (nodeId !== null && nodeId !== undefined) for (const [orgId, tree] of byOrg) if (tree.nodes.has(nodeId)) return orgId;
    return null;
  });
}

/** The path to a node, and the root org whose tree holds it. */
export function useNodePath(nodeId: string | null | undefined): NodePath {
  return useStoreWithEqualityFn(useTreeStore, (state) => findPath(state.byOrg, nodeId ?? null), samePath);
}

/** Immutable snapshots are compared once, however many captions subscribe to them. Weak keys retain neither snapshot. */
const nameComparisons = new WeakMap<ReadonlyMap<string, OrgTree>, WeakMap<ReadonlyMap<string, OrgTree>, boolean>>();

export function sameNameTrees(before: ReadonlyMap<string, OrgTree>, after: ReadonlyMap<string, OrgTree>): boolean {
  if (before === after) return true;
  let compared = nameComparisons.get(after);
  const held = compared?.get(before);
  if (held !== undefined) return held;
  const same = namesEqual(before, after);
  if (compared === undefined) {
    compared = new WeakMap();
    nameComparisons.set(after, compared);
  }
  compared.set(before, same);
  return same;
}

/** Labels depend on visible membership, names and ancestry, never a thread's activity. */
function namesEqual(before: ReadonlyMap<string, OrgTree>, after: ReadonlyMap<string, OrgTree>): boolean {
  if (before.size !== after.size) return false;
  for (const [id, tree] of after) {
    const held = before.get(id);
    if (held === undefined) return false;
    if (held.nodes === tree.nodes) continue;
    // Two states of a tree that were written through the store say whether their names are the same by one identity.
    if (held.names !== undefined && held.names === tree.names) continue;
    if (held.nodes.size !== tree.nodes.size) return false;
    // (`forEach` makes no pair and no iterator for any row; it cannot stop, so the verdict is a field the visit sets.)
    const verdict = { same: true };
    tree.nodes.forEach((node) => {
      const old = held.nodes.get(node.id);
      if (verdict.same && old !== node && (old === undefined || !sameName(old, node))) verdict.same = false;
    });
    if (!verdict.same) return false;
  }
  return true;
}

/**
 * The ids of the rows of a tree by their parent, worked out once for each structure of it (`shape`): a thread that changes its state
 * far away leaves the rows where they stand, and the children of each place with them. A tree that has no structure of its own yet
 * is worked out for the state of its rows.
 */
const childrenOfShape = new WeakMap<object, ReadonlyMap<string, readonly string[]>>();
function childrenOf(tree: OrgTree): ReadonlyMap<string, readonly string[]> {
  const key = tree.shape ?? tree.nodes;
  const held = childrenOfShape.get(key);
  if (held !== undefined) return held;
  const children = new Map<string, string[]>();
  tree.nodes.forEach((row) => {
    if (row.parent_id === null) return;
    const list = children.get(row.parent_id);
    if (list === undefined) children.set(row.parent_id, [row.id]);
    else list.push(row.id);
  });
  childrenOfShape.set(key, children);
  return children;
}

function rowsBelow(tree: OrgTree, placeId: string): ReadonlyMap<string, TreeNode> {
  const children = childrenOf(tree), below = new Map<string, TreeNode>();
  const pending = [...(children.get(placeId) ?? [])];
  for (let id = pending.pop(); id !== undefined; id = pending.pop()) {
    const row = tree.nodes.get(id);
    if (row === undefined) continue;
    below.set(id, row);
    pending.push(...(children.get(id) ?? []));
  }
  return below;
}

const sameRows = (before: ReadonlyMap<string, TreeNode>, after: ReadonlyMap<string, TreeNode>): boolean => {
  if (before === after) return true;
  if (before.size !== after.size) return false;
  for (const row of after.values()) if (before.get(row.id) !== row) return false;
  return true;
};

/**
 * The rows that lie under a place, itself left out, deleted ones among them: one map that stays the same while none of them
 * changed, so that a screen of the place is not drawn again for a change elsewhere in its tree.
 */
export function useRowsBelow(orgId: string | null, placeId: string): ReadonlyMap<string, TreeNode> {
  return useStoreWithEqualityFn(useTreeStore, (state) => rowsBelow(orgId === null ? EMPTY : state.byOrg.get(orgId) ?? EMPTY, placeId), sameRows);
}

/**
 * Every native row of this path stays current; an unrelated thread cannot redraw its readers. What a place on the way carries
 * of the work below it (`folded`) changes with any thread under it, the root org's with every thread of the tree, and no
 * reader of a path draws it: a row that differs only there is the row it was.
 */
function samePath(before: NodePath, after: NodePath): boolean {
  return before.orgId === after.orgId && before.path.length === after.path.length
    && before.path.every((node, index) => samePathRow(node, after.path[index]));
}

function samePathRow(one: TreeNode, other: TreeNode | undefined): boolean {
  if (one === other) return true;
  if (other === undefined) return false;
  const left = one as unknown as Record<string, unknown>, right = other as unknown as Record<string, unknown>;
  // Every field but `folded`, those of either row, by plain loops: asked of each row of a path for each reader of a path, at every
  // change, it makes no list of keys.
  for (const key in left) if (key !== 'folded' && !sameValue(left[key], right[key])) return false;
  for (const key in right) if (key !== 'folded' && !(key in left) && right[key] !== undefined) return false;
  return true;
}

export interface NodePath {
  /** The root org whose tree holds the node. */
  orgId: string | null;
  path: TreeNode[];
}

function findPath(byOrg: ReadonlyMap<string, OrgTree>, nodeId: string | null): NodePath {
  if (nodeId !== null) {
    for (const [orgId, tree] of byOrg) {
      if (tree.nodes.has(nodeId)) return { orgId, path: pathTo(tree, nodeId) };
    }
  }
  return { orgId: null, path: [] };
}

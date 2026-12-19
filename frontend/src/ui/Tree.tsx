/** Shared Tree component (collections); primitives are wrapped here.
 *
 * Things that lie inside one another, as rows that open and close. The keyboard works it as it
 * works a tree anywhere: up and down from row to row, right to open a row or step into it, left to
 * close it or step out of it, Home and End to its ends, a letter to the next row that begins with
 * it, Enter to go where the row leads.
 *
 * The tree is given its rows already laid out in order, each with its depth, so that a tree of
 * thousands is one flat list, and a row whose thing did not change is not drawn again. A row is not
 * even looked at again when nothing about it changed: the rows are drawn in runs of a few dozen, and a
 * run none of whose rows changed is passed over as one, so that a change to one row of two thousand
 * costs the drawing of one run and not the visiting of every row. A run that is far out of view is not
 * laid out, styled or painted by the browser at all (`content-visibility`), and takes the room its rows
 * would. Where a run begins is decided by its first row alone, so that a row opened or removed changes
 * the run it lies in and no run after it.
 *
 * Only the runs near the view are drawn as rows. A run that lies far from it is drawn as plain lines, one element for each row with
 * the row's name for its text and the height of a row, so that the room, and the browser's search for a name, stay what they are
 * while the page holds a few elements for the rows and not the some twenty that a row is made of. A run is drawn in full when it
 * comes within one screen of the view and goes back to lines only when it is more than three screens away, so that a wheel turn, a
 * page key or an arrow key never meets a line, and scrolling back and forth does not draw the same runs again. What the tree must
 * reach is drawn first: the runs of the row that has the keyboard, of the row of the screen in view, of a row a key moves to, of a
 * row that something inside holds the focus of, that was right-clicked, is carried or is dragged over, and `reachRow` draws the run
 * of a row for what lies outside the tree, as the staying places and the reveal of a row do.
 *
 * A tree can be one of ticks: a row that carries `tick` has a box before its name, ticked, empty or half
 * ticked (`'mixed'`, a row whose rows below are some ticked and some not), and a press on the row, or the space
 * bar on it, asks `onTick` for the other state. The arrow keys still go from row to row and open and close
 * rows, so a list of choices that lies in places is chosen with the keyboard as it is walked.
 */
import { Check, ChevronRight, Minus } from 'lucide-react';
import {
  type CSSProperties,
  type DragEvent,
  type FocusEvent,
  type KeyboardEvent,
  memo,
  type MouseEvent,
  type ReactElement,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { flushSync } from 'react-dom';

import { isComposing } from '@/lib/shortcuts';
import { cx } from '@/ui/cx';
import { newPositionsMemory, treePositions, type TreePositions } from '@/ui/treePositions';

export interface TreeRow<Item> {
  id: string;
  /** The complete accessible name when the visible row uses a shorter name. */
  label?: string;
  /** A short reason or state read alongside the row name. */
  description?: string;
  /** An unavailable choice remains reachable so its reason can be read. */
  disabled?: boolean;
  /** How deep it lies, from 0. */
  depth: number;
  item: Item;
  /** Whether rows lie under it, so that it opens and closes. */
  expandable: boolean;
  expanded: boolean;
  /** The row it lies under, or `null` at the top. */
  parentId: string | null;
  /** Gives the row a box: ticked, empty, or half ticked. Absent, the row has none. */
  tick?: boolean | 'mixed';
  /** The box is shown but cannot be changed, for a thing that may not be chosen. */
  tickLocked?: boolean;
}

export interface TreeProps<Item> {
  /** A flat arrangement has no hierarchy gutter or reserved expander. */
  flat?: boolean;
  /** What the tree is of, for a screen reader. */
  label: string;
  /** The rows that are in view, in order from top to bottom. */
  rows: readonly TreeRow<Item>[];
  /** The row of the screen in view: marked, and scrolled to when it changes. */
  currentId?: string | null;
  onExpandedChange: (id: string, expanded: boolean) => void;
  /** Asked when a row with a box is pressed, or has the space bar pressed on it, for the state it is to be in. */
  onTick?: (row: TreeRow<Item>, on: boolean) => void;
  /** A single-choice picker selects a row by press, Enter or Space. */
  onPick?: (row: TreeRow<Item>) => void;
  /** The name of a row, by which a typed letter finds it. */
  nameOf: (item: Item) => string;
  /**
   * What a row shows after its arrow. A link in it is where Enter goes. It must be the same function
   * from one drawing to the next for rows to be spared.
   */
  renderRow: (row: TreeRow<Item>, state: { current: boolean }) => ReactNode;
  /**
   * Puts something round the whole row, as its right-click menu does. Like `renderRow` it must be
   * the same function from one drawing to the next for rows to be spared.
   */
  wrapRow?: (row: TreeRow<Item>, element: ReactElement) => ReactElement;
  className?: string;
}

/** How long typed letters count as one word: the usual pause between two keys of a name, and no more. */
const TYPE_AHEAD_MS = 600;

/** How many levels are indented by a whole step: six is as deep as a person reads a tree by its indentation alone. */
const FULL_STEP_LEVELS = 6;

/** About how many rows make a run: few enough that a run is drawn again within a frame, many enough that two thousand rows are some fifty runs to look at. */
const RUN_ROWS = 40;
/** The most rows in a run, so that a stretch of rows none of which begins one is still cut. */
const RUN_MAX_ROWS = 120;

/** How far from the view, in screens, a run is drawn in full: one, so that a wheel turn, a page key or an arrow key never meets a run of lines. */
const DRAW_WITHIN_SCREENS = 1;
/** How far a run that was drawn in full may go before it is lines again: three screens, so that scrolling back and forth does not draw the same runs again. */
const KEEP_WITHIN_SCREENS = 3;
/** What is sent to the tree, from the row of a line, to have the run of that row drawn in full (see `reachRow`). */
const REACH_ROW = 'orch-tree-reach-row';
const NO_RUNS: ReadonlySet<string> = new Set();

/** Whether a row begins a run: about one row in `RUN_ROWS`, by a hash of its id (FNV-1a), which is the same wherever the row stands. */
function beginsRun(id: string): boolean {
  let hash = 0x811c9dc5;
  for (let at = 0; at < id.length; at += 1) {
    hash ^= id.charCodeAt(at);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0) % RUN_ROWS === 0;
}

/**
 * Computed geometry: a step of the spacing scale for each level, and half a step for each level beyond the sixth, so that a
 * tree that goes very deep (folders in folders) still leaves its names some room. A line that stands for a row adds the room of
 * the row's arrow (its size and the gap after it), so that the name stands where it stands in the row.
 */
function indentOf(depth: number, flat: boolean, line: boolean): CSSProperties {
  const deeper = Math.max(0, depth - FULL_STEP_LEVELS);
  return {
    paddingInlineStart: flat
      ? 'var(--spacing-2)'
      : `calc(var(--spacing-4) * ${depth - deeper} + var(--spacing-2) * ${deeper} + var(--spacing-1)${line ? ' + var(--spacing-5)' : ''})`,
  };
}

interface RowProps<Item> {
  flat: boolean;
  row: TreeRow<Item>;
  current: boolean;
  tabbable: boolean;
  position: number;
  setSize: number;
  renderRow: TreeProps<Item>['renderRow'];
  wrapRow: TreeProps<Item>['wrapRow'];
  onToggle: (id: string, expanded: boolean) => void;
  onTick: TreeProps<Item>['onTick'];
  onPick: TreeProps<Item>['onPick'];
  onFocusRow: (id: string) => void;
}

/** The box of a row with ticks, drawn as the shared checkbox is: the row itself is what a screen reader and the keyboard reach. */
function TickBox({ state, locked }: { state: boolean | 'mixed'; locked: boolean }) {
  return (
    <span
      aria-hidden
      data-state={state === 'mixed' ? 'indeterminate' : state ? 'checked' : 'unchecked'}
      className={cx(
        'inline-flex size-4 shrink-0 items-center justify-center rounded-sm border transition-colors',
        'border-border-strong bg-surface group-hover/row:border-text-subtle',
        'data-[state=checked]:border-accent-solid data-[state=checked]:bg-accent-solid data-[state=checked]:text-text-on-accent',
        'data-[state=indeterminate]:border-accent-solid data-[state=indeterminate]:bg-accent-solid data-[state=indeterminate]:text-text-on-accent',
        locked && 'border-border bg-bg-muted text-text-disabled group-hover/row:border-border data-[state=checked]:border-border data-[state=checked]:bg-bg-muted data-[state=checked]:text-text-disabled',
      )}
    >
      {state === 'mixed' ? <Minus size={12} strokeWidth={3} /> : state ? <Check size={12} strokeWidth={3} /> : null}
    </span>
  );
}

function RowInner<Item>({
  flat,
  row,
  current,
  tabbable,
  position,
  setSize,
  renderRow,
  wrapRow,
  onToggle,
  onTick,
  onPick,
  onFocusRow,
}: RowProps<Item>) {
  const indent = indentOf(row.depth, flat, false);
  const element = (
    <div
      role="treeitem"
      aria-label={row.label}
      aria-description={row.description}
      aria-disabled={row.disabled === true ? true : undefined}
      data-tree-row={row.id}
      aria-level={row.depth + 1}
      aria-posinset={position}
      aria-setsize={setSize}
      aria-expanded={row.expandable ? row.expanded : undefined}
      aria-selected={current}
      aria-checked={row.tick === undefined ? undefined : row.tick === 'mixed' ? 'mixed' : row.tick}
      aria-current={current && onPick === undefined ? 'page' : undefined}
      tabIndex={tabbable ? 0 : -1}
      style={indent}
      onClick={
        onPick === undefined && (row.tick === undefined || onTick === undefined)
          ? undefined
          : (event) => {
              // A press on a link or a button in the row is theirs.
              if (row.disabled === true || row.tickLocked === true || (event.target as HTMLElement).closest('a, button') !== null) return;
              if (onPick !== undefined) onPick(row);
              else onTick?.(row, row.tick !== true);
            }
      }
      className={cx(
        // One line is the row's height; a name or a reason that a narrow list wraps (they are never cut) makes the row taller
        // instead of running into the next one.
        'group/row focus-inset relative mx-1 flex min-h-(--row-height) cursor-default items-center gap-1 rounded-md py-1 pr-2 text-base select-none',
        current ? 'bg-accent-subtle text-text' : row.disabled === true ? 'text-text-disabled' : 'text-text-muted hover:bg-bg-muted hover:text-text',
      )}
      onFocus={(event) => {
        if (event.target === event.currentTarget) onFocusRow(row.id);
      }}
    >
      {!flat && <span
        aria-hidden
        className={cx(
          'flex size-4 shrink-0 items-center justify-center rounded-sm text-text-subtle',
          row.expandable ? 'hover:bg-border hover:text-text' : 'invisible',
        )}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          onToggle(row.id, !row.expanded);
        }}
      >
        <ChevronRight className={cx('transition-transform', row.expanded && 'rotate-90')} />
      </span>}
      {row.tick !== undefined && <TickBox state={row.tick} locked={row.tickLocked === true} />}
      {renderRow(row, { current })}
    </div>
  );
  return wrapRow === undefined ? element : wrapRow(row, element);
}

const Row = memo(RowInner, (before, after) => {
  return (
    before.flat === after.flat &&
    before.current === after.current &&
    before.tabbable === after.tabbable &&
    before.position === after.position &&
    before.setSize === after.setSize &&
    before.renderRow === after.renderRow &&
    before.wrapRow === after.wrapRow &&
    before.onToggle === after.onToggle &&
    before.onTick === after.onTick &&
    before.onPick === after.onPick &&
    before.onFocusRow === after.onFocusRow &&
    before.row.id === after.row.id &&
    before.row.tick === after.row.tick &&
    before.row.tickLocked === after.row.tickLocked &&
    before.row.label === after.row.label &&
    before.row.description === after.row.description &&
    before.row.disabled === after.row.disabled &&
    before.row.item === after.row.item &&
    before.row.depth === after.row.depth &&
    before.row.expandable === after.row.expandable &&
    before.row.expanded === after.row.expanded
  );
}) as typeof RowInner;

/** What a row is drawn from, kept as one thing so that a row, and a run of rows, can be told apart from what they were. */
interface RowView<Item> {
  row: TreeRow<Item>;
  current: boolean;
  tabbable: boolean;
  position: number;
  setSize: number;
  /** Which sibling index supplied these positions, without keeping old index maps alive. */
  placeStamp: TreePositions['stamp'];
  /** Whether a run of rows begins with it; the same wherever it stands. */
  begins: boolean;
}

/** Whether a view still says what a row, with where it stands, says. */
function stillSays<Item>(view: RowView<Item>, row: TreeRow<Item>, current: boolean, tabbable: boolean, position: number, setSize: number): boolean {
  if (view.current !== current || view.tabbable !== tabbable || view.position !== position || view.setSize !== setSize) return false;
  const held = view.row;
  return (
    held === row ||
    (held.id === row.id &&
      held.item === row.item &&
      held.depth === row.depth &&
      held.expandable === row.expandable &&
      held.expanded === row.expanded &&
      held.tick === row.tick &&
      held.tickLocked === row.tickLocked &&
      held.label === row.label &&
      held.description === row.description &&
      held.disabled === row.disabled &&
      held.parentId === row.parentId)
  );
}

interface RunProps<Item> {
  flat: boolean;
  views: readonly RowView<Item>[];
  /** Whether the rows are drawn in full: otherwise each is a plain line. */
  full: boolean;
  /** Tells the tree which element is the run that begins with a row, and when it is gone. */
  watch: (key: string, element: HTMLElement | null) => void;
  nameOf: (item: Item) => string;
  renderRow: TreeProps<Item>['renderRow'];
  wrapRow: TreeProps<Item>['wrapRow'];
  onToggle: (id: string, expanded: boolean) => void;
  onTick: TreeProps<Item>['onTick'];
  onPick: TreeProps<Item>['onPick'];
  onFocusRow: (id: string) => void;
}

/**
 * A run of rows, drawn again only when one of them is another view than it was. It stands in an element that has no role of its own
 * and that the browser may leave out of its layout, styling and painting while it is far out of view, and until then it keeps the
 * room its rows take (they all have the height of a row). Far from the view it holds one plain line for each row, with its name
 * and the room of a row: no components, no icons, no menus. The lines are for the eyes and for the browser's search for a name; a
 * reader of the screen is told of the rows that are drawn.
 */
function RunInner<Item>({ flat, views, full, watch, nameOf, renderRow, wrapRow, onToggle, onTick, onPick, onFocusRow }: RunProps<Item>) {
  const key = views[0]?.row.id ?? '';
  const ref = useCallback((element: HTMLDivElement | null) => watch(key, element), [watch, key]);
  return (
    <div
      ref={ref}
      role="none"
      data-tree-run={key}
      className="shrink-0 [content-visibility:auto]"
      style={{ containIntrinsicBlockSize: `calc(var(--row-height) * ${views.length})` }}
    >
      {full
        ? views.map((view) => (
            <Row
              flat={flat}
              key={view.row.id}
              row={view.row}
              current={view.current}
              tabbable={view.tabbable}
              position={view.position}
              setSize={view.setSize}
              renderRow={renderRow}
              wrapRow={wrapRow}
              onToggle={onToggle}
              onTick={onTick}
              onPick={onPick}
              onFocusRow={onFocusRow}
            />
          ))
        : views.map((view) => (
            <div
              key={view.row.id}
              aria-hidden
              data-tree-plain={view.row.id}
              className="mx-1 min-h-(--row-height) truncate pr-2 text-base leading-(--row-height) text-text-muted"
              style={indentOf(view.row.depth, flat, true)}
            >
              {nameOf(view.row.item)}
            </div>
          ))}
    </div>
  );
}

const Run = memo(RunInner, (before, after) => {
  if (
    before.flat !== after.flat ||
    before.full !== after.full ||
    before.watch !== after.watch ||
    before.nameOf !== after.nameOf ||
    before.renderRow !== after.renderRow ||
    before.wrapRow !== after.wrapRow ||
    before.onToggle !== after.onToggle ||
    before.onTick !== after.onTick ||
    before.onPick !== after.onPick ||
    before.onFocusRow !== after.onFocusRow ||
    before.views.length !== after.views.length
  ) {
    return false;
  }
  return before.views.every((view, at) => view === after.views[at]);
}) as typeof RunInner;

/** The nearest ancestor that scrolls, which is what the tree is looked at through; none where the page itself scrolls. */
function scrollerOf(element: HTMLElement): HTMLElement | null {
  for (let at = element.parentElement; at !== null; at = at.parentElement) {
    const { overflowY } = getComputedStyle(at);
    if (overflowY === 'auto' || overflowY === 'scroll' || overflowY === 'overlay') return at;
  }
  return null;
}

/** Whether an element lies within some screens of the view: what an observer would say of it, for a run no observer has spoken of yet. */
function liesWithin(element: HTMLElement, scroller: HTMLElement | null, screens: number): boolean {
  if (element.getClientRects().length === 0) return false;
  const view = scroller?.getBoundingClientRect();
  const top = view?.top ?? 0;
  const bottom = view?.bottom ?? window.innerHeight;
  const room = (bottom - top) * screens;
  const box = element.getBoundingClientRect();
  return box.bottom >= top - room && box.top <= bottom + room;
}

/** The set with the keys added, or taken away; the same set where that changes nothing, so that nothing is drawn again for it. */
function withKeys(set: ReadonlySet<string>, keys: readonly string[], add: boolean): ReadonlySet<string> {
  if (keys.every((key) => set.has(key) === add)) return set;
  const next = new Set(set);
  for (const key of keys) {
    if (add) next.add(key);
    else next.delete(key);
  }
  return next;
}

interface RunWatch {
  /** The run elements, by the id of the row each begins with. */
  elements: Map<string, HTMLElement>;
  /** The runs that were looked at, by an observer or by the first look: no other is looked at again. */
  looked: Set<string>;
}

interface RunObservers {
  scroller: HTMLElement | null;
  drawing: IntersectionObserver;
  keeping: IntersectionObserver;
}

/**
 * Which runs lie near the view: those that come within `DRAW_WITHIN_SCREENS` of it, and stay so until they are more than
 * `KEEP_WITHIN_SCREENS` away, which two observers of the one scroller say, each by the margin of its own. A run that no observer has
 * spoken of is looked at when it is first drawn, before it is first painted, so that rows in view are never lines for a frame. Where
 * a page has no observers, every run is near.
 */
function useNearRuns(windowed: boolean) {
  const [near, setNear] = useState<ReadonlySet<string>>(NO_RUNS);
  const [watching] = useState<RunWatch>(() => ({ elements: new Map(), looked: new Set() }));
  const observers = useRef<RunObservers | null>(null);
  const scroller = useRef<HTMLElement | null | undefined>(undefined);

  // The observers are made when there is a run to watch, over the scroller that the first run lies in.
  const observe = useCallback(() => {
    if (!windowed || observers.current !== null) return;
    const first = watching.elements.values().next();
    if (first.done === true) return;
    scroller.current ??= scrollerOf(first.value);
    const root = scroller.current;
    // What the last report of each run says is what counts: a run that left and came back in one report is near.
    const report = (enters: boolean) => (entries: IntersectionObserverEntry[]) => {
      const latest = new Map<string, boolean>();
      for (const entry of entries) {
        const key = (entry.target as HTMLElement).dataset.treeRun;
        if (key === undefined) continue;
        watching.looked.add(key);
        latest.set(key, entry.isIntersecting);
      }
      const keys = [...latest].filter(([, inside]) => (enters ? inside : !inside)).map(([key]) => key);
      if (keys.length > 0) setNear((before) => withKeys(before, keys, enters));
    };
    const made = {
      scroller: root,
      drawing: new IntersectionObserver(report(true), { root, rootMargin: `${DRAW_WITHIN_SCREENS * 100}% 0px` }),
      keeping: new IntersectionObserver(report(false), { root, rootMargin: `${KEEP_WITHIN_SCREENS * 100}% 0px` }),
    };
    observers.current = made;
    for (const element of watching.elements.values()) {
      made.drawing.observe(element);
      made.keeping.observe(element);
    }
  }, [windowed, watching]);

  const watch = useCallback(
    (key: string, element: HTMLElement | null) => {
      if (!windowed) return;
      if (element !== null) {
        watching.elements.set(key, element);
        observers.current?.drawing.observe(element);
        observers.current?.keeping.observe(element);
        observe();
        if (!watching.looked.has(key)) {
          watching.looked.add(key);
          if (liesWithin(element, scroller.current ?? null, DRAW_WITHIN_SCREENS)) setNear((before) => withKeys(before, [key], true));
        }
        return;
      }
      const gone = watching.elements.get(key);
      if (gone === undefined) return;
      watching.elements.delete(key);
      watching.looked.delete(key);
      observers.current?.drawing.unobserve(gone);
      observers.current?.keeping.unobserve(gone);
      // A run of that name that comes again lies where it lies then: it is not near for what was said of the run that went.
      setNear((before) => withKeys(before, [key], false));
    },
    [windowed, watching, observe],
  );

  useEffect(() => {
    observe();
    return () => {
      observers.current?.drawing.disconnect();
      observers.current?.keeping.disconnect();
      observers.current = null;
    };
  }, [observe]);
  return { near, watch };
}

/** The id of the row that an event happened in, if it happened in one. */
function rowOfEvent(event: { target: EventTarget }): string | null {
  return event.target instanceof Element ? (event.target.closest('[data-tree-row]')?.getAttribute('data-tree-row') ?? null) : null;
}

/**
 * Draws the run of a row of a tree in full where it stands as plain lines, and gives the row: for what lies outside the tree and
 * acts on a row that may be far from the view (it scrolls to it, or gives it the keyboard). Where the row is drawn already it is
 * given as it is. A row of no tree is not found.
 */
export function reachRow(id: string, within: ParentNode = document): HTMLElement | null {
  const named = (attribute: string) => `[${attribute}="${CSS.escape(id)}"]`;
  const row = within.querySelector<HTMLElement>(named('data-tree-row'));
  if (row !== null) return row;
  within.querySelector(named('data-tree-plain'))?.dispatchEvent(new Event(REACH_ROW, { bubbles: true }));
  return within.querySelector<HTMLElement>(named('data-tree-row'));
}

export function Tree<Item>({
  flat = false,
  label,
  rows,
  currentId = null,
  onExpandedChange,
  onTick,
  onPick,
  nameOf,
  renderRow,
  wrapRow,
  className,
}: TreeProps<Item>) {
  const container = useRef<HTMLDivElement>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  // The row that something inside has the focus of, that was right-clicked or dragged over, and the row that is carried: their runs are
  // drawn in full whatever the observers say, for a menu, a field or a drag that is theirs would be taken away with them.
  const [touchedId, setTouchedId] = useState<string | null>(null);
  const [carriedId, setCarriedId] = useState<string | null>(null);
  const typed = useRef({ text: '', at: 0 });
  const windowed = typeof IntersectionObserver !== 'undefined';
  const { near, watch } = useNearRuns(windowed);

  // Where each row stands among the rows under the same one, for a screen reader's "3 of 7".
  const [positionMemory] = useState(newPositionsMemory);
  const places = useMemo(() => treePositions(rows, positionMemory), [rows, positionMemory]);

  // One row takes the Tab key: the one last focused if it is still in view, else the current
  // screen's, else the first.
  const tabId = useMemo(() => {
    if (focusId !== null && rows.some((row) => row.id === focusId)) return focusId;
    if (currentId !== null && rows.some((row) => row.id === currentId)) return currentId;
    return rows[0]?.id ?? null;
  }, [focusId, currentId, rows]);

  // The latest of what the caller gave to open and close a row, behind one function that stays the same, so that a caller
  // whose function changes with every drawing does not make every run be drawn again.
  const toggle = useRef(onExpandedChange);
  useEffect(() => {
    toggle.current = onExpandedChange;
  }, [onExpandedChange]);
  const onToggle = useCallback((id: string, expanded: boolean) => toggle.current(id, expanded), []);
  // The same for what a press on a box asks: one function that stays the same while the tree has ticks at all.
  const tick = useRef(onTick);
  useEffect(() => {
    tick.current = onTick;
  }, [onTick]);
  const ticking = onTick !== undefined;
  const onBox = useCallback((row: TreeRow<Item>, on: boolean) => tick.current?.(row, on), []);
  const pick = useRef(onPick);
  useEffect(() => { pick.current = onPick; }, [onPick]);
  const picking = onPick !== undefined;
  const onChoice = useCallback((row: TreeRow<Item>) => { if (row.disabled !== true && row.tickLocked !== true) pick.current?.(row); }, []);
  // And the name of a row, for the lines that stand for rows far from the view.
  const names = useRef(nameOf);
  useEffect(() => {
    names.current = nameOf;
  }, [nameOf]);
  const nameOfRow = useCallback((item: Item) => names.current(item), []);

  // Each row as what it is drawn from, the same object as before where nothing about it changed, in runs.
  const [kept] = useState(() => new Map<string, RowView<Item>>());
  const runs = useMemo(() => {
    const views: RowView<Item>[] = [];
    for (const row of rows) {
      const current = row.id === currentId;
      const tabbable = row.id === tabId;
      const held = kept.get(row.id);
      if (held?.row === row && held.placeStamp === places.stamp && held.current === current && held.tabbable === tabbable) {
        views.push(held);
        continue;
      }
      const position = places.position.get(row.id) ?? 1;
      const setSize = places.sizes.get(row.parentId) ?? 1;
      if (held !== undefined && stillSays(held, row, current, tabbable, position, setSize)) {
        held.placeStamp = places.stamp;
        views.push(held);
        continue;
      }
      const made: RowView<Item> = { row, current, tabbable, position, setSize, placeStamp: places.stamp, begins: held?.begins ?? beginsRun(row.id) };
      kept.set(row.id, made);
      views.push(made);
    }
    // What was kept of rows that are no longer in view is let go.
    if (kept.size > views.length) {
      const inView = new Set(views.map((view) => view.row.id));
      for (const id of kept.keys()) if (!inView.has(id)) kept.delete(id);
    }
    const made: RowView<Item>[][] = [];
    let run: RowView<Item>[] = [];
    for (const view of views) {
      if (run.length > 0 && (run.length >= RUN_MAX_ROWS || view.begins)) {
        made.push(run);
        run = [];
      }
      run.push(view);
    }
    if (run.length > 0) made.push(run);
    return made;
  }, [rows, currentId, tabId, places, kept]);

  // The runs that are drawn in full: those near the view, and those of the rows the tree must reach.
  const full = useMemo(() => {
    const reach = [tabId, currentId, touchedId, carriedId].filter((id): id is string => id !== null);
    const keys = new Set<string>();
    for (const views of runs) {
      const key = views[0]?.row.id;
      if (key !== undefined && reach.some((id) => views.some((view) => view.row.id === id))) keys.add(key);
    }
    return keys;
  }, [runs, tabId, currentId, touchedId, carriedId]);

  const elementOf = useCallback(
    (id: string) => container.current?.querySelector<HTMLElement>(`[data-tree-row="${CSS.escape(id)}"]`) ?? null,
    [],
  );

  // A row that is to be given the keyboard or scrolled to is drawn first, in the same breath: the run it lies in is made in full before
  // the focus or the scroll goes to it, whatever the observers say.
  const focusRow = useCallback(
    (id: string | undefined) => {
      if (id === undefined) return;
      if (elementOf(id) === null) flushSync(() => setFocusId(id));
      else setFocusId(id);
      elementOf(id)?.focus();
    },
    [elementOf],
  );
  const reach = useCallback(
    (id: string) => {
      if (elementOf(id) === null) flushSync(() => setTouchedId(id));
    },
    [elementOf],
  );
  useEffect(() => {
    const tree = container.current;
    if (tree === null) return;
    const onReach = (event: Event) => {
      const id = event.target instanceof Element ? event.target.getAttribute('data-tree-plain') : null;
      if (id === null) return;
      event.stopPropagation();
      reach(id);
    };
    tree.addEventListener(REACH_ROW, onReach);
    return () => tree.removeEventListener(REACH_ROW, onReach);
  }, [reach]);
  const onTouch = (event: FocusEvent<HTMLDivElement> | MouseEvent<HTMLDivElement> | DragEvent<HTMLDivElement>) => {
    const id = rowOfEvent(event);
    if (id !== null) setTouchedId(id);
  };

  // The keyboard may be on a row that stands for rows on their way (a place's children while they are read) and that goes when they come: it
  // goes to the first of them (or, where none took the row's place, to the row now in its place), instead of to the page.
  const keyboard = useRef(false);
  const standingAt = useRef<{ id: string; parentId: string | null; index: number } | null>(null);
  const wanted = useRef<string | null>(null);
  useLayoutEffect(() => {
    const was = standingAt.current;
    if (was !== null && keyboard.current && (document.activeElement === null || document.activeElement === document.body) && !rows.some((row) => row.id === was.id)) {
      const next = (was.parentId === null ? undefined : rows.find((row) => row.parentId === was.parentId)) ?? rows[Math.min(was.index, rows.length - 1)];
      if (next !== undefined) {
        setFocusId(next.id);
        setTouchedId(next.id);
        wanted.current = next.id;
      }
    }
    const at = focusId === null ? -1 : rows.findIndex((row) => row.id === focusId);
    const held = rows[at];
    standingAt.current = held === undefined ? null : { id: held.id, parentId: held.parentId, index: at };
  }, [rows, focusId]);
  useLayoutEffect(() => {
    const id = wanted.current;
    if (id === null) return;
    const element = elementOf(id);
    if (element === null) return;
    wanted.current = null;
    element.focus();
  }, [rows, focusId, touchedId, elementOf]);

  // The row of the screen in view is brought into view when the screen changes.
  useEffect(() => {
    if (currentId !== null) elementOf(currentId)?.scrollIntoView({ block: 'nearest' });
  }, [currentId, elementOf]);

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isComposing(event.nativeEvent) || event.altKey) return;
    const target = event.target as HTMLElement;
    // Keys pressed inside something a row holds (a button, a field) are that thing's.
    if (target.getAttribute('role') !== 'treeitem') return;
    // Mod+Enter opens where the row leads in a new browser tab, as a middle click on its link does.
    if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
      const link = target.querySelector<HTMLAnchorElement>('a[href]');
      if (link !== null) window.open(link.href, '_blank', 'noopener');
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (event.ctrlKey || event.metaKey) return;
    const index = rows.findIndex((row) => row.id === target.dataset.treeRow);
    const row = rows[index];
    if (row === undefined) return;

    const done = () => {
      event.preventDefault();
      event.stopPropagation();
    };

    switch (event.key) {
      case 'ArrowDown':
        focusRow(rows[index + 1]?.id);
        done();
        return;
      case 'ArrowUp':
        focusRow(rows[index - 1]?.id);
        done();
        return;
      case 'Home':
        focusRow(rows[0]?.id);
        done();
        return;
      case 'End':
        focusRow(rows.at(-1)?.id);
        done();
        return;
      case 'ArrowRight':
        if (row.expandable && !row.expanded) onExpandedChange(row.id, true);
        else if (row.expandable && rows[index + 1]?.parentId === row.id) focusRow(rows[index + 1]?.id);
        done();
        return;
      case 'ArrowLeft':
        if (row.expandable && row.expanded) onExpandedChange(row.id, false);
        else if (row.parentId !== null) focusRow(row.parentId);
        done();
        return;
      case 'Enter':
        if (picking) onChoice(row);
        else target.querySelector<HTMLElement>('a[href]')?.click();
        done();
        return;
      case ' ':
        if (picking) onChoice(row);
        else if (row.tick !== undefined && ticking) {
          if (row.disabled !== true && row.tickLocked !== true) onBox(row, row.tick !== true);
        } else if (row.expandable) onExpandedChange(row.id, !row.expanded);
        done();
        return;
      default:
    }

    if (event.key.length === 1 && event.key !== ' ' && !event.shiftKey) {
      const now = Date.now();
      const text = (now - typed.current.at > TYPE_AHEAD_MS ? '' : typed.current.text) + event.key.toLocaleLowerCase();
      typed.current = { text, at: now };
      // A single letter goes on to the next match; more letters refine where the search stands.
      const from = text.length === 1 ? index + 1 : index;
      for (let step = 0; step < rows.length; step += 1) {
        const candidate = rows[(from + step) % rows.length];
        if (candidate !== undefined && nameOf(candidate.item).toLocaleLowerCase().startsWith(text)) {
          focusRow(candidate.id);
          done();
          return;
        }
      }
    }
  };

  return (
    <div
      ref={container}
      role="tree"
      aria-label={label}
      className={cx('flex flex-col', className)}
      onKeyDown={onKeyDown}
      onFocus={(event) => { keyboard.current = true; onTouch(event); }}
      onBlur={(event) => { if (event.target.isConnected) keyboard.current = false; }}
      onContextMenu={onTouch}
      onDragEnter={onTouch}
      onDragStart={(event) => setCarriedId(rowOfEvent(event))}
      onDragEnd={() => setCarriedId(null)}
      onDrop={() => setCarriedId(null)}
    >
      {runs.map((views) => (
        <Run
          flat={flat}
          key={views[0]?.row.id}
          views={views}
          full={!windowed || full.has(views[0]?.row.id ?? '') || near.has(views[0]?.row.id ?? '')}
          watch={watch}
          nameOf={nameOfRow}
          renderRow={renderRow}
          wrapRow={wrapRow}
          onToggle={onToggle}
          onTick={ticking ? onBox : undefined}
          onPick={picking ? onChoice : undefined}
          onFocusRow={setFocusId}
        />
      ))}
    </div>
  );
}

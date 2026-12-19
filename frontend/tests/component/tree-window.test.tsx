/** A tree of hundreds of rows draws only the runs near the view as rows; the runs far from it are plain lines with the names of their rows. */
import { act, fireEvent, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { reachRow, Tree, type TreeRow } from '@/ui/Tree';

interface Thing {
  name: string;
}

/** Twelve groups of forty and their heads: some five hundred rows, a good many screens of a view of twenty-five. */
const GROUPS = 12;
const IN_GROUP = 40;
const ROW_PX = 32;
const VIEW_PX = 800;

function rowsOf(): TreeRow<Thing>[] {
  const rows: TreeRow<Thing>[] = [];
  for (let group = 0; group < GROUPS; group += 1) {
    const id = `g${group}`;
    rows.push({ id, depth: 0, parentId: null, expandable: true, expanded: true, item: { name: `Group ${group}` } });
    for (let at = 0; at < IN_GROUP; at += 1) rows.push({ id: `${id}-${at}`, depth: 1, parentId: id, expandable: false, expanded: false, item: { name: `Thing ${group}.${at}` } });
  }
  return rows;
}

/** What an observer is told, and by whom: the tests say what the browser would say. */
class Observer {
  static all: Observer[] = [];
  readonly seen = new Set<Element>();
  constructor(readonly call: IntersectionObserverCallback, readonly options: IntersectionObserverInit | undefined) {
    Observer.all.push(this);
  }
  observe(element: Element) { this.seen.add(element); }
  unobserve(element: Element) { this.seen.delete(element); }
  disconnect() { this.seen.clear(); }
  takeRecords() { return []; }
  /** Says of runs, by the id of the row each begins with, whether they intersect the view with the margin of this observer. */
  say(runs: Record<string, boolean>) {
    const entries = Object.entries(runs).map(([key, isIntersecting]) => ({ target: document.querySelector(`[data-tree-run="${key}"]`)!, isIntersecting }));
    act(() => this.call(entries as IntersectionObserverEntry[], this as unknown as IntersectionObserver));
  }
}
const drawing = () => Observer.all.find((observer) => observer.options?.rootMargin === '100% 0px')!;
const keeping = () => Observer.all.find((observer) => observer.options?.rootMargin === '300% 0px')!;

/** The room each run takes where the view stands: the page is a scroller of VIEW_PX, scrolled to `scrolled`. */
let scrolled = 0;
let scroller: HTMLElement | null = null;
const box = (top: number, bottom: number) => ({ top, bottom, left: 0, right: 100, width: 100, height: bottom - top, x: 0, y: top, toJSON: () => ({}) }) as DOMRect;

beforeEach(() => {
  Observer.all = [];
  scrolled = 0;
  vi.stubGlobal('IntersectionObserver', Observer);
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    if (this.dataset.testScroller !== undefined) return box(0, VIEW_PX);
    if (this.dataset.treeRun === undefined) return box(0, 0);
    let before = 0;
    for (let at = this.previousElementSibling; at !== null; at = at.previousElementSibling) before += at.childElementCount;
    const top = before * ROW_PX - scrolled;
    return box(top, top + this.childElementCount * ROW_PX);
  });
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockImplementation(function (this: HTMLElement) {
    return (this.dataset.treeRun === undefined ? [] : [box(0, 1)]) as unknown as DOMRectList;
  });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const onExpandedChange = () => undefined;
const nameOf = (thing: Thing) => thing.name;
const renderRow = (row: TreeRow<Thing>) => <span>{row.item.name}<input aria-label={`field ${row.id}`} /></span>;

function show(currentId: string | null = null) {
  const rows = rowsOf();
  const view = render(
    <div data-test-scroller style={{ overflowY: 'auto' }}>
      <Tree label="Things" rows={rows} currentId={currentId} onExpandedChange={onExpandedChange} nameOf={nameOf} renderRow={renderRow} />
    </div>,
  );
  const tree = view.container.querySelector<HTMLElement>('[role="tree"]')!;
  scroller = view.container.firstElementChild as HTMLElement;
  return { ...view, rows, tree };
}
const drawn = (tree: HTMLElement, id: string) => tree.querySelector(`[data-tree-row="${id}"]`) !== null;
const plain = (tree: HTMLElement, id: string) => tree.querySelector(`[data-tree-plain="${id}"]`) !== null;
const runOf = (tree: HTMLElement, id: string) => tree.querySelector(`[data-tree-row="${id}"], [data-tree-plain="${id}"]`)!.closest<HTMLElement>('[data-tree-run]')!.dataset.treeRun!;

describe('a tree whose rows lie many screens from the view', () => {
  it('draws the rows within a screen of the view and holds a plain line, with its name, for every other row', () => {
    const { tree, rows } = show();
    // Each row is one line of the tree, drawn or plain, and the lines are as many as the rows.
    expect(tree.querySelectorAll('[data-tree-run] > *')).toHaveLength(rows.length);
    expect(drawn(tree, 'g0')).toBe(true);
    expect(drawn(tree, 'g0-10')).toBe(true);
    const last = rows.at(-1)!;
    expect(drawn(tree, last.id)).toBe(false);
    const line = tree.querySelector(`[data-tree-plain="${last.id}"]`)!;
    expect(line.textContent).toBe(last.item.name);
    expect(line.getAttribute('aria-hidden')).toBe('true');
    expect(line.getAttribute('role')).toBeNull();
    // What a reader of the screen is told of is the rows that are drawn, with their places.
    expect(tree.querySelectorAll('[role="treeitem"]').length).toBeLessThan(rows.length / 2);
    expect(tree.querySelector('[data-tree-row="g0-10"]')?.getAttribute('aria-posinset')).toBe('11');
    expect(tree.querySelector('[data-tree-row="g0-10"]')?.getAttribute('aria-setsize')).toBe(String(IN_GROUP));
    // One observer for a screen and one for three, over the scroller.
    expect(drawing().options?.root).toBe(scroller);
    expect(keeping().options?.root).toBe(scroller);
  });

  it('draws a run in full when it comes within a screen, and lets it go only when it is more than three away', () => {
    const { tree, rows } = show();
    const far = runOf(tree, rows.at(-1)!.id);
    expect(drawn(tree, far)).toBe(false);
    drawing().say({ [far]: true });
    expect(drawn(tree, far)).toBe(true);
    // Out of the first screen, still within three: it stays drawn.
    drawing().say({ [far]: false });
    expect(drawn(tree, far)).toBe(true);
    keeping().say({ [far]: true });
    expect(drawn(tree, far)).toBe(true);
    // Beyond three: plain lines again, with the same names.
    keeping().say({ [far]: false });
    expect(drawn(tree, far)).toBe(false);
    expect(plain(tree, far)).toBe(true);
    expect(tree.querySelectorAll('[data-tree-run] > *')).toHaveLength(rows.length);
  });

  it('draws the run of a row that a key moves to before the focus goes to it', () => {
    const { tree, rows } = show();
    const lastId = rows.at(-1)!.id;
    const first = tree.querySelector<HTMLElement>('[data-tree-row="g0"]')!;
    first.focus();
    expect(drawn(tree, lastId)).toBe(false);
    fireEvent.keyDown(first, { key: 'End' });
    expect(document.activeElement).toBe(tree.querySelector(`[data-tree-row="${lastId}"]`));
    // The first run goes far from the view, and Home brings it back with the focus.
    keeping().say({ [runOf(tree, 'g0')]: false });
    expect(drawn(tree, 'g0')).toBe(false);
    fireEvent.keyDown(document.activeElement!, { key: 'Home' });
    expect(document.activeElement).toBe(tree.querySelector('[data-tree-row="g0"]'));
    // A letter goes to the row that begins with it, wherever it lies: from the last row it goes round to the first.
    fireEvent.keyDown(document.activeElement!, { key: 'End' });
    keeping().say({ [runOf(tree, 'g0')]: false });
    expect(drawn(tree, 'g0')).toBe(false);
    fireEvent.keyDown(document.activeElement!, { key: 'g' });
    expect(document.activeElement).toBe(tree.querySelector('[data-tree-row="g0"]'));
    // The left key goes to the head of the group that the row lies in.
    fireEvent.keyDown(document.activeElement!, { key: 'End' });
    keeping().say({ [runOf(tree, `g${GROUPS - 1}`)]: false });
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(tree.querySelector(`[data-tree-row="g${GROUPS - 1}"]`));
  });

  it('draws the run of the row of the screen in view, and of the row that has the keyboard, wherever they lie', () => {
    const rows = rowsOf();
    const lastRun = rows.at(-1)!.id;
    const { tree } = show(lastRun);
    expect(drawn(tree, lastRun)).toBe(true);
    expect(tree.querySelector(`[data-tree-row="${lastRun}"]`)?.getAttribute('aria-selected')).toBe('true');
    // The first row, which takes the Tab key, is drawn as well, with only these two runs far from the view drawn.
    expect(drawn(tree, 'g0')).toBe(true);
  });

  it('keeps the run of a row that holds the focus of a field, is right-clicked or is carried, whatever the observers say', () => {
    const { tree, rows } = show();
    const target = rows.at(-1)!.id;
    const far = runOf(tree, target);
    drawing().say({ [far]: true });
    expect(drawn(tree, target)).toBe(true);
    // A field in a row has the focus: that is a row being renamed.
    const field = tree.querySelector<HTMLElement>(`[aria-label="field ${target}"]`)!;
    fireEvent.focus(field);
    keeping().say({ [far]: false });
    expect(drawn(tree, target)).toBe(true);
    // The keyboard goes elsewhere: the run is let go.
    fireEvent.focus(tree.querySelector<HTMLElement>('[data-tree-row="g0"]')!);
    expect(drawn(tree, target)).toBe(false);
    // A right click is a menu that is held.
    drawing().say({ [far]: true });
    expect(drawn(tree, target)).toBe(true);
    fireEvent.contextMenu(tree.querySelector<HTMLElement>(`[data-tree-row="${target}"]`)!);
    keeping().say({ [far]: false });
    expect(drawn(tree, target)).toBe(true);
    fireEvent.focus(tree.querySelector<HTMLElement>('[data-tree-row="g0"]')!);
    expect(drawn(tree, target)).toBe(false);
    // A row that is carried keeps its run until it is dropped, though the scroll takes it far from the view.
    drawing().say({ [far]: true });
    const carried = tree.querySelector<HTMLElement>(`[data-tree-row="${target}"]`)!;
    fireEvent.dragStart(carried);
    keeping().say({ [far]: false });
    expect(drawn(tree, target)).toBe(true);
    fireEvent.dragEnd(carried);
    expect(drawn(tree, target)).toBe(false);
  });

  it('draws the run of a row that something outside the tree is to scroll to, and gives the row', () => {
    const { container, tree, rows } = show();
    const target = rows.at(-3)!.id;
    expect(container.querySelector(`[data-tree-row="${target}"]`)).toBeNull();
    let row: HTMLElement | null = null;
    act(() => { row = reachRow(target, container); });
    expect(row).toBe(tree.querySelector(`[data-tree-row="${target}"]`));
    expect(row).not.toBeNull();
    // A row that is drawn is given as it is; a row of no tree is not found.
    expect(reachRow('g0', container)).toBe(tree.querySelector('[data-tree-row="g0"]'));
    expect(reachRow('nowhere', container)).toBeNull();
  });

  it('looks at a run that is new before it is first painted, so that rows in view are never lines', () => {
    // The view is far down the page: the rows there are drawn at once, and the rows at the top are lines.
    scrolled = 300 * ROW_PX;
    const { tree } = show();
    expect(drawn(tree, 'g3-30')).toBe(false);
    expect(drawn(tree, 'g7-13')).toBe(true);
    expect(drawn(tree, 'g7-20')).toBe(true);
  });
});

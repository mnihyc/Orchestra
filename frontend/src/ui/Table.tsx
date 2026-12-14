/** Shared Table component (collections); primitives are wrapped here.
 *
 * Rows of the same things with the same facts about each, under names for the columns. The first
 * column is what the row is, and holds the link that opens it. A column that cannot fit is left out
 * as the room it lies in narrows, and what it said moves into the first column's own lines: the
 * screen draws those for a narrow place, so a table becomes a list of cards without a second layout.
 * A table whose rows have acts gives each row its menu, which opens under the right mouse button and
 * with the menu key and `Shift+F10` for whatever of the row has the keyboard.
 */
import { defaultRangeExtractor, useVirtualizer } from '@tanstack/react-virtual';
import { createContext, Fragment, type MouseEvent, type ReactNode, useCallback, useContext, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { ContextEntries, ContextMenu } from '@/ui/ContextMenu';
import { cx } from '@/ui/cx';
import type { MenuEntry } from '@/ui/Menu';
import { onOwnControl } from '@/ui/RowSelection';
import { usePageScroller } from '@/ui/pageScroll';
import { ScrollRegion } from '@/ui/ScrollRegion';

/** A shared first-line band matches small controls without changing chips outside the table. */
const cellFrame = 'flex min-h-(--control-sm) items-center leading-(--control-sm) [&_.resource-chip]:min-h-(--control-sm) [&_[data-status-chip]]:min-h-(--control-sm)';

/** How wide the room round the table is, in pixels, when each step of `from` begins to show a column. */
const ROOM = { sm: 480, md: 640, lg: 800, xl: 1000 } as const;

export type Room = keyof typeof ROOM;

const TableRoom = createContext(Number.POSITIVE_INFINITY);

/** Whether the table a cell stands in has only a small room (a phone, a side bar): its row acts are drawn by their icons. */
export function useNarrowTable(): boolean {
  return useContext(TableRoom) < ROOM.sm;
}

export interface Column<Row> {
  id: string;
  header: ReactNode;
  /** Keeps the header for screen readers only: the column of a row's menu. */
  hideHeader?: boolean;
  /**
   * What the column says of a row. `shown` holds the ids of the columns drawn at this width, so that a
   * cell can say what a column that was left out would have said.
   */
  cell: (row: Row, shown: ReadonlySet<string>) => ReactNode;
  /** The narrowest room the column is shown in; always shown when absent. */
  from?: Room;
  /** The one row-identity column that takes spare room; defaults to `name`, then the first column.
   * Other columns keep their content width. Set false on a leading selection column with another identity id.
   */
  grow?: boolean;
  align?: 'start' | 'end';
  /** Classes of the header cell and of every cell, for a width. */
  className?: string;
}

export interface TableSection<Row> { id: string; heading: ReactNode; rows: readonly Row[] }

export interface TableProps<Row> {
  /** What the table is of, for a screen reader. */
  label: string;
  columns: readonly Column<Row>[];
  rows: readonly Row[];
  /** Group headers share this same table and virtual scrolling surface. */
  sections?: readonly TableSection<Row>[];
  rowKey: (row: Row) => string;
  /** Named resource lists bound identities and disclose full values on hover/focus; wide data tables retain intrinsic sizing. */
  boundedIdentity?: boolean;
  /** Keep the table bounded and draw only visible rows when a long, paged list has been loaded. */
  virtual?: boolean;
  /** The main list of its page: as tall as the window leaves under the page's head, and never lower than an ordinary table. */
  tall?: boolean;
  /** Open row work stays mounted even after its keyboard focus moves into a portal. */
  retainKeys?: ReadonlySet<string>;
  /** Classes of a row, to say that it is archived or marked. */
  rowClassName?: (row: Row) => string | undefined;
  /** A click on a row outside its own controls: lists that pick rows take `Shift` and `Ctrl`/`⌘` clicks here. */
  onRowClick?: (row: Row, event: MouseEvent<HTMLTableRowElement>) => void;
  /**
   * The menu of a row: the same entries as the "⋯" at its end. They are made only for the row whose
   * menu is opened, so that a long table makes nothing for the rows nobody asked about.
   */
  rowMenu?: {
    label: (row: Row) => string;
    /** The acts of a row that have a key of their own, by the key (`F2`): pressed while something of the row has the keyboard, and not while it is being typed in. */
    keys?: (row: Row) => Readonly<Record<string, () => void>>;
  } & ({ entries: (row: Row) => readonly MenuEntry[]; content?: never } | { entries?: never; content: (row: Row) => ReactNode });
  className?: string;
}

/** How tall the main list of a page may grow: the window's height less what stands above and under a list on a
 * page, so that its end is in view without the page being scrolled; an ordinary table's 24rem at the least. Above it
 * stand the top bar, the pane's tabs, the page's head with a summary row, its tabs and the list's own filter row:
 * about 20rem on a wide window (22rem with room under the list), and about 27rem on a phone, where the head and the
 * filter take two rows each and a bar of 3.5rem stands under the page (31rem together). */
const TALL = 'max-h-[max(24rem,calc(100dvh-31rem))] md:max-h-[max(24rem,calc(100dvh-22rem))]';

/** The entries of one row, made as its menu opens. */
function RowEntries<Row>({ row, entries }: { row: Row; entries: (row: Row) => readonly MenuEntry[] }) {
  return <ContextEntries entries={entries(row)} />;
}

/** Row measurement is attached by React when the native row commits. */
function TableRowFrame<Row>({ row, rowClassName, rowMenu, onRowClick, index, measure, children }: Pick<TableProps<Row>, 'rowClassName' | 'rowMenu' | 'onRowClick'> & {
  row: Row;
  index?: number | undefined;
  measure?: ((element: HTMLTableRowElement | null) => void) | undefined;
  children: ReactNode;
}) {
  const content = <tr ref={measure} data-index={index} aria-rowindex={index === undefined ? undefined : index + 2}
    onClick={onRowClick === undefined ? undefined : (event) => { if (!onOwnControl(event.target)) onRowClick(row, event); }}
    onKeyDown={rowMenu?.keys === undefined ? undefined : (event) => {
      const target = event.target;
      if (target instanceof HTMLElement && (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName))) return;
      const act = rowMenu.keys?.(row)[event.key];
      if (act === undefined || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      event.preventDefault(); act();
    }}
    className={cx('group h-(--table-row-height) border-b border-border last:border-b-0 hover:bg-bg-subtle focus-within:bg-bg-subtle', rowClassName?.(row))}>
    {children}
  </tr>;
  return rowMenu === undefined ? content : <ContextMenu label={rowMenu.label(row)} content={rowMenu.content === undefined ? <RowEntries row={row} entries={rowMenu.entries} /> : rowMenu.content(row)}>{content}</ContextMenu>;
}

function TableHeadingFrame({ heading, index, measure, columns }: {
  heading: ReactNode;
  index?: number | undefined;
  measure?: ((element: HTMLTableRowElement | null) => void) | undefined;
  columns: number;
}) {
  return <tr ref={measure} data-index={index} aria-rowindex={index === undefined ? undefined : index + 2}
    className="border-b border-border bg-bg-subtle"><th scope="rowgroup" colSpan={columns} className="px-2 text-left font-normal">{heading}</th></tr>;
}

/** The width of the room an element lies in, kept as it changes. */
function useRoom(): [(element: HTMLDivElement | null) => void, number, HTMLDivElement | null] {
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(Number.POSITIVE_INFINITY);
  const attach = useCallback((next: HTMLDivElement | null) => {
    setElement(next);
    if (next !== null) setWidth(next.clientWidth);
  }, []);
  useLayoutEffect(() => {
    if (element === null) return;
    const watch = new ResizeObserver(() => setWidth(element.clientWidth));
    watch.observe(element);
    return () => watch.disconnect();
  }, [element]);
  return [attach, width, element];
}

export function Table<Row>({ label, columns, rows, sections, rowKey, rowClassName, rowMenu, onRowClick, className, boundedIdentity = false, virtual = false, tall = false, retainKeys }: TableProps<Row>) {
  const [ref, room, scroller] = useRoom();
  const [findPage, page] = usePageScroller();
  const attach = useCallback((element: HTMLDivElement | null) => { ref(element); findPage(element); }, [ref, findPage]);
  const shown = columns.filter((column) => column.from === undefined || room >= ROOM[column.from]);
  const shownIds = new Set(shown.map((column) => column.id));
  const growing = shown.find((column) => column.grow === true)
    ?? shown.find((column) => column.id === 'name' && column.grow !== false)
    ?? shown.find((column) => column.grow !== false);
  // Bounded resource identities reserve twelve character widths and use the remaining
  // room. Engineering tables keep their intrinsic widths and the native named scroller.
  const sizing = (column: Column<Row>) => {
    if (column !== growing) return 'w-px whitespace-nowrap';
    return boundedIdentity ? 'w-auto min-w-[12ch] whitespace-normal' : 'w-auto whitespace-normal';
  };
  const cells = (row: Row) => shown.map((column) => (
    <td
      key={column.id}
      data-table-column={column.id}
      data-table-grow={column === growing ? true : undefined}
      className={cx('px-3 py-1 align-top', sizing(column), column.align === 'end' && 'text-right', column.className)}
    >
      <div className={cx(cellFrame, column.align === 'end' && 'justify-end')}>
        <div className={cx('first-line:leading-(--control-sm)', boundedIdentity && column === growing ? 'w-0 min-w-full' : 'min-w-0')}>{column.cell(row, shownIds)}</div>
      </div>
    </td>
  ));
  type Item = { kind: 'row'; id: string; row: Row } | { kind: 'heading'; id: string; heading: ReactNode };
  const items: Item[] = sections === undefined ? rows.map((row) => ({kind:'row',id:rowKey(row),row}))
    : sections.flatMap((section): Item[] => [{kind:'heading',id:`heading:${section.id}`,heading:section.heading},
        ...section.rows.map((row): Item => ({kind:'row',id:`${section.id}:${rowKey(row)}`,row}))]);
  const draw = (item: Item, index?: number, measure?: (element: HTMLTableRowElement | null) => void) => item.kind === 'row'
    ? <TableRowFrame row={item.row} rowClassName={rowClassName} rowMenu={rowMenu} onRowClick={onRowClick} index={index} measure={measure}>{cells(item.row)}</TableRowFrame>
    : <TableHeadingFrame heading={item.heading} index={index} measure={measure} columns={shown.length} />;
  // A first server page can already overflow the viewport and carry expensive row controls.
  const windowed = virtual && items.length > 10;
  return (
    <TableRoom.Provider value={room}>
    <ScrollRegion ref={attach} kind="table" label={label} className={cx(tall ? TALL : 'max-h-96', 'overflow-y-auto', 'rounded-lg border border-border bg-surface', className)}>
      <table aria-label={label} aria-rowcount={windowed ? items.length + 1 : undefined} className="w-full table-auto border-collapse text-left text-base">
        <thead className="sticky top-0 z-(--layer-sticky) [&_th:first-child]:rounded-tl-lg [&_th:last-child]:rounded-tr-lg">
          <tr aria-rowindex={windowed ? 1 : undefined} className="border-b border-border bg-bg-subtle text-sm font-medium text-text-muted">
            {shown.map((column) => (
              <th
                key={column.id}
                scope="col"
                data-table-column={column.id}
                data-table-grow={column === growing ? true : undefined}
                className={cx('h-(--table-row-height) bg-bg-subtle px-3 font-medium', sizing(column), column.align === 'end' && 'text-right', column.className)}
              >
                <div className={cx(cellFrame, column.align === 'end' && 'justify-end')}><div className={cx(column.hideHeader === true && 'sr-only')}>{column.header}</div></div>
              </th>
            ))}
          </tr>
        </thead>
        {windowed ? <VirtualBody rows={items} retain={retainKeys === undefined ? undefined : (item) => item.kind === 'row' && retainKeys.has(rowKey(item.row))} rowKey={(item) => item.id} scroller={scroller} page={page} columns={shown.length} line={draw} />
          : <tbody>{items.map((item) => <Fragment key={item.id}>{draw(item)}</Fragment>)}</tbody>}
      </table>
    </ScrollRegion>
    </TableRoom.Provider>
  );
}

/** A virtual table retains native rows and measures them as their contents change. */
function VirtualBody<Row>({ rows, rowKey, scroller, page, columns, line, retain }: {
  rows: readonly Row[];
  rowKey: (row: Row) => string;
  retain?: ((row: Row) => boolean) | undefined;
  scroller: HTMLDivElement | null;
  /** The page's scroller when the table lies on a page: the rows are windowed against it. */
  page: HTMLElement | null;
  columns: number;
  line: (row: Row, index: number, measure: (element: HTMLTableRowElement | null) => void) => ReactNode;
}) {
  const [focused, setFocused] = useState<string | null>(null);
  const retained = useMemo(() => rows.flatMap((row, index) => retain?.(row) === true || rowKey(row) === focused ? [index] : []), [rows, rowKey, retain, focused]);
  const body = useRef<HTMLTableSectionElement>(null);
  const [margin, setMargin] = useState(0);
  // On a page the rows are windowed against the page's scroll; the page's room above the rows is the virtualizer's margin.
  useLayoutEffect(() => {
    const element = body.current;
    if (page === null || element === null) { setMargin(0); return; }
    const measure = () => setMargin(Math.round(element.getBoundingClientRect().top - page.getBoundingClientRect().top - page.clientTop + page.scrollTop));
    measure();
    const watch = new ResizeObserver(measure);
    for (let at: HTMLElement | null = element.parentElement; at !== null && at !== page; at = at.parentElement) watch.observe(at);
    watch.observe(page);
    return () => watch.disconnect();
  }, [page]);
  const scrollMargin = page === null ? 0 : margin;
  // The virtualizer owns the measured positions of the rows.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => page ?? scroller,
    scrollMargin,
    getItemKey: (index) => {
      const row = rows[index];
      return row === undefined ? index : rowKey(row);
    },
    // Two lines are a useful first estimate; each real row is measured when it appears.
    estimateSize: () => 72,
    overscan: 8,
    initialRect: { width: 0, height: 384 },
    // Scrolling must not unmount a row while a keyboard user is acting in it.
    rangeExtractor: (range) => {
      const visible = new Set(defaultRangeExtractor(range));
      for (const index of retained) visible.add(index);
      return [...visible].sort((one, other) => one - other);
    },
  });
  const items = virtualizer.getVirtualItems();
  const drawn: ReactNode[] = [];
  let end = 0;
  const gap = (height: number, key: string) => height > 0 && <tr key={key} aria-hidden="true"><td colSpan={columns} style={{ height, padding: 0, border: 0 }} /></tr>;
  for (const item of items) {
    const row = rows[item.index];
    if (row === undefined) continue;
    drawn.push(gap(item.start - scrollMargin - end, `before:${item.index}`));
    drawn.push(<Fragment key={item.key}>{line(row, item.index, virtualizer.measureElement)}</Fragment>);
    end = item.end - scrollMargin;
  }
  drawn.push(gap(virtualizer.getTotalSize() - end, 'after'));
  return <tbody ref={body} onFocusCapture={(event) => {
    const row = event.target instanceof Element ? event.target.closest<HTMLTableRowElement>('tr[data-index]') : null;
    const item = row === null ? undefined : rows[Number(row.dataset.index)];
    if (item !== undefined) setFocused(rowKey(item));
  }} onBlurCapture={(event) => {
    if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget)) setFocused(null);
  }}>
    {drawn}
  </tbody>;
}

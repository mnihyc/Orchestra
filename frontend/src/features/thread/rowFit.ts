/** One row of acts that never wrap: the acts that do not fit leave it, the last first, and the title keeps its room (a title that needs more than half the row wraps to a second line).
 *
 * The row marks what may leave with `data-fold="<id>"` (in the order they are to stay, first to last) and what
 * always stays with `data-fold-fixed`. What leaves is hidden, never moved, so that its width is still known when the
 * row grows again; the owner of the row offers each of them in its menu.
 */
import { type RefObject, useLayoutEffect, useRef, useState } from 'react';

/** How many of the items, counted from the first, fit in `room` with `gap` between them. */
export function fitCount(room: number, widths: readonly number[], gap: number): number {
  let used = 0;
  for (let at = 0; at < widths.length; at += 1) {
    const next = used + (at === 0 ? 0 : gap) + (widths[at] ?? 0);
    if (next > room) return at;
    used = next;
  }
  return widths.length;
}

const NOTHING: ReadonlySet<string> = new Set();

/** The mark beside a title that a click renames takes this much room, shown or not. */
const RENAME_MARK_PX = 28;

let measuring: CanvasRenderingContext2D | null | undefined;

/** The width the heading's words take on one line, whatever room it has now: a title that wraps cannot be measured by its box. */
function oneLineWidth(heading: HTMLElement): number {
  measuring ??= document.createElement('canvas').getContext('2d');
  if (measuring === null) return heading.scrollWidth;
  const style = getComputedStyle(heading);
  measuring.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  return Math.ceil(measuring.measureText(heading.textContent).width);
}

const pixels = (value: string): number => {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? parsed : 0;
};

/**
 * The ids that do not fit the row now. `ids` is the order the items stay in, so the last of them leaves first. The room
 * is the row's width less what always stays, less the least the title may be given (its own `min-width`).
 */
export function useRowFit(row: RefObject<HTMLElement | null>, ids: readonly string[]): ReadonlySet<string> {
  const [hidden, setHidden] = useState<ReadonlySet<string>>(NOTHING);
  // What each item measured the last time it was drawn: a hidden item is not drawn.
  const widths = useRef(new Map<string, number>());
  const lastFit = useRef<{ row: HTMLElement; key: string } | null>(null);
  const key = ids.join('|');
  useLayoutEffect(() => {
    const element = row.current;
    if (element === null) return;
    const order = key === '' ? [] : key.split('|');
    const selector = '[data-fold], [data-fold-fixed], [data-fold-title]';
    const folds = new Map<string, HTMLElement>();
    const fixedItems = new Set<HTMLElement>();
    let title: HTMLElement | null = null;
    const measure = () => {
      const available = element.clientWidth;
      // A renderer without layout (a test) keeps every item.
      if (available <= 0) return;
      lastFit.current = { row: element, key };
      const style = getComputedStyle(element);
      const gap = pixels(style.columnGap);
      for (const id of order) {
        const item = folds.get(id);
        if (item !== undefined && !item.hidden) {
          const width = item.getBoundingClientRect().width;
          if (width > 0) widths.current.set(id, width);
        }
      }
      let fixed = 0;
      for (const item of fixedItems) {
        fixed += item.getBoundingClientRect().width;
      }
      // The title keeps the room its name needs on one line, up to half of the row (so that two lines hold it), and never less than its own least width.
      const heading = title === null ? null : title.querySelector('h1');
      const natural = heading === null ? 0 : oneLineWidth(heading) + RENAME_MARK_PX;
      const least = title === null ? 0 : Math.max(pixels(getComputedStyle(title).minWidth), Math.min(natural, available / 2));
      // The row's own padding is outside what `clientWidth` offers to children.
      const room = available - pixels(style.paddingLeft) - pixels(style.paddingRight) - fixed - least - (fixedItems.size + 1) * gap;
      const fits = fitCount(room, order.map((id) => widths.current.get(id) ?? 0), gap);
      const next = new Set(order.slice(fits));
      const focused = document.activeElement instanceof Element ? document.activeElement.closest<HTMLElement>('[data-fold]') : null;
      if (focused !== null && element.contains(focused) && next.has(focused.dataset.fold ?? '')) element.querySelector<HTMLElement>('[data-thread-more]')?.focus();
      setHidden((held) => held.size === next.size && [...next].every((id) => held.has(id)) ? held : next);
    };
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    const observed = new Set<Element>();
    const observe = (retained = false) => {
      const current = new Set<Element>([element]);
      folds.clear(); fixedItems.clear(); title = null;
      for (const item of element.querySelectorAll<HTMLElement>(selector)) {
        current.add(item);
        if (item.dataset.fold !== undefined) folds.set(item.dataset.fold, item);
        if (item.hasAttribute('data-fold-fixed')) fixedItems.add(item);
        if (item.hasAttribute('data-fold-title')) title = item;
      }
      for (const item of observed) if (!current.has(item)) { observer?.unobserve(item); observed.delete(item); }
      for (const item of current) if (!observed.has(item)) { observer?.observe(item); observed.add(item); }
      if (!retained) measure();
    };
    // A newly attached ResizeObserver reports the current size before the browser paints.
    // Until that delivery the same retained row can use its last fit without forcing layout.
    observe(observer !== null && lastFit.current?.row === element && lastFit.current.key === key);
    const containsPart = (node: Node) => node instanceof Element && (node.matches(selector) || node.querySelector(selector) !== null);
    const inserted = typeof MutationObserver === 'undefined' ? null : new MutationObserver((changes) => {
      if (changes.some((change) => change.type === 'attributes' || [...change.addedNodes, ...change.removedNodes].some(containsPart))) observe();
      // ResizeObserver handles changes to existing controls. A title's text can grow inside the same box.
      else if (observer === null || changes.some((change) => title?.contains(change.target))) measure();
    });
    inserted?.observe(element, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['data-fold', 'data-fold-title', 'data-fold-fixed'] });
    return () => { inserted?.disconnect(); observer?.disconnect(); };
  }, [row, key]);
  return hidden;
}

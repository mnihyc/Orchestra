/** The scroll of a page, for what lies on it: a list or table on a page grows with the page and is moved by the page's own scroll,
 * so that a pane scrolls in one place. What stands in a box that is not a page (a card, a dialog body with its own bound) keeps its box. */
import { useCallback, useState } from 'react';

/** Marks the scrolling column of a page (see `Page`). */
export const PAGE_SCROLL_ATTRIBUTE = 'data-page-scroll';

/** The page's scroller when it is the nearest element that scrolls up and down round `element`, else null. */
export function pageScrollerOf(element: Element | null): HTMLElement | null {
  for (let at = element?.parentElement ?? null; at !== null; at = at.parentElement) {
    const overflow = getComputedStyle(at).overflowY;
    if (overflow === 'auto' || overflow === 'scroll' || overflow === 'hidden') return at.hasAttribute(PAGE_SCROLL_ATTRIBUTE) ? at : null;
  }
  return null;
}

/** A ref callback and the page scroller the element lies on (null until known, and where it lies in no page). */
export function usePageScroller(): [(element: HTMLElement | null) => void, HTMLElement | null] {
  const [page, setPage] = useState<HTMLElement | null>(null);
  const attach = useCallback((element: HTMLElement | null) => setPage(pageScrollerOf(element)), []);
  return [attach, page];
}

/** The workbench is one window tall and its panes scroll inside themselves: the page as a whole is not meant to scroll.
 *
 * Something transient (a floating layer measured before it is placed, a focus or a "scroll into view" on a row of a list in
 * a popover) can make the page a few pixels taller than the window, and the browser then scrolls the whole app by that much
 * (the top bar 3 px up) until the reader navigates. Where the page is taller than the window by less than a line of text it
 * is not scrollable on purpose, so the scroll the browser made is taken back. A page that really is taller is left alone.
 */
import { useEffect } from 'react';

/** Under one line of text (about 20 px): what is left over is a stray overflow, not content. */
export const STRAY_OVERFLOW_PX = 20;

export function putRootBack(root: Pick<HTMLElement, 'scrollTop' | 'scrollHeight' | 'clientHeight'>): boolean {
  if (root.scrollTop <= 0 || root.scrollHeight - root.clientHeight >= STRAY_OVERFLOW_PX) return false;
  root.scrollTop = 0;
  return true;
}

export function useRootStaysPut(): void {
  useEffect(() => {
    const back = () => { putRootBack(document.scrollingElement ?? document.documentElement); };
    document.addEventListener('scroll', back, { passive: true });
    return () => document.removeEventListener('scroll', back);
  }, []);
}

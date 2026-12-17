/** A code or table scroller is a named keyboard destination with the shared visible focus ring. */
import { type ReactNode, type Ref, useCallback, useLayoutEffect, useState } from 'react';
import { ScrollArea as Primitive } from 'radix-ui';
import { cx } from '@/ui/cx';
import { usePageScroller } from '@/ui/pageScroll';
import './scroll-region.css';

/** The classes that bound a region's height and give it its own vertical scroll (`max-h-96`, `md:max-h-[…]`, `overflow-y-auto`). */
const VERTICAL_BOUND = /^(?:[a-z-]+:)*(?:max-h-|overflow-y-)/u;

/** Whether a region that lies on a page is wider than its room. Until it is, it is no scroller at all, so that a sticky head
 * inside it follows the page's scroll (a box that scrolls sideways is the nearest scroller); a wide one keeps its own sideways scroll. */
function useWide(element: HTMLElement | null, onPage: boolean): boolean {
  const [wide, setWide] = useState(false);
  useLayoutEffect(() => {
    if (element === null || !onPage) return;
    const measure = () => setWide(element.scrollWidth > element.clientWidth + 1);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(element);
    if (element.firstElementChild !== null) watch.observe(element.firstElementChild);
    return () => watch.disconnect();
  }, [element, onPage]);
  return onPage && wide;
}

/** A region on a page grows with the page and is moved by the page's own scroll: a pane scrolls in one place. Elsewhere (a card,
 * a dialog body with its own bound) it keeps the box its classes give it. */
export function ScrollRegion({ label, kind, children, className, ref, visibleScrollbars = false }: {
  label: string;
  kind: 'code' | 'table';
  children: ReactNode;
  className?: string;
  ref?: Ref<HTMLDivElement>;
  /** Tables with optional wide columns keep a persistent scrollbar whenever they overflow. */
  visibleScrollbars?: boolean;
}) {
  const [findPage, page] = usePageScroller();
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const wide = useWide(element, page !== null);
  const attach = useCallback((next: HTMLDivElement | null) => {
    setElement(next); findPage(next);
    if (typeof ref === 'function') ref(next); else if (ref !== undefined && ref !== null) ref.current = next;
  }, [ref, findPage]);
  const onPage = page !== null && !visibleScrollbars;
  const classes = onPage ? className?.split(/\s+/u).filter((name) => !VERTICAL_BOUND.test(name)).join(' ') : className;
  if (visibleScrollbars) return <Primitive.Root type="auto" className={cx('scroll-region-custom relative min-h-0 min-w-0 max-w-full', className)}>
    <Primitive.Viewport ref={ref} role="region" aria-label={label} tabIndex={0} data-scroll-allow={kind} className="scroll-region-viewport focus-inset size-full rounded-[inherit]">{children}</Primitive.Viewport>
    {/* Let the thumb fill the track's height while Radix keeps its measured horizontal width. */}
    <Primitive.Scrollbar orientation="horizontal" data-visible-scrollbar="horizontal" className="flex h-3 touch-none flex-col bg-bg-subtle p-0.5 select-none">
      <Primitive.Thumb className="relative flex-1 rounded-full bg-border-strong" />
    </Primitive.Scrollbar>
    <Primitive.Scrollbar orientation="vertical" data-visible-scrollbar="vertical" className="flex w-3 touch-none bg-bg-subtle p-0.5 select-none">
      <Primitive.Thumb className="relative flex-1 rounded-full bg-border-strong" />
    </Primitive.Scrollbar>
    <Primitive.Corner className="bg-bg-subtle" />
  </Primitive.Root>;
  return <div ref={attach} role="region" aria-label={label} tabIndex={0} data-scroll-allow={kind}
    className={cx('focus-inset min-w-0 max-w-full', (!onPage || wide) && 'overflow-x-auto', classes)}>{children}</div>;
}

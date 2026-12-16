/** Shared VirtualList component (collections); primitives are wrapped here.
 *
 * A long list drawn by the rows that are in view, whose rows differ in height and change it: a
 * conversation of thousands of items scrolls as smoothly as one of ten. It begins at the end, can
 * keep following the end while its reader is at the end, leaves the reader where they are when they
 * are not, keeps the row they were looking at in place when older rows are added above it, and tells
 * its owner when the reader comes near the start or leaves the end. The following of the end is the
 * virtualizer's own. Keeping the reader's row in place when rows above it turn out taller or shorter
 * than estimated is the browser's (scroll anchoring), wherever it has it: the rows stand in the normal
 * flow between two spacers, a row above that grows moves the ones below, and the browser moves the
 * scroll with them without ending a scroll that is under way (a Home key's or a wheel's own glide). A
 * place written by the page ends such a scroll where it stands, which took a reader going up through a
 * long conversation back down; that way is kept only for a browser without anchoring. What neither can
 * do is reach the end of rows it has not measured: it goes by what it estimates, and rows that are taller than
 * that grow the list under the reader after they have arrived. So a jump to the end holds on to the end
 * for as long as the rows keep being measured (the list says it is busy while it does), and lets go at
 * the first thing the reader does. And it is not led astray by a window that is taller than all the
 * rows: there is nothing to scroll then, and every row is drawn.
 */
import { elementScroll, observeElementOffset, useVirtualizer, type VirtualItem, type Virtualizer } from '@tanstack/react-virtual';
import { memo, type ReactNode, type Ref, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from 'react';

export interface VirtualListHandle {
  /** Brings the end into view. */
  scrollToEnd: () => void;
  /** Brings the row with this key into view; whether there is one. */
  scrollToKey: (key: string, align?: 'start' | 'center' | 'end') => boolean;
  /** Whether the reader is at the end, within the slack. */
  isAtEnd: () => boolean;
  /** The element that scrolls. */
  element: () => HTMLDivElement | null;
}

/** A row identity and its offset survive inserting older rows or reopening the view. */
export interface VirtualListPosition { key: string | null; offset: number; atEnd: boolean }

export interface VirtualListProps {
  /** A view can own the viewport shared by its controls and this virtual content. */
  viewport?: HTMLDivElement | null;
  count: number;
  /** A key for the row, which is the same for the same row whatever its place. */
  keyOf: (index: number) => string;
  /** What a row is taken to measure until it has been drawn. */
  estimate: (index: number) => number;
  render: (index: number) => ReactNode;
  /** What the list is, for a screen reader. */
  label: string;
  /** Keep the end in view while the reader is at it. */
  follow?: boolean;
  /** Begin at the end (the default); false where something else will bring a row into view at once. */
  startAtEnd?: boolean;
  /** How far from the end still counts as at the end, in pixels. */
  endSlackPx?: number;
  /** How near the start the reader has to come to be handed older rows, in pixels. */
  nearStartPx?: number;
  /** Oldest loaded sequence while another page may be requested. */
  olderCursor?: number | undefined;
  onNearStart?: () => void;
  onAtEnd?: (atEnd: boolean) => void;
  /** The rows that are in view now: the first and the last. */
  onRange?: (first: number, last: number) => void;
  initialPosition?: VirtualListPosition | null;
  /** `own`: the list itself moved (a follow or a jump), not the reader's hand. */
  onPosition?: (position: VirtualListPosition, own: boolean) => void;
  /** How many rows beyond the view are drawn on each side. */
  overscan?: number;
  className?: string;
  ref?: Ref<VirtualListHandle>;
}

/** A reader this close to the end is at the end: a few lines of leeway, so that a trackpad's drift does not let go. */
export const END_SLACK_PX = 80;
/** Handed older rows from this near the start: about a screen. */
const NEAR_START_PX = 600;
const OVERSCAN_ROWS = 8;
/**
 * A jump to the end is held until the list has not moved for this many frames, and for at most this many frames: frames and not
 * seconds, for a machine that is slower measures the same rows in the same number of frames and more seconds (a hold of four
 * seconds let go of a list that a machine three times as slow was still measuring). The seconds are the limit of a page whose
 * frames hardly come, which would otherwise be held for ever; four seconds of the frames of a machine that is not slow is 240.
 */
const SETTLED_AFTER_FRAMES = 8;
const SETTLE_AT_MOST_FRAMES = 240;
const SETTLE_AT_MOST_MS = 30_000;
/** What the reader does, with their own hand or by moving the focus, and so what ends the hold on the end. */
const LET_GO_BY = ['wheel', 'touchstart', 'keydown', 'pointerdown', 'focusin'] as const;
/** The reader's own movement counts as come to rest when no scroll has been reported for this long (the span the virtualizer
 *  waits) AND for this many painted frames: a glide reports one every frame, and the browser's own notice of its end
 *  (`scrollend`) is not everywhere. Frames, not time alone: a page that stood still for half a second has reported nothing,
 *  and a clock that ran out meanwhile would end the yielding before the scroll it yields to was ever seen (the browser hands
 *  the scroll events of a frame over before that frame's callbacks). */
const YIELD_REST_MS = 150;
const YIELD_REST_FRAMES = 3;
/** The keys that take a reader up, away from the end. */
const UPWARD_KEYS: ReadonlySet<string> = new Set(['Home', 'PageUp', 'ArrowUp']);

/** Whether the browser keeps what the reader looks at in place by itself when the rows above it change height. */
export const NATIVE_ANCHORING = typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('overflow-anchor', 'auto');

/**
 * Whether a row that was measured, and so changed how tall the list is, is made good by writing a new place to the element.
 * Asked only where the browser does not anchor by itself (`NATIVE_ANCHORING`).
 *
 * The library's own rule: a row measured for the first time that starts above the fold, and a row measured again that lies wholly
 * above it unless the reader is moving backward. Added here: the reader's own movement reaches the virtualizer by scroll events,
 * and they are late when frames are (a Home key's smooth scroll is reported at a place it has already left). Until the event that
 * says where the element is has come, the fold is a place the reader has left, and making rows good against it writes that place
 * plus their growth to the element, which takes a reader who is at the top back down. So while the element and the belief are in
 * different places the measurement waits: the scroll event that agrees with the element comes, and what is measured after it counts.
 */
export function compensatesMeasurement(
  row: { start: number; end: number; first: boolean },
  belief: { offset: number; adjustments: number; backward: boolean },
  elementTop: number | null,
): boolean {
  if (elementTop !== null && Math.abs(elementTop - belief.offset) > 1) return false;
  const fold = belief.offset + belief.adjustments;
  return row.first ? row.start < fold : row.end <= fold && !belief.backward;
}

/**
 * Whether a write the virtualizer means to make is left to the browser, which keeps the row the reader looks at where it is when rows
 * above it change height (scroll anchoring). Two readers are kept by it: one whose hand is moving the list now, and one who has moved
 * away from the end by hand and rests in the history. For the second the virtualizer's own correction is a second one: it believes
 * the list still follows its end (it was there when the rows were drawn) and adds the growth of the whole list to a place the browser
 * has already moved, which takes the reader back to the end (measured 2026-12-05 after a reload: a wheel's 200 px up undone when the
 * older rows came in). A place that somebody asked for, and a reader at the very top, which the browser does not anchor, are not left.
 */
export function browserKeepsRow(write: { follow: boolean; yielding: boolean; atEnd: boolean; asked: boolean; anchoring: boolean; top: number; adjustments: number }): boolean {
  if (!write.follow || write.asked || !write.anchoring || write.top <= 0.5) return false;
  return write.yielding || (!write.atEnd && write.adjustments !== 0);
}

const RowBody = memo(function RowBody({ render, index }: Pick<VirtualListProps, 'render'> & { index: number }) {
  return render(index);
});

export function VirtualList({
  viewport,
  count,
  keyOf,
  estimate,
  render,
  label,
  follow = true,
  startAtEnd = true,
  endSlackPx = END_SLACK_PX,
  nearStartPx = NEAR_START_PX,
  olderCursor,
  onNearStart,
  onAtEnd,
  onRange,
  initialPosition,
  onPosition,
  overscan = OVERSCAN_ROWS,
  className,
  ref,
}: VirtualListProps) {
  const content = useRef<HTMLDivElement>(null);
  const scroller = useMemo(() => viewport === undefined ? content : { current: viewport }, [viewport]);
  const [margin, setMargin] = useState(0);
  const scrollMargin = viewport === undefined ? 0 : margin;
  // A shared viewport includes the controls before this list. Their measured offset belongs
  // to the virtualizer, while the row transforms remain relative to the list's own content.
  useLayoutEffect(() => {
    if (viewport === undefined || viewport === null || content.current === null) return;
    const measure = () => {
      const element = content.current;
      if (element !== null) setMargin(element.getBoundingClientRect().top - viewport.getBoundingClientRect().top
        - viewport.clientTop + viewport.scrollTop);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(viewport);
    for (let at: HTMLElement | null = content.current; at !== null && at !== viewport; at = at.parentElement) {
      observer.observe(at);
      for (let before = at.previousElementSibling; before !== null; before = before.previousElementSibling) observer.observe(before);
    }
    return () => observer.disconnect();
  }, [viewport]);
  const atEnd = useRef(true);
  const positioned = useRef(false);
  /** The element that holds the rows: where it ends on the page is where the list ends, measured or not. */
  const rowsList = useRef<HTMLOListElement>(null);
  /** The last place this list wrote, its virtualizer's writes included: a scroll event that reports it is the list's own. */
  const wrote = useRef<number | null>(null);
  /** Says the owner where the list rests; the virtualizer asks for it when a scroll has come to rest and the rows it passed are measured. */
  const reportRest = useRef<() => void>(() => undefined);
  const put = useCallback((element: HTMLDivElement, top: number) => {
    element.scrollTop = top;
    // What the element took, which is not always what it was given (no further than its end).
    wrote.current = element.scrollTop;
  }, []);
  /**
   * Where the rows end in the scroller, as the page has laid them out. The rows stand in the flow, so this is true at
   * once, while the virtualizer's own total lags by a frame or more (it learns a row's height after the page has drawn
   * it): text that streams in is on the page before it is in the total. Without a layout (a test without a browser)
   * there is nothing laid out to ask, and the total stands in.
   */
  const laidTail = useCallback((element: HTMLDivElement): number | null => {
    const list = rowsList.current;
    if (viewport === undefined || list === null || list.getClientRects().length === 0) return null;
    return list.getBoundingClientRect().bottom - element.getBoundingClientRect().top - element.clientTop + element.scrollTop;
  }, [viewport]);
  const lastRange = useRef('');
  /** What holds the end in view while the rows are measured, and how to let go of it. */
  const holding = useRef<(() => void) | null>(null);
  /** How many of this list's own requests to the virtualizer are being carried out: a row somebody asked for is gone to. */
  const asking = useRef(0);
  /** Whether the list has looked, once, where it was put when it was drawn (see the effect that follows the end). */
  const looked = useRef(false);
  /**
   * The reader has begun to move the list up with their own hand or key (a wheel, Home, a finger, the scroll bar). Until that
   * movement has come to rest nothing here writes the scroll place and the list does not count as at its end: within the slack
   * of the end it would otherwise still be followed, and the write that keeps the end would end the browser's glide at its first
   * step and leave the reader where they began.
   */
  const [yielding, setYielding] = useState(false);
  const yieldingNow = useRef(false);

  const endOffset = useCallback((element: HTMLDivElement, totalSize: number) => {
    const maximum = Math.max(0, element.scrollHeight - element.clientHeight);
    if (viewport === undefined) return maximum;
    const tail = Math.min(element.scrollHeight, laidTail(element) ?? scrollMargin + totalSize);
    // Keep the conversation's existing CSS minimum visible when controls exceed the view.
    // Remaining controls stay reachable by scrolling the same owner.
    const minimum = content.current === null ? 0 : Number.parseFloat(getComputedStyle(content.current).minHeight) || 0;
    const footer = Math.max(0, element.scrollHeight - tail);
    return Math.max(0, Math.min(maximum, tail + Math.min(footer, Math.max(0, element.clientHeight - minimum)) - element.clientHeight));
  }, [viewport, scrollMargin, laidTail]);

  // Older rows put above a reader who stands at the very top. The browser does not anchor at scrollTop 0, and the virtualizer's
  // own place for it goes by estimated heights: the view was thrown to the top, or past the row the reader was looking at. So the
  // row at the reader's eye is remembered, and when rows come in above it from there it is put back where it stood, frame by
  // frame until the measuring is done, unless the reader's hand takes the view first.
  // (Several rows are remembered: a folded row is keyed by its first step and changes its key when older steps join it.)
  const eye = useRef<{ rows: { key: string; top: number }[]; atTop: boolean } | null>(null);
  const firstKey = count > 0 ? keyOf(0) : null;
  const heldFirstKey = useRef<string | null>(firstKey);
  const rememberEye = useCallback((element: HTMLElement) => {
    const list = rowsList.current;
    if (list === null || list.getClientRects().length === 0) return;
    const box = element.getBoundingClientRect();
    const seen: { key: string; top: number }[] = [];
    for (const row of list.querySelectorAll<HTMLElement>(':scope > li[data-index]')) {
      const at = row.getBoundingClientRect();
      if (at.bottom <= box.top + 1) continue;
      if (at.top >= box.bottom) break;
      seen.push({ key: keyOf(Number(row.dataset.index)), top: at.top - box.top });
    }
    if (seen.length > 0) eye.current = { rows: seen, atTop: element.scrollTop <= 1 };
  }, [keyOf]);
  useLayoutEffect(() => {
    const before = heldFirstKey.current;
    heldFirstKey.current = firstKey;
    const element = scroller.current;
    const remembered = eye.current;
    if (element === null || before === null || firstKey === null || before === firstKey || remembered === null || !remembered.atTop || atEnd.current) return;
    let frame = 0;
    let frames = 0;
    let steady = 0;
    const stop = () => {
      cancelAnimationFrame(frame);
      for (const kind of LET_GO_BY) element.removeEventListener(kind, stop);
    };
    for (const kind of LET_GO_BY) element.addEventListener(kind, stop, { passive: true });
    const settle = () => {
      const list = rowsList.current;
      const drawn = list === null ? [] : [...list.querySelectorAll<HTMLElement>(':scope > li[data-index]')].map((item) => ({ item, key: keyOf(Number(item.dataset.index)) }));
      const known = remembered.rows.find((one) => drawn.some((row) => row.key === one.key));
      const row = known === undefined ? undefined : drawn.find((one) => one.key === known.key)?.item;
      if (row !== undefined && known !== undefined) {
        const mistake = row.getBoundingClientRect().top - element.getBoundingClientRect().top - known.top;
        if (Math.abs(mistake) > 1) { put(element, element.scrollTop + mistake); steady = 0; } else steady += 1;
      }
      frames += 1;
      if (steady < 3 && frames < 40) frame = requestAnimationFrame(settle); else stop();
    };
    settle();
    return stop;
  }, [firstKey, keyOf, put, scroller]);
  // What the reader looks at is remembered after every drawing of the rows and at every scroll.
  useLayoutEffect(() => {
    const element = scroller.current;
    if (element !== null && heldFirstKey.current === firstKey) rememberEye(element);
  });

  // The virtualizer hands out functions that change with the list; this component uses them only here.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count,
    getScrollElement: () => scroller.current,
    observeElementOffset: (instance, report) => {
      // A native scroll event comes after layout. Give the virtualizer the same initial
      // destination as the shared viewport before it chooses its first rows to mount.
      if (viewport && count > 0 && follow && startAtEnd && !positioned.current && initialPosition?.atEnd !== false) {
        report(endOffset(viewport, instance.getTotalSize()), false);
      }
      return observeElementOffset(instance, report);
    },
    scrollMargin,
    estimateSize: estimate,
    getItemKey: keyOf,
    onChange: (_instance, scrolling) => { if (!scrolling) reportRest.current(); },
    overscan,
    // Rows come in above (older ones) and below (newer ones) and change height while they are drawn:
    // the reader keeps what they look at, and a reader who is at the end stays there.
    anchorTo: 'end',
    followOnAppend: follow,
    // No distance is "at the end" while the reader is moving away from it (see `yielding`).
    scrollEndThreshold: yielding ? -1 : endSlackPx,
    // The virtualizer writes places it works out from the heights it has measured, and repeats ones it could not reach
    // earlier. The rows stand in the flow and may already be taller than it knows: such a place is an old one. Measured
    // 2026-12-03: a "Steps" row came in above an answer that was still being written, the virtualizer wrote a place 144 px
    // above the end, and the reader was left there. So: while the list follows its end, whatever the virtualizer means to
    // write, the list goes to the end the page has; while the reader moves, their hand is on it and nothing is written;
    // otherwise (a reader at rest in the history, a row asked for) the virtualizer's place stands.
    scrollToFn: (offset, options, instance) => {
      const element = scroller.current;
      if (element === null) return;
      // (Where the browser keeps the reader's row itself. At the very top it does not: rows that come in above a reader who
      // stands there are made good by the virtualizer's place, and no glide is under way there to be ended.)
      if (browserKeepsRow({ follow, yielding: yieldingNow.current, atEnd: atEnd.current, asked: asking.current > 0, anchoring: NATIVE_ANCHORING,
        top: element.scrollTop, adjustments: options.adjustments ?? 0 })) return;
      // (Once the list has looked where it was put: before that it is at no end yet, and a list that begins at its start
      // or at a row is not to be sent to its end by the virtualizer's first word.)
      // A place that is where the list already stands moves nothing and is left to the virtualizer, which tells itself so.
      if (follow && looked.current && atEnd.current && !yieldingNow.current && asking.current === 0 && holding.current === null
        && Math.abs(offset + (options.adjustments ?? 0) - element.scrollTop) > 1) {
        // Still the virtualizer's write, by its own hand: only where it goes is put right.
        elementScroll(endOffset(element, instance.getTotalSize()), { behavior: options.behavior }, instance);
        if (options.behavior !== 'smooth') wrote.current = element.scrollTop;
        return;
      }
      elementScroll(offset, options, instance);
      if (options.behavior !== 'smooth') wrote.current = element.scrollTop;
    },
  });
  const total = virtualizer.getTotalSize();
  // See `compensatesMeasurement`: a measurement waits while the element and the virtualizer's belief are in different places.
  virtualizer.shouldAdjustScrollPositionOnItemSizeChange = (item: VirtualItem, _delta: number, instance: Virtualizer<HTMLDivElement, Element>): boolean =>
    // The browser has already moved the scroll with the rows; a second correction would move the reader twice.
    !NATIVE_ANCHORING && compensatesMeasurement(
      { start: item.start, end: item.end, first: !instance.itemSizeCache.has(item.key) },
      { offset: instance.scrollOffset ?? 0, adjustments: instance.scrollAdjustments, backward: instance.scrollDirection === 'backward' },
      scroller.current?.scrollTop ?? null,
    );

  const leaveEnd = useCallback(() => {
    if (!atEnd.current) return;
    atEnd.current = false;
    onAtEnd?.(false);
  }, [onAtEnd]);

  /**
   * Goes to the end, and stays there while the rows that come into view are measured and change how far the end is.
   * Done here and not by the virtualizer's own scroll to an index, which keeps its target for seconds and takes the
   * list back to it whenever a row it measures moves it, against whatever else has scrolled the list in the meantime.
   */
  const toEnd = useCallback(() => {
    const element = scroller.current;
    holding.current?.();
    if (element === null) return;
    let frame = 0;
    let quiet = 0;
    let frames = 0;
    const began = performance.now();
    const release = () => {
      cancelAnimationFrame(frame);
      for (const kind of LET_GO_BY) element.removeEventListener(kind, release);
      element.removeAttribute('aria-busy');
      if (holding.current === release) holding.current = null;
    };
    holding.current = release;
    // The reader's own hand ends it: nothing here fights a person who scrolls, or a focus that is moved into the list.
    for (const kind of LET_GO_BY) element.addEventListener(kind, release, { once: true, passive: true });
    element.setAttribute('aria-busy', 'true');
    const step = () => {
      const target = endOffset(element, virtualizer.getTotalSize());
      if (Math.abs(target - element.scrollTop) > 1) {
        put(element, target);
        quiet = 0;
      } else quiet += 1;
      frames += 1;
      if (quiet < SETTLED_AFTER_FRAMES && frames < SETTLE_AT_MOST_FRAMES && performance.now() - began < SETTLE_AT_MOST_MS) frame = requestAnimationFrame(step);
      else release();
    };
    // The first step is now: the rows that stand at the end are drawn from this position.
    put(element, endOffset(element, virtualizer.getTotalSize()));
    frame = requestAnimationFrame(step);
  }, [scroller, endOffset, virtualizer, put]);

  useImperativeHandle(
    ref,
    () => ({
      scrollToEnd: toEnd,
      scrollToKey: (key, align = 'center') => {
        if (scroller.current === null) return false;
        for (let index = 0; index < count; index += 1) {
          if (keyOf(index) === key) {
            // Somebody asked for this row: what holds the end gives way.
            holding.current?.();
            positioned.current = true;
            // The reader is taken to this row: the end is no longer followed until they are seen to be at it again.
            leaveEnd();
            asking.current += 1;
            try {
              if (viewport !== undefined && align === 'end' && index === count - 1) {
                virtualizer.scrollToOffset(Math.max(0, scrollMargin + virtualizer.getTotalSize() - scroller.current.clientHeight));
              } else virtualizer.scrollToIndex(index, { align });
            } finally { asking.current -= 1; }
            return true;
          }
        }
        return false;
      },
      isAtEnd: () => atEnd.current,
      element: () => scroller.current,
    }),
    // The handle reads the latest rows through the closures below.
    [count, keyOf, virtualizer, toEnd, scroller, viewport, scrollMargin, leaveEnd],
  );

  const restorePosition = useCallback((index: number, offset: number) => {
    const element = scroller.current;
    if (element === null) return;
    holding.current?.();
    const initial = virtualizer.getOffsetForIndex(index, 'start');
    if (initial === undefined) return;
    positioned.current = true;
    leaveEnd();
    asking.current += 1;
    try { virtualizer.scrollToOffset(initial[0] + offset); } finally { asking.current -= 1; }
    let frame = 0, frames = 0, quiet = 0;
    const began = performance.now();
    const release = () => {
      cancelAnimationFrame(frame);
      for (const kind of LET_GO_BY) element.removeEventListener(kind, release);
      element.removeAttribute('aria-busy');
      if (holding.current === release) holding.current = null;
    };
    holding.current = release;
    for (const kind of LET_GO_BY) element.addEventListener(kind, release, { once: true, passive: true });
    element.setAttribute('aria-busy', 'true');
    const step = () => {
      const row = element.querySelector<HTMLElement>(`[data-index="${index}"]`);
      if (row !== null) {
        const delta = row.getBoundingClientRect().top - element.getBoundingClientRect().top - element.clientTop + offset;
        const previous = element.scrollTop;
        put(element, previous + delta);
        quiet = Math.abs(element.scrollTop - previous) < 1 ? quiet + 1 : 0;
      }
      frames += 1;
      if (quiet < SETTLED_AFTER_FRAMES && frames < SETTLE_AT_MOST_FRAMES && performance.now() - began < SETTLE_AT_MOST_MS) frame = requestAnimationFrame(step);
      else release();
    };
    frame = requestAnimationFrame(step);
  }, [virtualizer, scroller, leaveEnd, put]);

  // The first rows: begin at the end, which is where a conversation is read from. The virtualizer puts
  // its own idea of the offset back when its effects run again (a development build runs them twice),
  // so the beginning is done again whenever the effects start anew.
  useLayoutEffect(() => {
    if (count === 0) {
      positioned.current = false;
      return;
    }
    if (scroller.current === null) return;
    if (!positioned.current && initialPosition !== undefined && initialPosition !== null && !initialPosition.atEnd && initialPosition.key !== null) {
      for (let index = 0; index < count; index += 1) if (keyOf(index) === initialPosition.key) {
        restorePosition(index, initialPosition.offset);
        break;
      }
    }
    if (follow && startAtEnd && !positioned.current) {
      positioned.current = true;
      toEnd();
    }
  });
  useLayoutEffect(
    () => () => {
      positioned.current = false;
      holding.current?.();
    },
    [],
  );

  // The virtualizer carries the position it believes the list to be at forward by the rows it measures, on the belief that the
  // element follows. A list shorter than its window cannot follow (there is nothing to scroll), and one that is taller by a
  // little follows no further than that; no scroll comes to say so, and the belief stays beyond the end: the rows drawn are
  // those of a place the list was never at, the last ones, and the rest of the window stays blank. The element's own scroll is
  // how the virtualizer learns where the list is, so it is given one when the two disagree and the belief is further than
  // the list is long. (Not when the belief is merely ahead: a position that waits for the list to grow is the virtualizer's own.)
  // Not inside the commit: the virtualizer draws again at once on a scroll, and React does not flush from inside a commit.
  const resync = useCallback(() => {
    const element = scroller.current;
    const believed = virtualizer.scrollOffset;
    if (element === null || believed === null) return false;
    const furthest = viewport === undefined ? Math.max(0, virtualizer.getTotalSize() - (virtualizer.scrollRect?.height ?? 0))
      : Math.max(0, element.scrollHeight - element.clientHeight);
    return believed > furthest + 1 && believed > element.scrollTop + 1;
  }, [virtualizer, scroller, viewport]);
  /**
   * The page can move a view to another place of itself (a phone's layout holds it elsewhere than a desk's): its element leaves
   * the document for a moment and comes back with its scroll at the top, which no scroll event says, while the list still
   * believes it is where it was. The reader is put back there: at the end where they followed it, else on the row they read.
   * A reader who goes to the top is heard (the scroll tells the list so) and stays there; a list with nothing to scroll is
   * left to the resync below.
   */
  const restoreMoved = useCallback((): boolean => {
    const element = scroller.current;
    const believed = virtualizer.scrollOffset;
    // A reader who is moving the list is where they went, however late the list hears of it: nobody moved the view.
    if (yieldingNow.current) return false;
    if (element === null || believed === null || believed <= 1 || element.scrollTop > 1 || element.clientHeight === 0
      || element.scrollHeight <= element.clientHeight + 1) return false;
    if (follow && atEnd.current) {
      toEnd();
      return true;
    }
    const first = virtualizer.getVirtualItems().find((row) => row.end > believed);
    if (first === undefined) return false;
    restorePosition(first.index, Math.max(0, believed - first.start));
    return true;
  }, [scroller, virtualizer, follow, toEnd, restorePosition]);
  const resyncing = useRef(false);
  useLayoutEffect(() => {
    if (resyncing.current || !resync()) return;
    resyncing.current = true;
    queueMicrotask(() => {
      resyncing.current = false;
      if (resync() && !restoreMoved()) scroller.current?.dispatchEvent(new Event('scroll'));
    });
  });
  // A move comes back in another size: the list asks then whether its scroll was taken back to the top.
  useEffect(() => {
    const element = scroller.current;
    if (element === null || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => { restoreMoved(); });
    observer.observe(element);
    return () => observer.disconnect();
  }, [scroller, restoreMoved]);

  const catching = useRef(0);
  /**
   * Whether the reader is at the end, within the slack; says so to the owner when it changes. `by` is who moved the list
   * to where it is now: the reader, or the page itself (its rows grew, or the list or its virtualizer wrote a place). What
   * the page itself did never ends the following: text that streams in can put a hundred pixels under a reader between
   * two frames, and a scroll event that only reports the list's own last write would then find them "away from the end"
   * and stop following for good. Only the reader leaves the end; the list goes to it again at the next frame.
   */
  const checkEnd = useCallback((element: HTMLDivElement, by: 'reader' | 'page' = 'reader') => {
    const tail = viewport === undefined ? element.scrollHeight : Math.min(element.scrollHeight, laidTail(element) ?? scrollMargin + virtualizer.getTotalSize());
    const near = tail - element.scrollTop - element.clientHeight <= endSlackPx
      && (viewport === undefined || tail > element.scrollTop);
    if (near === atEnd.current) return near;
    if (!near && by === 'page' && follow) {
      cancelAnimationFrame(catching.current);
      catching.current = requestAnimationFrame(() => {
        if (atEnd.current && !yieldingNow.current && holding.current === null) put(element, endOffset(element, virtualizer.getTotalSize()));
      });
      return true;
    }
    atEnd.current = near;
    onAtEnd?.(near);
    return near;
  }, [endSlackPx, onAtEnd, viewport, scrollMargin, virtualizer, laidTail, follow, put, endOffset]);
  useEffect(() => () => cancelAnimationFrame(catching.current), []);

  // The list itself gets smaller or larger (the composer under it grows, a banner comes): a reader who
  // was at the end stays at it.
  useEffect(() => {
    const element = scroller.current;
    if (element === null) return;
    // A link to the first row may already be in position and never emit a scroll event: the first look takes the place
    // as it is. When this runs again (the owner's callbacks changed) nobody has moved anything.
    checkEnd(element, looked.current ? 'page' : 'reader');
    looked.current = true;
    if (!follow || typeof ResizeObserver === 'undefined') return;
    let height = element.clientHeight, extent = element.scrollHeight;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      if (element.clientHeight === height && (viewport === undefined || element.scrollHeight === extent)) return;
      height = element.clientHeight; extent = element.scrollHeight;
      // Not inside the observer's own turn: a scroll made there is reported as a loop it did not finish.
      // And asked again when the frame comes, for the reader may have gone elsewhere by then. The rows are measured
      // by now: this is one step to the end, not a hold on it.
      frame = requestAnimationFrame(() => {
        if (atEnd.current && !yieldingNow.current) put(element, endOffset(element, virtualizer.getTotalSize()));
      });
    });
    observer.observe(element);
    if (viewport !== undefined) for (const child of element.children) observer.observe(child);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  }, [checkEnd, follow, scroller, viewport, endOffset, virtualizer, put]);

  // The reader's own upward movement: yield to it at once, and until it has come to rest (see `yielding`).
  useEffect(() => {
    const element = scroller.current;
    if (element === null || !follow) return;
    let frame = 0, quiet = 0, since = 0;
    // Home asks for the very top. The browser's own anchoring moves the goal of that glide with every row above that turns out
    // taller than estimated while the glide passes it (measured 2026-12-03: nothing was written by the page and the glide ended
    // 24 px short of the top, three times in eight). For this one movement the browser is told not to anchor: the rows shift as
    // they are measured, which nobody sees in a glide to the top, and the glide ends where it was sent.
    let anchorBefore: string | null = null;
    const anchorAgain = () => {
      if (anchorBefore === null) return;
      element.style.overflowAnchor = anchorBefore; anchorBefore = null;
    };
    const settle = () => {
      cancelAnimationFrame(frame); frame = 0;
      anchorAgain();
      if (!yieldingNow.current) return;
      yieldingNow.current = false; setYielding(false);
      // Where the movement ended is where the reader is: at the end again, or away from it.
      checkEnd(element);
    };
    const tick = () => {
      frame = 0; quiet += 1;
      if (quiet >= YIELD_REST_FRAMES && performance.now() - since >= YIELD_REST_MS) settle();
      else frame = requestAnimationFrame(tick);
    };
    const wait = () => { quiet = 0; since = performance.now(); if (frame === 0) frame = requestAnimationFrame(tick); };
    const give = () => {
      if (!yieldingNow.current) { yieldingNow.current = true; setYielding(true); }
      wait();
    };
    const moved = () => { if (yieldingNow.current) wait(); };
    // A movement that was under way when these listeners were set again still comes to rest.
    if (yieldingNow.current) wait();
    // Any other movement of the reader's takes the place of a Home that was under way: the browser anchors again.
    const wheel = (event: WheelEvent) => { anchorAgain(); if (event.deltaY < 0) give(); };
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key !== 'Home') anchorAgain();
      if (!UPWARD_KEYS.has(event.key)) return;
      if (event.key === 'Home' && anchorBefore === null) { anchorBefore = element.style.overflowAnchor; element.style.overflowAnchor = 'none'; }
      give();
    };
    const touch = () => { anchorAgain(); give(); };
    // A finger on the list, or the pointer on the scroll bar (the element itself, not a row), is the reader's hand on it.
    const pointer = (event: PointerEvent) => { anchorAgain(); if (event.target === element) give(); };
    element.addEventListener('wheel', wheel, { passive: true });
    element.addEventListener('keydown', key);
    element.addEventListener('touchstart', touch, { passive: true });
    element.addEventListener('touchmove', touch, { passive: true });
    element.addEventListener('pointerdown', pointer, { passive: true });
    element.addEventListener('scroll', moved, { passive: true });
    element.addEventListener('scrollend', settle, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      anchorAgain();
      element.removeEventListener('wheel', wheel);
      element.removeEventListener('keydown', key);
      element.removeEventListener('touchstart', touch);
      element.removeEventListener('touchmove', touch);
      element.removeEventListener('pointerdown', pointer);
      element.removeEventListener('scroll', moved);
      element.removeEventListener('scrollend', settle);
    };
  }, [scroller, follow, checkEnd]);

  const reachedCursor = useRef<number | undefined>(undefined);
  const checkStart = useCallback((element: HTMLDivElement) => {
    if (element.scrollTop - scrollMargin >= nearStartPx) {
      reachedCursor.current = undefined;
      return;
    }
    if (olderCursor !== undefined) reachedCursor.current = olderCursor;
    onNearStart?.();
  }, [nearStartPx, scrollMargin, olderCursor, onNearStart]);

  // Prepending a page of folded work may keep the reader inside the same upper
  // edge without another scroll event. Recheck after the virtualizer anchors it.
  useLayoutEffect(() => {
    if (olderCursor === undefined || reachedCursor.current === undefined || olderCursor >= reachedCursor.current) return;
    const frame = requestAnimationFrame(() => {
      if (scroller.current !== null && reachedCursor.current !== undefined && olderCursor < reachedCursor.current) checkStart(scroller.current);
    });
    return () => cancelAnimationFrame(frame);
  }, [olderCursor, checkStart, scroller]);

  useEffect(() => {
    const element = scroller.current;
    if (element === null || onNearStart === undefined) return;
    // At the physical top there may be upward wheel or key input without any scroll.
    const upwardAtTop = () => { if (element.scrollTop <= 0) checkStart(element); };
    const wheel = (event: WheelEvent) => { if (event.deltaY < 0) upwardAtTop(); };
    let touchY: number | undefined;
    const touchStart = (event: TouchEvent) => { touchY = event.touches[0]?.clientY; };
    const touchMove = (event: TouchEvent) => {
      const next = event.touches.length === 1 ? event.touches[0]?.clientY : undefined;
      if (touchY !== undefined && next !== undefined && next > touchY) upwardAtTop();
      touchY = next;
    };
    const key = (event: KeyboardEvent) => {
      if (!event.defaultPrevented && ['Home', 'PageUp', 'ArrowUp'].includes(event.key) && element.scrollTop <= 0) checkStart(element);
    };
    element.addEventListener('wheel', wheel, { passive: true });
    element.addEventListener('keydown', key);
    element.addEventListener('touchstart', touchStart, { passive: true });
    element.addEventListener('touchmove', touchMove, { passive: true });
    return () => {
      element.removeEventListener('wheel', wheel);
      element.removeEventListener('keydown', key);
      element.removeEventListener('touchstart', touchStart);
      element.removeEventListener('touchmove', touchMove);
    };
  }, [scroller, checkStart, onNearStart]);

  const check = useCallback(() => {
    const element = scroller.current;
    if (element === null) return;
    const own = wrote.current !== null && Math.abs(element.scrollTop - wrote.current) <= 1;
    if (!own) wrote.current = null;
    rememberEye(element);
    const near = checkEnd(element, own ? 'page' : 'reader');
    if (positioned.current && onPosition !== undefined) {
      const first = virtualizer.getVirtualItems().find((row) => row.end > element.scrollTop);
      onPosition({ key: near || first === undefined ? null : keyOf(first.index), offset: first === undefined ? 0 : Math.max(0, element.scrollTop - first.start), atEnd: near }, own);
    }
    if (!near || reachedCursor.current !== undefined) checkStart(element);
  }, [checkEnd, checkStart, onPosition, keyOf, virtualizer, scroller, rememberEye]);
  // The rows a scroll passed are drawn by estimate and measured as it ends: where the reader rests is told again, from the measured
  // rows, so that the place the owner keeps is the one the reader sees. Only the place is told: nothing else of a scroll is redone.
  useEffect(() => {
    reportRest.current = () => {
      const element = scroller.current;
      if (element === null || onPosition === undefined || !positioned.current || holding.current !== null || asking.current > 0 || wrote.current !== null || atEnd.current) return;
      const first = virtualizer.getVirtualItems().find((row) => row.end > element.scrollTop);
      if (first === undefined) return;
      onPosition({ key: keyOf(first.index), offset: Math.max(0, element.scrollTop - first.start), atEnd: false }, false);
    };
    return () => { reportRest.current = () => undefined; };
  }, [onPosition, keyOf, virtualizer, scroller]);

  useEffect(() => {
    if (viewport === undefined || viewport === null) return;
    viewport.addEventListener('scroll', check, { passive: true });
    return () => viewport.removeEventListener('scroll', check);
  }, [viewport, check]);

  // While the list does not follow its end (a sent message is held at the top of the view), rows that come or grow
  // under the still view can bring the end into it, or take it out, without a scroll: the end is asked again whenever
  // the rows' height changes, so that what stands on the end (the round button, its count) is never stale. A list that
  // follows keeps its own way of staying at the end.
  useEffect(() => {
    const element = scroller.current;
    if (element !== null && !follow) checkEnd(element);
  }, [total, follow, checkEnd, scroller]);

  // Which rows are in view, for whoever asked.
  const range = virtualizer.range;
  const latestRange = useRef(onRange);
  useLayoutEffect(() => { latestRange.current = onRange; });
  const reportRange = useCallback(() => {
    const said = virtualizer.range;
    if (said === null || latestRange.current === undefined) return;
    const owner = viewport === undefined ? null : scroller.current;
    const top = owner?.scrollTop ?? 0;
    const bottom = top + (owner?.clientHeight ?? 0);
    const visible = owner === null ? null : virtualizer.getVirtualItems()
      .filter((row) => row.end > top && row.start < bottom);
    const first = visible === null ? said.startIndex : visible[0]?.index ?? 0;
    const last = visible === null ? said.endIndex : visible.at(-1)?.index ?? -1;
    const key = `${first}.${last}`;
    if (key === lastRange.current) return;
    lastRange.current = key;
    latestRange.current(first, last);
  }, [virtualizer, viewport, scroller]);
  useLayoutEffect(() => {
    if (range !== null) reportRange();
  });
  // The rows drawn reach beyond the view, so a scroll can change the first row in view with no row drawn or dropped: it is asked
  // again at every scroll, or the row at the top of the view would be the one it had when the list last drew.
  useEffect(() => {
    if (viewport === undefined || viewport === null) return;
    viewport.addEventListener('scroll', reportRange, { passive: true });
    return () => viewport.removeEventListener('scroll', reportRange);
  }, [viewport, reportRange]);

  const rows = virtualizer.getVirtualItems();
  return (
    <div
      ref={content}
      role="log"
      aria-label={label}
      aria-relevant="additions"
      aria-atomic="false"
      tabIndex={0}
      onScroll={viewport === undefined ? check : undefined}
      className={className}
    >
      {/* The rows stand in the normal flow between two spacers that hold the room of the rows not drawn (siblings of the
          rows, never a padding of what holds them: a changed padding above the reader's row would switch the browser's
          anchoring off for that very change). Each row keeps its own margins inside it, as when it stood alone. */}
      <ol ref={rowsList} role="list" className="m-0 list-none p-0" style={{ position: 'relative', width: '100%' }}>
        <li role="presentation" aria-hidden data-virtual-spacer="start" style={{ height: Math.max(0, (rows[0]?.start ?? scrollMargin + total) - scrollMargin) }} />
        {rows.map((row) => (
          <li
            key={row.key}
            data-index={row.index}
            aria-posinset={row.index + 1}
            aria-setsize={count}
            ref={virtualizer.measureElement}
            style={{ display: 'flow-root', width: '100%' }}
          >
            <RowBody render={render} index={row.index} />
          </li>
        ))}
        <li role="presentation" aria-hidden data-virtual-spacer="end" style={{ height: rows.length === 0 ? 0 : Math.max(0, scrollMargin + total - (rows.at(-1)?.end ?? 0)) }} />
      </ol>
    </div>
  );
}

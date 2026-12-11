/** After Send the sent message is brought to the top of the view and the reply fills the room below it.
 *
 * The conversation is as long as what was said, so the message that was just sent cannot stand at the top of the view
 * until there is room under it: a spacer at the end of the scrolling part gives that room, and gives back what the
 * reply takes of it, until the reply is as tall as the view. It is set by hand, not by state: the reply grows many times
 * a second, and the end of the conversation must be where the list says it is the moment it is asked.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

/** The room that has to follow the conversation so that a place `top` pixels down can stand at the top of a view `viewHeight` high. */
export function roomFor(top: number, viewHeight: number, contentEnd: number): number {
  return Math.max(0, top + viewHeight - contentEnd);
}

/** Where `element` begins, in the scroll coordinates of `viewport`. */
export function topWithin(viewport: HTMLElement, element: HTMLElement): number {
  return viewport.scrollTop + element.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
}

/** How near, in pixels, the view must be to the held place, and to the end of what was written, to count as not moved and nothing below. */
const HELD_SLACK_PX = 8;

/** Where the reader stands while the sent message is held at the top: moved away from the held place, or with rows below the view that were not in it. */
export interface HeldReading {
  moved: boolean;
  below: boolean;
}

/** `box` is the scrolling part, `spacerHeight` the room kept under the conversation, `top` the held place. The room itself is not content that waits below. */
export function heldReading(box: { scrollTop: number; clientHeight: number; scrollHeight: number }, spacerHeight: number, top: number): HeldReading {
  return {
    moved: Math.abs(box.scrollTop - top) > HELD_SLACK_PX,
    below: box.scrollHeight - spacerHeight - (box.scrollTop + box.clientHeight) > HELD_SLACK_PX,
  };
}

const NOT_HELD: HeldReading = { moved: false, below: false };

export interface ReplyRoom {
  /** Where the reader stands while the place is held (never moved and nothing below, when it is not held). */
  reading: HeldReading;
  /** Puts `element` at the top of `scroller`, the view it stands in, and keeps room for it. */
  hold: (scroller: HTMLElement, element: HTMLElement) => void;
  /** Gives the room back. */
  free: () => void;
}

/** Gives the spacer the height that lets a place `top` pixels down stand at the top of `viewport`. The spacer's own height is not part of what it has to make up. */
function fitRoom(viewport: HTMLElement, spacer: HTMLElement, top: number): void {
  spacer.style.height = `${roomFor(top, viewport.clientHeight, viewport.scrollHeight - spacer.offsetHeight)}px`;
}

/** Takes the room away. */
function giveBack(spacer: HTMLElement): void {
  spacer.style.height = '0px';
}

/** `spacer` is the element drawn last in the scrolling part of `viewport` (the owner holds it in state, from its `ref`). */
export function useReplyRoom(viewport: HTMLElement | null, spacer: HTMLElement | null, held: boolean): ReplyRoom {
  const top = useRef<number | null>(null);
  /** The held message: where it stands now is the held place, whatever came in above it since (rows measured, older ones read in). */
  const heldElement = useRef<HTMLElement | null>(null);
  const [reading, setReading] = useState<HeldReading>({ moved: false, below: false });
  const read = useCallback((box: HTMLElement, room: HTMLElement) => {
    if (top.current === null) return;
    const place = heldElement.current?.isConnected === true ? topWithin(box, heldElement.current) : top.current;
    const next = heldReading(box, room.offsetHeight, place);
    setReading((held) => held.moved === next.moved && held.below === next.below ? held : next);
  }, []);
  const hold = useCallback((scroller: HTMLElement, element: HTMLElement) => {
    const at = topWithin(scroller, element);
    top.current = at;
    heldElement.current = element;
    if (spacer !== null) fitRoom(scroller, spacer, at);
    scroller.scrollTop = at;
    if (spacer !== null) read(scroller, spacer);
  }, [spacer, read]);
  const free = useCallback(() => {
    top.current = null;
    heldElement.current = null;
    setReading((held) => held.moved || held.below ? { moved: false, below: false } : held);
    if (spacer !== null) giveBack(spacer);
  }, [spacer]);
  // While the place is held, the room follows what the reply does to the length of the conversation and to the view.
  useEffect(() => {
    if (!held) {
      top.current = null;
      heldElement.current = null;
      if (spacer !== null) giveBack(spacer);
      return;
    }
    if (viewport === null || spacer === null || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => {
      if (top.current !== null) fitRoom(viewport, spacer, top.current);
      read(viewport, spacer);
    });
    const onScroll = () => read(viewport, spacer);
    viewport.addEventListener('scroll', onScroll, { passive: true });
    observer.observe(viewport);
    for (const child of viewport.children) if (child !== spacer) observer.observe(child);
    return () => { observer.disconnect(); viewport.removeEventListener('scroll', onScroll); };
  }, [held, viewport, spacer, read]);
  const shown = held ? reading : NOT_HELD;
  return useMemo(() => ({ hold, free, reading: shown }), [hold, free, shown]);
}

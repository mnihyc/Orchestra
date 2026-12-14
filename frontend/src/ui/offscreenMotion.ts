/**
 * A turning mark that is drawn but not on the screen stops turning. The rows of a long list are drawn some way beyond
 * the view, and a running thread's mark there asked for frame after frame (in a tree of two thousand places, one such
 * change cost the page a quarter of a second of work). One observer serves every mark; it is told only of the marks that
 * turn, and the mark turns again as soon as it comes into view.
 */
import { useEffect, type RefObject } from 'react';

let observer: IntersectionObserver | null = null;

function glyphOf(holder: Element): HTMLElement | SVGElement | null {
  const glyph = holder.firstElementChild;
  return glyph instanceof HTMLElement || glyph instanceof SVGElement ? glyph : null;
}

function watcher(): IntersectionObserver | null {
  if (typeof IntersectionObserver === 'undefined') return null;
  observer ??= new IntersectionObserver((entries) => {
    for (const entry of entries) {
      const glyph = glyphOf(entry.target);
      if (glyph !== null) glyph.style.animationPlayState = entry.isIntersecting ? '' : 'paused';
    }
  });
  return observer;
}

/** Runs the animation of the holder's first child only while the holder is on the screen. */
export function useMotionOnlyInView(holder: RefObject<Element | null>, moving: boolean): void {
  useEffect(() => {
    const element = holder.current;
    const watch = moving ? watcher() : null;
    if (element === null || watch === null) return;
    watch.observe(element);
    return () => {
      watch.unobserve(element);
      const glyph = glyphOf(element);
      if (glyph !== null) glyph.style.animationPlayState = '';
    };
  }, [holder, moving]);
}

/** Shared MiddleText component (text): one line that, where it does not fit its place, is cut in its middle, so that its beginning and its end both stay ("Build slugify … and soak").
 *
 * Its place must not depend on its own words (`flex-1 basis-0 min-w-0`, or a width of its own), since the words are measured in it and changed to fit. The whole text stays the content
 * of `data-overflow-text` and of the title of whatever holds it; a screen reader reads the label of the control around it.
 *
 * `natural` gives it a place of the whole text's width, as far as the row around it allows, for where it stands among content-sized controls: a box whose width
 * comes from the whole text drawn by a pseudo-element that is never seen, never read and never part of the text content, and in which the shown words are cut.
 */
import { useLayoutEffect, useRef } from 'react';

import { cx } from '@/ui/cx';

/** `text` kept to `kept` characters, the first half of them and the last half with an ellipsis between. */
export function cutMiddle(text: string, kept: number): string {
  const letters = Array.from(text);
  if (kept >= letters.length) return text;
  const head = Math.ceil(kept / 2);
  const tail = kept - head;
  return `${letters.slice(0, head).join('')}…${tail === 0 ? '' : letters.slice(letters.length - tail).join('')}`;
}

export function MiddleText({ text, className, natural = false }: { text: string; className?: string; natural?: boolean }) {
  const element = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const node = element.current;
    if (node === null) return;
    const fit = () => {
      node.textContent = text;
      if (node.scrollWidth <= node.clientWidth) return;
      let low = 2;
      let high = Array.from(text).length - 1;
      let best = 2;
      while (low <= high) {
        const middle = Math.floor((low + high) / 2);
        node.textContent = cutMiddle(text, middle);
        if (node.scrollWidth <= node.clientWidth) { best = middle; low = middle + 1; } else high = middle - 1;
      }
      node.textContent = cutMiddle(text, best);
    };
    fit();
    if (typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(fit);
    watch.observe(node);
    return () => watch.disconnect();
    // A change between the two forms draws another element: it is measured and watched anew.
  }, [text, natural]);
  const shown = <span ref={element} data-overflow-text={text} className={cx('block min-w-0 overflow-hidden whitespace-nowrap', natural && 'col-start-1 row-start-1', className)}>{text}</span>;
  if (!natural) return shown;
  return <span data-whole={text} className="inline-grid min-w-0 overflow-hidden before:invisible before:col-start-1 before:row-start-1 before:h-0 before:min-w-0 before:overflow-hidden before:whitespace-nowrap before:content-[attr(data-whole)]">{shown}</span>;
}

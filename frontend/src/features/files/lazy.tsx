/** A part of the application fetched when it is first drawn, three times over if need be, and made anew when it is asked for again after it failed.
 *
 * A viewer, the editor and a view of the workbench each arrive as a chunk of their own. A line that
 * fails once is not the end of them: the fetch is tried again, and when it fails for good the view that
 * needed it shows the failure with "Try again", which draws it anew and so fetches it anew.
 */
import { type ComponentType, lazy, useEffect, useState } from 'react';
import { partFailure } from '@/lib/partFailures';

/** Fetches a part up to three times, a short pause between the tries. */
async function loadThrice<T>(load: () => Promise<T>, left = 3): Promise<T> {
  try {
    return await load();
  } catch (error) {
    if (left <= 1) throw error;
    await new Promise((resolve) => setTimeout(resolve, 400));
    return loadThrice(load, left - 1);
  }
}

/** A part that can be fetched ahead of its first drawing. */
export type LazyPart<Props> = ComponentType<Props> & {
  /** Fetches the part now, so that its first drawing has it: for a part a page's main act opens, or one a screen is sure to draw.
   * A fetch that fails here is left alone (the drawing fetches again and says a failure itself). Settles when the part has arrived or
   * the fetch has failed. */
  preload: () => Promise<void>;
  /** Whether the part has arrived: a drawing then has it at once. */
  arrived: () => boolean;
};

/** A component fetched when first drawn. One that failed to arrive is fetched again the next time it is drawn.
 *
 * A part that has arrived is drawn at once the next time, with no fallback in its place: a part drawn through `lazy` suspends on its
 * first drawing even when its module is in hand, and React holds the real part back until 300 ms after the fallback that stood for it
 * (a reveal that follows a fallback is throttled, once for every boundary that showed one in turn: half a second of waiting for a page
 * whose code was all there). A drawing that began with the part still on its way keeps the lazy one as long as it is drawn, so that
 * what it holds is not drawn anew when the part arrives. */
export function lazyPart<Props extends object>(load: () => Promise<{ default: ComponentType<Props> }>): LazyPart<Props> {
  let arrived: ComponentType<Props> | undefined;
  const make = () =>
    lazy(() =>
      loadThrice(load).then((module) => { arrived = module.default; return module; }).catch((error: unknown) => {
        // React must see this rejected component before an explicit Retry creates its next attempt.
        throw partFailure(error, () => { current = make(); });
      }),
    );
  let current = make();
  function Part(props: Props) {
    const [held] = useState<ComponentType<Props> | null>(() => arrived ?? null);
    const Inner = held ?? current;
    return <Inner {...props} />;
  }
  // The browser keeps a module it fetched: the drawing's own fetch then answers at once.
  return Object.assign(Part, { preload: () => load().then((module) => { arrived = module.default; }, () => undefined), arrived: () => arrived !== undefined });
}

/** Whether a part has arrived, asking for it if it has not. A screen that draws a placeholder of its own until then, and the part after,
 * keeps React's Suspense out of it: no fallback is shown for the part, so its reveal is not held back (see `lazyPart`). A part that failed
 * to arrive counts as having, so that it is drawn and says the failure itself. */
export function useArrived(part: Pick<LazyPart<never>, 'preload' | 'arrived'> | null): boolean {
  const [settled, setSettled] = useState<unknown>(null);
  useEffect(() => {
    if (part === null || part.arrived()) return;
    let live = true;
    // The part is a function: stored as it is, it would be called as an updater.
    void part.preload().then(() => { if (live) setSettled(() => part); });
    return () => { live = false; };
  }, [part]);
  return part === null || part.arrived() || settled === part;
}

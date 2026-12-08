/** A part of the application fetched when it is first drawn, three times over if need be, and made anew when it is asked for again after it failed.
 *
 * A viewer, the editor and a view of the workbench each arrive as a chunk of their own. A line that
 * fails once is not the end of them: the fetch is tried again, and when it fails for good the view that
 * needed it shows the failure with "Try again", which draws it anew and so fetches it anew.
 */
import { type ComponentType, lazy } from 'react';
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
  /** Fetches the part now, so that its first drawing has it: for a part a page's main act opens. A fetch that fails here
   * is left alone; the drawing fetches again and says a failure itself. */
  preload: () => void;
};

/** A component fetched when first drawn. One that failed to arrive is fetched again the next time it is drawn. */
export function lazyPart<Props extends object>(load: () => Promise<{ default: ComponentType<Props> }>): LazyPart<Props> {
  const make = () =>
    lazy(() =>
      loadThrice(load).catch((error: unknown) => {
        // React must see this rejected component before an explicit Retry creates its next attempt.
        throw partFailure(error, () => { current = make(); });
      }),
    );
  let current = make();
  function Part(props: Props) {
    const Inner = current;
    return <Inner {...(props as Props & React.JSX.IntrinsicAttributes)} />;
  }
  // The browser keeps a module it fetched: the drawing's own fetch then answers at once.
  return Object.assign(Part, { preload: () => { void load().catch(() => undefined); } });
}

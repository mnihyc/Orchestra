/** Whether the finder is open, and what it was opened with: the one switch that the key, the rail's magnifier and the commands of other screens all press. */
import { create } from 'zustand';
import { currentRowOpener, type RowOpener } from '@/features/finder/pageRows';

interface FinderState {
  open: boolean;
  participating: boolean;
  /** What the field holds when it opens: empty, or a sign that keeps it to one kind of answer. */
  seed: string;
  /** A command chooser can narrow the list without changing the words the person types. */
  commandPrefix: string | null;
  /** Counts the openings, so that opening it again with the same seed starts the field anew. */
  opened: number;
}

export const useFinder = create<FinderState>(() => ({ open: false, participating: false, seed: '', commandPrefix: null, opened: 0 }));

/** Where the keyboard was when the finder was asked for. The dialog's own memory is of its mounting, and on a first
 *  opening that follows the frame shown while its code arrives, which no longer knows the field the person was in. */
let opener: HTMLElement | null = null;

/** The row target of the page in view when the finder was asked for: that page is covered before the finder's session is drawn. */
let rowTarget: RowOpener | null = null;
export function rowTargetOfOpening(): RowOpener | null { return rowTarget; }

/** Opens the finder, with the field empty or beginning with `seed` (`>` opens it on the commands). */
export function openFinder(seed = '', commandPrefix: string | null = null): void {
  if (!useFinder.getState().open && typeof document !== 'undefined') {
    const active = document.activeElement;
    opener = active instanceof HTMLElement && active !== document.body ? active : null;
  }
  if (!useFinder.getState().open) rowTarget = currentRowOpener();
  useFinder.setState((state) => ({ open: true, seed, commandPrefix, opened: state.opened + 1 }));
}

/** The control that had the keyboard when the finder opened, given once and only while it is still on the page. */
export function takeFinderOpener(): HTMLElement | null {
  const held = opener;
  opener = null;
  return held?.isConnected === true ? held : null;
}

export function closeFinder(): void {
  useFinder.setState({ open: false });
}

/** Opens it when it is shut and shuts it when it is open: what its key does. */
export function toggleFinder(): void {
  if (useFinder.getState().open) closeFinder();
  else openFinder();
}

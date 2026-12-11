/**
 * A phone's side sheet is restored only when the same document is loaded again (a reload, or going back or forward to it).
 * A page opened by its address starts with every sheet closed, and so does the first narrow layout after a wide one, except
 * Ask: a question being written stays in front through a live resize.
 * The choice is made once per layout change, before the first paint of the narrow layout.
 */
let closeAtNextNarrow: boolean | null = null;

const sameDocument = (): boolean => {
  const entry = typeof performance === 'undefined' ? undefined : performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
  return entry?.type === 'reload' || entry?.type === 'back_forward';
};

/** A wide layout was shown: the next narrow layout starts with its sheets closed. */
export function noteWideLayout(): void { closeAtNextNarrow = true; }

/** True once for a narrow layout that must start with its sheets closed. */
export function sheetsStartClosed(): boolean { return closeAtNextNarrow ?? !sameDocument(); }

/** Whether this narrow layout follows a wide one in the same document (a live resize), not a document's first layout. */
export function sheetsStartAfterWide(): boolean { return closeAtNextNarrow === true; }

/** The narrow layout has applied its start; later narrow layouts keep whatever the person opens. */
export function sheetsStartApplied(): void { closeAtNextNarrow = false; }

/** A new document starts undecided: its load kind decides. */
export function forgetSheetStart(): void { closeAtNextNarrow = null; }

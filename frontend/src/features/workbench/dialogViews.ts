/**
 * Which views hold an open dialog. The shared dialog tells it (by the view instance it is drawn in), so no view is named
 * here: a phone layout that follows a live resize from a wide one keeps in front every view that held a dialog.
 */
const holding = new Map<string, number>();

/** A dialog opened in the view; returns the call that says it is gone. */
export function holdDialog(viewId: string): () => void {
  holding.set(viewId, (holding.get(viewId) ?? 0) + 1);
  return () => {
    const left = (holding.get(viewId) ?? 1) - 1;
    if (left <= 0) holding.delete(viewId); else holding.set(viewId, left);
  };
}

/** The views that hold an open dialog now, or held one when the layout that drew them was taken away in this commit. */
export function viewsHoldingDialogs(): string[] { return [...holding.keys()]; }

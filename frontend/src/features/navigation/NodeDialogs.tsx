/** A place action stays available until the workbench's dialog host displays it. */
import { create } from 'zustand';
import type { Shortcut } from '@/api/shortcuts';
import type { DocPlace, PlaceRef } from '@/features/navigation/places';
import type { ShortcutTarget } from '@/features/navigation/shortcuts';
import { readStartOptionsAhead } from '@/features/start/readAhead';

/** What can be asked for: each is a dialog the host draws. */
export type NodeDialog =
  | { type: 'new-org' }
  | { type: 'join' }
  | { type: 'new-department'; parent: PlaceRef }
  | { type: 'new-project'; parent: PlaceRef }
  | { type: 'new-folder'; parent: PlaceRef }
  | { type: 'new-topic'; parent: PlaceRef }
  | { type: 'new-thread'; parent: PlaceRef; /** An environment the dialog opens with chosen. */ environment?: string; /** The agent profile and the provider the dialog opens with chosen. */ agent?: string; provider?: string }
  | { type: 'new-document'; parent: PlaceRef }
  | { type: 'rename'; node: PlaceRef }
  | { type: 'archive'; node: PlaceRef }
  | { type: 'delete'; node: PlaceRef }
  | { type: 'move'; node: PlaceRef }
  | { type: 'deleted'; node: PlaceRef }
  | { type: 'colour'; node: PlaceRef }
  | { type: 'rename-document'; doc: DocPlace }
  | { type: 'move-document'; doc: DocPlace }
  | { type: 'delete-document'; doc: DocPlace }
  | { type: 'add-shortcut'; target: ShortcutTarget }
  | { type: 'move-shortcut'; shortcut: Shortcut; name: string }
  | { type: 'error'; title: string; error: unknown };

/** How long a dialog that was closed stays drawn, for its exit: the slow step of the motion tokens. */
const EXIT_MS = 200;

interface DialogState {
  current: NodeDialog | null;
  open: boolean;
  show: (dialog: NodeDialog) => void;
  hide: () => void;
}

export const useDialogState = create<DialogState>((set, get) => ({
  current: null,
  open: false,
  show: (current) => set({ current, open: true }),
  hide: () => {
    set({ open: false });
    // The dialog leaves with its exit, and is forgotten once it has.
    setTimeout(() => {
      if (!get().open) set({ current: null });
    }, EXIT_MS);
  },
}));

/** Opens one of the dialogs. What the New thread dialog reads first is asked here, at the press, and not once it is drawn. */
export function openNodeDialog(dialog: NodeDialog): void {
  if (dialog.type === 'new-thread') readStartOptionsAhead(dialog.parent.id, dialog.environment, dialog.provider);
  useDialogState.getState().show(dialog);
}

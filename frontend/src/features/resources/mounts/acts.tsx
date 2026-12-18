/** What can be done with a mount, said once for its row in the list and for its own page: open, edit, move, duplicate, copy its data, copy its link, share, delete and clean up, each only where the reader may. */
import type { TFunction } from 'i18next';
import { Copy, Pencil, Trash2 } from 'lucide-react';

import { homeMoveEntries } from '@/features/duplicate/move';
import { resourceDuplicateEntries } from '@/features/duplicate/target';
import { copyLinkAct, entriesOf, managedAct, shareAct, type Act } from '@/features/resources/acts';
import type { useResourceCleanup } from '@/features/storage/acts';
import type { Mount, MountListRow } from '@/generated/api-types';
import { holds } from '@/lib/permissions';
import type { MenuEntry } from '@/ui/Menu';

/** A mount as the list reads it, or as its page does. */
export type MountRow = MountListRow | Mount;

/** What the acts do when chosen: the page and the list each keep their own dialogs and say how they are opened. */
export interface MountHandlers {
  /** The row's way to the page; the page itself has none. */
  open: Act | null;
  /** Opens the form that edits the mount. */
  edit: () => void;
  /** Opens the dialog that copies the mount's data from one machine to another. */
  copyData: () => void;
  /** Opens the plan that deletes the mount. */
  remove: () => void;
}

/** The acts of one mount and the entries of its menu, the same on its row and on its page. */
export function mountActs(t: TFunction, mount: MountRow, handlers: MountHandlers, cleanup: ReturnType<typeof useResourceCleanup>): { edit: Act | null; entries: MenuEntry[] } {
  const manage = holds(mount.access, 'mount.manage');
  const guarded = (act: Act) => managedAct(act, manage, t('resources.act.manageRequired'));
  const edit = guarded({ id: 'edit', label: t('resources.act.editButton'), icon: <Pencil aria-hidden />, run: handlers.edit });
  const copyData = managedAct({ id: 'copy-data', label: t('mountCopy.copy'), icon: <Copy aria-hidden />, run: handlers.copyData }, mount.locations.some((location) => location.can_remove && location.source !== null), t('mountCopy.noSource'));
  const remove = guarded({ id: 'delete', label: t('resourceDetails.remove'), icon: <Trash2 aria-hidden />, danger: true, run: handlers.remove });
  return {
    edit,
    entries: [
      ...homeMoveEntries(t, 'mount', mount),
      ...resourceDuplicateEntries(t, 'mount', mount),
      ...entriesOf([handlers.open], [edit], [copyData], [copyLinkAct(t, { kind: 'mount', id: mount.id }), shareAct(t, { kind: 'mount', id: mount.id, name: mount.name }, mount.access)], [remove], [cleanup.act({ kind: 'mount', id: mount.id }, manage)]),
    ],
  };
}

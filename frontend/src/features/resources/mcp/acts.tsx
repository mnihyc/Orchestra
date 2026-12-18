/** What can be done with an MCP server, said once for its row in the list and for its own page: open, edit, move, duplicate, copy its link, share and delete (or forget, for one found on a machine), each only where the reader may. */
import type { TFunction } from 'i18next';
import { Pencil, Trash2 } from 'lucide-react';

import { homeMoveEntries } from '@/features/duplicate/move';
import { mcpCopySetup } from '@/features/duplicate/CopySetup';
import { resourceDuplicateEntries } from '@/features/duplicate/target';
import { copyLinkAct, entriesOf, managedAct, shareAct, type Act } from '@/features/resources/acts';
import type { McpServer, McpServerListRow } from '@/generated/api-types';
import { holds } from '@/lib/permissions';
import type { MenuEntry } from '@/ui/Menu';

/** A server as the list reads it, or as its page does. */
export type McpRow = McpServerListRow | McpServer;

/** What the acts do when chosen: the page and the list each keep their own dialogs and say how they are opened. */
export interface McpHandlers {
  /** The row's way to the page; the page itself has none. */
  open: Act | null;
  /** Opens the form that edits the server. */
  edit: () => void;
  /** Opens the question that deletes (or forgets) the server. */
  remove: () => void;
}

/** The permission that manages a server: its own, or its environment's where the server belongs to one. */
export const mcpManagePermission = (server: Pick<McpRow, 'environment'>): string => server.environment === null ? 'mcp.manage' : 'environment.manage';

/** The acts of one server and the entries of its menu, the same on its row and on its page. */
export function mcpActs(t: TFunction, server: McpRow, handlers: McpHandlers): { edit: Act | null; entries: MenuEntry[] } {
  const manage = holds(server.access, mcpManagePermission(server));
  const guarded = (act: Act) => managedAct(act, manage, t('resources.act.manageRequired'));
  const target = server.environment === null ? { kind: 'mcp_server' as const, id: server.id, name: server.name } : { kind: 'environment' as const, id: server.environment.id, name: server.environment.name };
  const edit = guarded({ id: 'edit', label: t('resources.act.editButton'), icon: <Pencil aria-hidden />, run: handlers.edit });
  const remove = guarded({ id: 'delete', label: t(server.imported === null ? 'resourceDetails.remove' : 'mcpWords.forget'), icon: <Trash2 aria-hidden />, danger: true, run: handlers.remove });
  return {
    edit,
    entries: [
      ...homeMoveEntries(t, 'mcp_server', server),
      ...resourceDuplicateEntries(t, 'mcp_server', server, { imported: server.imported !== null, setup: mcpCopySetup(server), ...(server.environment === null ? {} : { sourceView: 'environment.view' }) }),
      ...entriesOf([handlers.open], [edit], [copyLinkAct(t, { kind: 'mcp_server', id: server.id }), shareAct(t, target, server.access)], [remove]),
    ],
  };
}

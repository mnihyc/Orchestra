import { useQuery } from '@tanstack/react-query';
import { mcpQuery, mountQuery } from '@/api/resource-tools';
import { currentResourceDetail, ResourceReadDialog, useCurrentResourceDetail } from './ReadDialog';
/** MCP and mount lists keep readable records and private permission-page names apart. */
import { Link, useNavigate } from '@tanstack/react-router';
import { ArrowRight, Box, Plug, Plus } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { resourceReaders } from './inventory';
import type { McpServerListRow as McpServer, MountListRow as Mount } from '@/generated/api-types';
import { Button } from '@/ui/Button';
import { holds } from '@/lib/permissions';
import { adminSpec } from '@/ui/AdminAct';
import { type Act, type RowActs } from './acts';
import { useResourceCleanup } from '@/features/storage/acts';
import { Cleanup } from '@/features/storage/Cleanup';
import { mcpActs, mcpManagePermission } from './mcp/acts';
import { DeleteMcpDialog } from './mcp/Preset';
import { mountActs } from './mounts/acts';
import { CopyMountDataLoader } from './mounts/Copy';
import { ResourceList } from './ResourceList';
import { EditMcp } from './mcp/Edit';
import { EditMount } from './mounts/Edit';
import { MountWhere } from './mounts/Where';
import type { Column } from '@/ui/Table';
import { Tooltip } from '@/ui/Tooltip';
import { UserChip } from '@/ui/UserChip';
import { ImportFromMachine } from '@/features/resources/mcp/Import';
import { Menu } from '@/ui/Menu';
import { ResourceChip } from '@/features/resource-facts/ResourceFacts';

type NameRow = McpServer | Mount;

export function ResourceNames({ kind }: { kind: 'mcp' | 'mounts' }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [text, setText] = useState('');
  const [adding, setAdding] = useState(false);
  const [importing, setImporting] = useState(false);
  const [asked, setAsked] = useState<{ what: 'edit' | 'copy' | 'delete'; row: NameRow } | null>(null);
  const cleanup = useResourceCleanup();
  const requested = asked?.what === 'edit' ? asked.row : null;
  const setEditing = (row: NameRow | null) => setAsked(row === null ? null : { what: 'edit', row });
  const mcp = useQuery({ ...mcpQuery(requested?.id ?? ''), staleTime: (query) => currentResourceDetail(query.state.data, requested) === undefined ? 0 : Infinity, enabled: requested !== null && 'spec' in requested });
  const mount = useQuery({ ...mountQuery(requested?.id ?? ''), staleTime: (query) => currentResourceDetail(query.state.data, requested) === undefined ? 0 : Infinity, enabled: requested !== null && !('spec' in requested) });
  const mcpDetail = useCurrentResourceDetail(mcp, requested !== null && 'spec' in requested ? requested : null);
  const mountDetail = useCurrentResourceDetail(mount, requested !== null && !('spec' in requested) ? requested : null);
  const editing = requested === null ? null : 'spec' in requested ? mcpDetail ?? null : mountDetail ?? null;
  const title = t(`screens.${kind}.title`);
  const Icon = kind === 'mcp' ? Plug : Box;
  const words = kind === 'mcp' ? 'resourceDetails.mcp.list' : 'resourceDetails.mount.list';
  // The acts of the server's or the mount's own page, through the same entries.
  const actsFor = (row: NameRow): RowActs => {
    const open: Act = { id: 'open', label: t('resources.act.open'), icon: <ArrowRight aria-hidden />, run: () => void navigate({ to: kind === 'mcp' ? '/resources/mcp/$id' : '/resources/mounts/$id', params: { id: row.id } }) };
    const handlers = { open, edit: () => setAsked({ what: 'edit', row }), copyData: () => setAsked({ what: 'copy', row }), remove: () => setAsked({ what: 'delete', row }) };
    const acts = 'spec' in row ? mcpActs(t, row, handlers) : mountActs(t, row, handlers, cleanup);
    const manages = holds(row.access, 'spec' in row ? mcpManagePermission(row) : 'mount.manage');
    return { busy: false, primary: manages ? acts.edit ?? open : open, keys: {}, entries: acts.entries };
  };
  const columns: Column<NameRow>[] = [
    { id: 'name', header: t('resources.listName'), cell: (row) => <div className="flex min-w-0 flex-col gap-1">
      <ResourceChip subject={'spec' in row ? { kind: 'mcp_server', server: row } : { kind: 'mount', mount: row }} asChild hint={false}><Link to={kind === 'mcp' ? '/resources/mcp/$id' : '/resources/mounts/$id'} params={{ id: row.id }} className="focus-inset min-w-0 truncate font-medium text-text hover:underline">{row.name}</Link></ResourceChip>
      {row.description !== '' && <Tooltip content={row.description}><span tabIndex={0} className="block min-w-0 truncate rounded-sm text-sm text-text-muted">{row.description}</span></Tooltip>}
    </div> },
    { id: 'owner', header: t('resources.listOwner'), from: 'lg', cell: (row) => row.owner ? <UserChip user={row.owner} thing={'spec' in row && row.environment !== null ? { kind: 'environment', id: row.environment.id } : { kind: kind === 'mcp' ? 'mcp_server' : 'mount', id: row.id }} /> : null },
  ];
  if (kind === 'mounts') columns.splice(1, 0, { id: 'where', header: t('resourceDetails.mount.where'), from: 'sm', cell: (row) => 'locations' in row ? <MountWhere compact locations={row.locations} hidden={row.locations_hidden} /> : null });
  const add = kind === 'mcp' ? <Menu label={t('resourceDetails.mcp.add')} entries={[
    { id: 'create', label: t('mcpImport.create'), onSelect: () => setAdding(true) },
    { id: 'import', label: t('mcpImport.fromMachine'), onSelect: () => setImporting(true) },
  ]} trigger={<Button variant="primary" icon={<Plus aria-hidden />}>{t('resourceDetails.mcp.add')}</Button>} />
    : <Button variant="primary" icon={<Plus aria-hidden />} onClick={() => setAdding(true)}>{t('resourceDetails.mount.add')}</Button>;
  return (
    <>
      <ResourceList<NameRow>
        kind={kind}
        search={{}}
        title={title}
        icon={Icon}
        lead={t(`${words}.lead`)}
        label={title}
        readRow={kind === 'mcp' ? resourceReaders.mcp : resourceReaders.mounts}
        columns={columns}
        rowKey={(row) => row.id}
        text={text}
        onText={setText}
        searchLabel={t(`${words}.search`)}
        searchPlaceholder={t(`${words}.search`)}
        action={add}
        empty={{ icon: <Icon aria-hidden />, title: t(`${words}.none`), description: t(`${words}.noneLead`), action: add }}
        noMatch={t(`${words}.noMatch`)}
        acts={{ name: (row) => row.name, of: actsFor }}
      />
      {importing && <ImportFromMachine onClose={() => setImporting(false)} />}
      {cleanup.dialogs}
      {asked?.what === 'copy' && <CopyMountDataLoader mountId={asked.row.id} onClose={() => setAsked(null)} />}
      {asked?.what === 'delete' && ('spec' in asked.row ? <DeleteMcpDialog server={asked.row} onClose={() => setAsked(null)} onRemoved={() => setAsked(null)} />
        : <Cleanup intent="delete-mount" admin={adminSpec(asked.row, 'mount.manage')} request={{ scope: 'me', resource: { kind: 'mount', id: asked.row.id }, items: [] }} onClose={() => setAsked(null)} />)}
      {adding && (kind === 'mcp' ? <EditMcp onClose={() => setAdding(false)} onCreated={(row) => void navigate({ to: '/resources/mcp/$id', params: { id: row.id } })} /> : <EditMount onClose={() => setAdding(false)} onCreated={(row) => void navigate({ to: '/resources/mounts/$id', params: { id: row.id } })} />)}
      {requested !== null && editing === null && <ResourceReadDialog name={requested.name} read={'spec' in requested ? mcp : mount} onClose={() => setEditing(null)} />}
      {editing !== null && ('spec' in editing ? <EditMcp server={editing} onClose={() => setEditing(null)} /> : <EditMount mount={editing} onClose={() => setEditing(null)} />)}
    </>
  );
}

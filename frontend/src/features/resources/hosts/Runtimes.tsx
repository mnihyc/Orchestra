/** What runs on a host, from both pools and whoever's it is: each unit with the environment or provider it serves, where it stands and when it was last busy; one is stopped, leaving or interrupting what runs in it, or removed after naming it, with its volumes only when asked.
 */
import { useInfiniteQuery, useMutation, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { Boxes, Ellipsis, Square, Trash2 } from 'lucide-react';
import type { TFunction } from 'i18next';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { ApiError } from '@/api/client';
import { hostRuntimesPageQuery, hostRuntimesQuery, removeHostRuntime, stopHostRuntime } from '@/api/resources';
import { Hint } from '@/features/help/Hint';
import type { Host, Runtime } from '@/generated/api-types';
import { CollectionSearch } from '@/ui/CollectionSearch';
import { Pagination } from '@/ui/Pagination';
import { useCollectionSearch } from '@/lib/collectionSearch';
import { runtimeDetail } from '@/features/resources/runtimeDetail';
import { canForce } from '@/features/resources/runtimeForce';
import { Section } from '@/shell/Page';
import { Badge } from '@/ui/Badge';
import { Button } from '@/ui/Button';
import { Checkbox } from '@/ui/Checkbox';
import { ConfirmDialog } from '@/ui/ConfirmDialog';
import { Dialog } from '@/ui/Dialog';
import { EmptyState } from '@/ui/EmptyState';
import { ErrorAlert, ErrorState } from '@/ui/ErrorState';
import { IconButton } from '@/ui/IconButton';
import { Input } from '@/ui/Input';
import { Menu } from '@/ui/Menu';
import { RelativeTime } from '@/ui/RelativeTime';
import { SkeletonRows } from '@/ui/Skeleton';
import { StatusDot, type DotTone } from '@/ui/StatusDot';
import { type Column, Table } from '@/ui/Table';
import { toast } from '@/ui/Toast';
import { copyIdEntry } from '@/ui/CopyId';
import { UpdateDialog, type UpdateTargets } from '@/features/fleet/UpdateDialog';

function runtimeName(runtime: Runtime, t: TFunction): string {
  return runtime.environment?.name ?? runtime.provider?.name ?? t('hosts.runtimes.unowned');
}

/** How a unit stands, as the colour of its dot: running is well, a failure is not, the rest is quiet. */
function stateTone(state: string): DotTone {
  if (state === 'running') return 'success';
  if (state === 'failed' || state === 'error') return 'danger';
  if (state === 'starting' || state === 'creating' || state === 'stopping') return 'warning';
  return 'idle';
}

const words = (state: string): string => state.replaceAll('_', ' ');

function RemoveRuntimeDialog({ host, runtime, onClose }: { host: Host; runtime: Runtime; onClose: () => void }) {
  const { t } = useTranslation();
  const name = runtimeName(runtime, t);
  const [typed, setTyped] = useState('');
  const [volumes, setVolumes] = useState(false);
  const [force, setForce] = useState(false);
  const remove = useMutation({
    mutationFn: () => removeHostRuntime(host.id, runtime.id, runtime.unit_name, volumes, force),
    onSuccess: () => {
      toast({ tone: 'success', title: t('hosts.runtimes.removed', { name }) });
      onClose();
    },
  });
  return (
    <Dialog
      open
      onOpenChange={(next) => !next && !remove.isPending && onClose()}
      title={t('hosts.runtimes.removeTitle', { name })}
      dismissible={!remove.isPending}
      footer={
        <>
          <Button disabled={remove.isPending} onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="danger" pending={remove.isPending} blocked={typed !== name} onClick={() => remove.mutate()}>
            {t('hosts.runtimes.removeConfirm', { name })}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3 py-2">
        <p className="text-base text-text-muted">{t(runtime.kind === 'provider' ? 'hosts.runtimes.removeProviderBody' : 'hosts.runtimes.removeBody', { host: host.name })}</p>
        <Checkbox label={t('hosts.runtimes.volumes')} help={<Hint id="host-volumes" />} checked={volumes} onCheckedChange={setVolumes} disabled={remove.isPending} />
        <Input label={t('hosts.runtimes.type', { name })} value={typed} onChange={(event) => setTyped(event.target.value)} autoComplete="off" disabled={remove.isPending} />
        {remove.error !== null && <ErrorAlert error={remove.error} />}
        {runtime.kind === 'provider' && (force || canForce(remove.error)) && <Checkbox label={t('hosts.runtimes.force')} checked={force} onCheckedChange={setForce} disabled={remove.isPending} />}
        {remove.error instanceof ApiError && remove.error.is('resource.in_use') && <p className="text-sm text-text-muted">{t('hosts.runtimes.inUse')}</p>}
      </div>
    </Dialog>
  );
}

function RuntimeRows({ host }: { host: Host }) {
  const { t } = useTranslation();
  const search = useCollectionSearch('host-runtimes:' + host.id);
  const cache = useQueryClient();
  const list = useInfiniteQuery(hostRuntimesPageQuery(host.id, search.q));
  const rows = list.data?.pages.flatMap((page) => page.items) ?? [];
  const [readingAll, setReadingAll] = useState(false);
  const [readError, setReadError] = useState<unknown>(null);
  const updateAll = async () => {
    setReadingAll(true); setReadError(null);
    try {
      const all = await cache.query(hostRuntimesQuery(host.id));
      setUpdating({ environments: all.flatMap((runtime) => runtime.environment === null ? [] : [runtime.environment.id]), providers: all.flatMap((runtime) => runtime.provider === null ? [] : [runtime.provider.id]) });
    } catch (error) { setReadError(error); } finally { setReadingAll(false); }
  };
  const [interrupting, setInterrupting] = useState<Runtime | null>(null);
  const [removing, setRemoving] = useState<Runtime | null>(null);
  const [updating, setUpdating] = useState<UpdateTargets | null>(null);

  const stop = useMutation({
    mutationFn: ({ runtime, interrupt, force = false }: { runtime: Runtime; interrupt: boolean; force?: boolean }) => stopHostRuntime(host.id, runtime.id, interrupt, force),
    onSuccess: (_stopped, { runtime }) => {
      toast({ tone: 'success', title: t('hosts.runtimes.stopped', { name: runtimeName(runtime, t) }) });
      setInterrupting(null);
    },
  });

  // A stop that was refused for a reason that doing it by force changes is offered again by force.
  const refusedStop = canForce(stop.error) ? stop.variables : undefined;

  const columns: Column<Runtime>[] = [
    {
      id: 'unit',
      header: t('hosts.runtimes.unit'),
      cell: (runtime, shown) => {
        const withoutState = !shown.has('state');
        return (
          <div className="flex min-w-0 flex-col gap-1">
            <span className="flex min-w-0 flex-wrap items-center gap-2">
              {runtime.environment !== null && runtime.in_trash !== true ? (
                <Link to="/resources/environments/$id" params={{ id: runtime.environment.id }} className="truncate font-medium text-text hover:underline">
                  {runtime.environment.name}
                </Link>
              ) : runtime.environment === null && runtime.provider !== null ? (
                <Link to="/resources/providers/$id" params={{ id: runtime.provider.id }} className="truncate font-medium text-text hover:underline">
                  {runtime.provider.name}
                </Link>
              ) : (
                <span className="truncate font-medium text-text">{runtimeName(runtime, t)}</span>
              )}
              <Badge>{t(`templates.kind.${runtime.kind}`)}</Badge>
              {/* Its page opens again once its place is restored; the unit is stopped or removed here meanwhile. */}
              {runtime.in_trash === true && <Badge>{t('hosts.runtimes.inTrash')}</Badge>}
            </span>
            {withoutState && <StatusDot tone={stateTone(runtime.state)} label={words(runtime.state)} showLabel />}
          </div>
        );
      },
    },
    {
      id: 'state',
      header: t('hosts.runtimes.state'),
      from: 'sm',
      cell: (runtime) => (
        <span className="flex flex-col gap-1">
          <StatusDot tone={stateTone(runtime.state)} label={words(runtime.state)} showLabel />
          {runtime.state_detail !== null && <span className="text-sm text-text-muted">{runtimeDetail(runtime.state_detail, t)}</span>}
          {runtime.successor_of !== null && <span className="text-sm text-text-muted">{t('hosts.runtimes.successor')}</span>}
          {runtime.remove_at !== null && (
            <span className="text-sm text-text-muted">
              {t('hosts.runtimes.removeAt')} <RelativeTime at={runtime.remove_at} />
            </span>
          )}
        </span>
      ),
    },
    { id: 'driver', header: t('hosts.runtimes.driver'), from: 'lg', className: 'text-text-muted', cell: (runtime) => runtime.driver },
    {
      id: 'active',
      header: t('hosts.runtimes.active'),
      from: 'md',
      className: 'text-text-muted',
      cell: (runtime) => (runtime.last_active_at === null ? t('hosts.runtimes.never') : <RelativeTime at={runtime.last_active_at} />),
    },
    {
      id: 'actions',
      header: t('hosts.runtimes.actions'),
      hideHeader: true,
      align: 'end',
      cell: (runtime) => (
        <Menu
          label={t('hosts.runtimes.menu', { name: runtimeName(runtime, t) })}
          align="end"
          entries={[
            { id: 'stop', label: t('hosts.runtimes.stop'), icon: <Square aria-hidden />, onSelect: () => stop.mutate({ runtime, interrupt: false }) },
            { id: 'interrupt', label: t('hosts.runtimes.stopInterrupt'), icon: <Square aria-hidden />, onSelect: () => setInterrupting(runtime) },
            { type: 'separator', id: 'then' },
            copyIdEntry(t, runtime.unit_name),
            { type: 'separator', id: 'apart' },
            { id: 'remove', label: t('hosts.runtimes.remove'), icon: <Trash2 aria-hidden />, danger: true, onSelect: () => setRemoving(runtime) },
          ]}
          trigger={<IconButton label={t('hosts.runtimes.menu', { name: runtimeName(runtime, t) })} icon={<Ellipsis aria-hidden />} />}
        />
      ),
    },
  ];

  return (
    <Section id="host-runtimes" title={t('hosts.runtimes.title')} lead={t('hosts.runtimes.lead')}>
      <CollectionSearch name={t('hosts.runtimes.title')} {...search} />
      {list.isPending ? <SkeletonRows read={list} rows={4} /> : list.isError && !list.isFetchNextPageError ? <ErrorState compact error={list.error} onRetry={() => void list.refetch()} /> : rows.length === 0 ? (
        <EmptyState compact icon={<Boxes aria-hidden />} title={t('hosts.runtimes.none')} description={t('hosts.runtimes.noneLead')} />
      ) : (
        <>
          <Button className="self-start" size="sm" pending={readingAll} onClick={() => void updateAll()}>{t('change.env.menu.update')}</Button>
          <Table label={t('hosts.runtimes.title')} columns={columns} rows={rows} rowKey={(runtime) => runtime.id} virtual key={host.id + search.q} />
          <Pagination hasMore={list.hasNextPage} loading={list.isFetchingNextPage} error={list.isFetchNextPageError ? list.error : null} onMore={() => void list.fetchNextPage()} />
        </>
      )}
      {readError !== null && <ErrorAlert error={readError} />}
      {updating !== null && <UpdateDialog targets={updating} onClose={() => setUpdating(null)} />}
      {stop.error !== null && interrupting === null && <ErrorAlert error={stop.error} />}
      {refusedStop !== undefined && interrupting === null && (
        <Button className="self-start" size="sm" pending={stop.isPending} onClick={() => stop.mutate({ ...refusedStop, force: true })}>
          {t('hosts.runtimes.stopForce', { name: runtimeName(refusedStop.runtime, t) })}
        </Button>
      )}
      <ConfirmDialog
        open={interrupting !== null}
        onOpenChange={(next) => !next && setInterrupting(null)}
        title={t('hosts.runtimes.interruptTitle', { name: interrupting === null ? '' : runtimeName(interrupting, t) })}
        confirmLabel={t('hosts.runtimes.interruptConfirm', { name: interrupting === null ? '' : runtimeName(interrupting, t) })}
        danger
        pending={stop.isPending}
        error={stop.error ?? undefined}
        onConfirm={() => interrupting !== null && stop.mutate({ runtime: interrupting, interrupt: true })}
      >
        {t('hosts.runtimes.interruptBody')}
      </ConfirmDialog>
      {removing !== null && <RemoveRuntimeDialog host={host} runtime={removing} onClose={() => setRemoving(null)} />}
    </Section>
  );
}

export function HostRuntimes(props: Parameters<typeof RuntimeRows>[0]) {
  const { scope } = useCollectionSearch('host-runtimes:' + props.host.id);
  return <RuntimeRows key={scope} {...props} />;
}

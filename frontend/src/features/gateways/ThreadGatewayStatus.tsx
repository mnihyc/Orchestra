/** A thread's tool pair follows its source revision and explicit report reads. */
import { useQuery } from '@tanstack/react-query';
import { ChevronRight } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { gatewayCatalogueQuery, threadGatewayQuery } from '@/api/gateways';
import { ErrorState } from '@/ui/ErrorState';
import { SkeletonRows } from '@/ui/Skeleton';
import { IconButton } from '@/ui/IconButton';
import { HelpHint } from '@/ui/HelpHint';
import { cx } from '@/ui/cx';
import { TunnelGateway } from './TunnelGateway';

/** `line` is the conversation's own place for it: nothing is drawn while the connection is the ordinary one (the thread's own
 * source gateway) unless `diagnostics` asks for the folded line; an unavailable one or another gateway is always drawn. */
export function ThreadGatewayStatus({ threadId, executionRevision, line = false, diagnostics = false }: { threadId: string; executionRevision?: number | null; line?: boolean; diagnostics?: boolean }) {
  const { t } = useTranslation();
  const status = useQuery({ ...threadGatewayQuery(threadId, executionRevision), staleTime: line ? Infinity : 0,
    retryOnMount: !line, refetchOnMount: line ? true : 'always' });
  const known = new Set(status.data?.plan === null || status.data?.plan === undefined ? []
    : [status.data.plan.preferred_gateway, ...status.data.plan.common_fallbacks].map((gateway) => gateway.id));
  const shownIds = status.data?.state === 'attached' && status.data.attached_gateway_id !== null ? [status.data.attached_gateway_id]
    : status.data?.state === 'unavailable' ? status.data.refusal?.attempted_gateways ?? [] : [];
  const catalogue = useQuery({ ...gatewayCatalogueQuery, enabled: !line || shownIds.some((id) => !known.has(id)) });
  if (status.isPending) return line ? null : <SkeletonRows read={status} rows={1} />;
  if (status.isError) return <ErrorState compact title={t('regionalGateways.statusFailed')} error={status.error} onRetry={() => void status.refetch()} />;
  if (line && status.data.state !== 'unavailable' && (status.data.state !== 'attached'
    || status.data.attached_gateway_id === null || status.data.attached_gateway_id === status.data.source_primary_gateway_id)) {
    return diagnostics ? <ThreadGatewayDetails threadId={threadId} executionRevision={executionRevision} /> : null;
  }
  return <div className="flex min-w-0 items-start justify-between gap-2">
    <TunnelGateway status={status.data} gateways={catalogue.data?.gateways ?? []} />
    <span className="inline-flex shrink-0 items-center gap-1">
      <HelpHint term={t('regionalGateways.toolConnection')} what={t('regionalGateways.tunnelHelp')}
        guide={{ article: 'connect-a-machine', heading: 'tunnel-gateway' }} />
      <IconButton action="refresh" size="sm" label={t('regionalGateways.refresh')} pending={status.isFetching || catalogue.isFetching}
        onClick={() => { void status.refetch(); void catalogue.refetch(); }} />
    </span>
  </div>;
}

/** Environment thread lists read a pair on intent, avoiding a status request for every row. */
export function ThreadGatewayDetails({ threadId, executionRevision }: { threadId: string; executionRevision?: number | null }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return <div className="min-w-0 text-xs text-text-muted">
    <button type="button" aria-expanded={open} onClick={() => setOpen((held) => !held)}
      className="focus-inset inline-flex w-fit cursor-pointer items-center gap-1 rounded-sm hover:text-text">
      <ChevronRight className={cx('size-3.5 shrink-0 transition-transform', open && 'rotate-90')} aria-hidden />
      {t('regionalGateways.toolConnection')}
    </button>
    {open && <div className="min-w-0 pt-1"><ThreadGatewayStatus threadId={threadId} executionRevision={executionRevision} /></div>}
  </div>;
}

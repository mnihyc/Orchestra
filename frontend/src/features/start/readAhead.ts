/** The reads of the New thread dialog, asked at the press that opens it.
 *
 * The dialog is drawn some hundred milliseconds after the press, and its reads start only then. Asked here, they are
 * on their way while it is drawn, and the dialog's own reads (`useStartOptions`) find them pending or answered. This
 * module is kept apart from the dialog's so that the place that opens dialogs does not carry the dialog with it.
 */
import { client } from '@/api/client';
import { freshnessOf } from '@/api/freshness';
import { nodeKey } from '@/api/nodes';
import { meStateQuery } from '@/api/personal';
import { queryClient } from '@/api/query';
import { startOptionsQuery } from '@/api/start';
import type { Node } from '@/generated/api-types';

import { readLastSetup } from './lastSetup';

/**
 * Asks what the New thread dialog of `nodeId` asks first once it is drawn: the choice form, and in full the provider
 * it opens with or the person used last. `environment` and `provider` are what the dialog is opened with, where it is
 * given them. It names the reads exactly as the dialog does (`useStartOptions`), and asks nothing where it cannot:
 * a place the page has not read (the dialog reads it first, for the topic's default environment), or a whole form
 * the page already holds, from which the dialog is drawn at once.
 */
export function readStartOptionsAhead(nodeId: string, environment?: string, provider?: string): void {
  if (client.session.getState().status !== 'signed_in') return;
  const node = queryClient.getQueryData<Node>(nodeKey(nodeId));
  if (environment === undefined && node === undefined) return;
  const saved = queryClient.getQueryData<Record<string, unknown>>(meStateQuery.queryKey)?.thread_setup;
  const last = saved === undefined ? null : readLastSetup(JSON.stringify(saved));
  const seed = environment ?? (node?.kind === 'topic' ? node.default_environment_id : null) ?? (last?.place === nodeId ? last.picks.environment : null);
  if (queryClient.getQueryState(startOptionsQuery(nodeId, seed).queryKey)?.status === 'success') return;
  // The dialog takes a provider only together with an environment.
  const likely = (environment === undefined ? undefined : provider) ?? last?.picks.provider ?? null;
  // Each is asked with what the dialog's own read of it has (`useStartOptions`): the freshness of a status read, and
  // for a provider's full entry no second attempt. A refusal is the dialog's to show, when its own read meets it.
  const staleTime = freshnessOf('status');
  const refusedHere = () => undefined;
  void queryClient.query({ ...startOptionsQuery(nodeId, seed, undefined, undefined, { level: 'choice' }), staleTime }).catch(refusedHere);
  if (likely !== null) void queryClient.query({ ...startOptionsQuery(nodeId, seed, undefined, undefined, { level: 'full', providerId: likely }), staleTime, retry: false }).catch(refusedHere);
}

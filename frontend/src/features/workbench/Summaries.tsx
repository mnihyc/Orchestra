/** Small section summaries read existing thread and query data; they never fetch a second copy. */
import { useQuery } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';

import { processesQuery } from '@/api/processes';
import { changesAccountQuery, type ChangesAccount } from '@/api/workspace';
import { accountRows, accountTotals } from '@/features/inspector/changesAccount';
import { scopeCoverage } from '@/features/timeline/turnChanges';
import { useRouteThread, useThreadDoor } from '@/features/files/door';
import { useThreadPart, useThreadRow } from '@/realtime/stores/thread';

/** The files and lines the thread's turns changed, as the Changes view lists them: distinct files, tools' and commands'. */
export function changeTotals(account: ChangesAccount) {
  return accountTotals(accountRows(account.changes, account.observed));
}

export function ChangesSummary() {
  const { t } = useTranslation();
  const id = useRouteThread();
  const state = useThreadDoor(id);
  const door = state.kind === 'ready' ? state.access.door : { environmentId: '', threadId: null };
  const query = useQuery({ ...changesAccountQuery(door, false), enabled: false });
  const coverage = useThreadPart(id ?? '', (view) => scopeCoverage(view.turns.values()));
  if (state.kind !== 'ready' || !state.access.mayView || query.data === undefined) return null;
  const totals = changeTotals(query.data);
  if (totals.files === 0) return null;
  return <>{t(coverage === 'observed' ? 'workbench.summary.changes' : coverage === 'scoped' ? 'workbench.summary.changesKnown' : 'workbench.summary.changesReported', { count: totals.files, added: totals.added, removed: totals.removed })}</>;
}

export function PeopleSummary() {
  const { t } = useTranslation();
  const id = useRouteThread();
  const count = useThreadPart(id ?? '', (state) => state.presence.length);
  return id === null || count === 0 ? null : <>{t('workbench.summary.here', { count })}</>;
}

export function ProcessesSummary() {
  const { t } = useTranslation();
  const state = useThreadDoor(useRouteThread());
  const door = state.kind === 'ready' ? state.access.door : { environmentId: '', threadId: null };
  const query = useQuery({ ...processesQuery(door), enabled: false });
  const count = query.data?.processes.filter((process) => process.thread_id === door.threadId).length ?? 0;
  return state.kind !== 'ready' || !state.access.mayWatchProcesses || count === 0 ? null : <>{t('workbench.summary.processes', { count })}</>;
}

export function EnvironmentSummary() {
  const { t } = useTranslation();
  const environment = useThreadRow(useRouteThread() ?? '')?.environment;
  return environment === null || environment === undefined ? null : <>{t(`environments.status.${environment.status}`)}</>;
}

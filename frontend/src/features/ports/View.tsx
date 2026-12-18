/** The Ports workbench entry, registered only from the environment permission served beside a thread. */
import { useQuery } from '@tanstack/react-query';
import { ACTIONS } from '@/ui/actions';
import { type ComponentProps, Suspense, useEffect } from 'react';
import { useTranslation } from 'react-i18next';

import { environmentQuery } from '@/api/environments';
import { portsBrowser, showBrowserBeside } from '@/features/browser/View';
import { useRouteThread, useThreadDoor } from '@/features/files/door';
import { registerView } from '@/features/workbench/views';
import { ErrorState } from '@/ui/ErrorState';
import { SkeletonRows } from '@/ui/Skeleton';
import { StateLine } from '@/ui/StateLine';
import { refreshThread } from '@/realtime/live';
import { lazyPart } from '@/features/files/lazy';
import type { PortsPanel as Panel } from './Ports';

/** The panel (and what it brings: the guide's links, the network settings) is fetched when the view is first shown. */
const PortsPanel = lazyPart<ComponentProps<typeof Panel>>(() => import('./Ports').then((module) => ({ default: module.PortsPanel })));

export function PortsView() {
  const { t } = useTranslation();
  const thread = useRouteThread();
  const state = useThreadDoor(thread);
  const id = state.kind === 'ready' ? state.access.environment.id : null;
  const allowed = state.kind === 'ready' && state.access.thread.environment_permissions.includes('ports.view');
  const query = useQuery({ ...environmentQuery(id ?? ''), enabled: id !== null && allowed });
  if (state.kind === 'loading') return <StateLine compact role="status" className="px-3" title={t('ports.view.checking')} />;
  if (state.kind === 'error') return <ErrorState compact error={state.error} onRetry={thread === null ? undefined : () => refreshThread(thread)} />;
  if (state.kind === 'none') return <StateLine compact className="px-3" title={t(state.why === 'no_environment' ? 'ports.view.noEnvironment' : 'ports.view.noThread')} />;
  if (!allowed) return <StateLine compact role="status" className="px-3" title={t('ports.view.denied')} />;
  if (query.isPending) return <SkeletonRows read={query} rows={4} />;
  if (query.isError) return <ErrorState compact error={query.error} onRetry={() => void query.refetch()} />;
  return <div className="h-full overflow-auto"><Suspense fallback={<SkeletonRows read={query} rows={4} />}><PortsPanel environment={query.data} browser={portsBrowser(query.data, showBrowserBeside)} /></Suspense></div>;
}

/** Removing the served door removes its entry without granting anything from Thread View. */
export function usePortsRegistration(): void {
  useEffect(() => registerView({ name: 'ports', title: 'ports.title', about: 'ports.about', icon: ACTIONS.ports.Icon,
    screens: ['thread'], area: 'right', container: 'environment', order: 3, body: PortsView }), []);
}

/** The page of an environment that is not found says what it is, with the way back to the list. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type * as RouterModule from '@tanstack/react-router';
import { act, cleanup, screen } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type * as EnvironmentApi from '@/api/environments';
import { environmentKey } from '@/api/environments';
import { ApiError } from '@/api/client';
import { EnvironmentScreen } from '@/features/resources/environments/Environment';
import type { Environment } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { detailEnvironment } from './resource-detail-fixtures';
import { show } from './support';

const read = vi.hoisted(() => vi.fn<() => Promise<Environment>>());
vi.mock('@/api/environments', async (load) => {
  const actual = await load<typeof EnvironmentApi>();
  return { ...actual, environmentQuery: (id: string) => ({ queryKey: actual.environmentKey(id), queryFn: read, staleTime: Infinity }) };
});
vi.mock('@tanstack/react-router', async (loadRouter) => ({ ...await loadRouter<typeof RouterModule>(), useNavigate: () => vi.fn(),
  Link: ({ children, className, to }: { children: ReactNode; className?: string; to: string }) => <a href={to} className={className}>{children}</a> }));
vi.mock('@/features/resources/trail', () => ({ useResourceHeading: () => undefined }));
vi.mock('@/features/resources/environments/acts', () => ({ useEnvironmentActs: () => ({ page: () => ({ primary: null, edit: null, menu: [] }), keepAwake: () => null, dialogs: null }) }));
vi.mock('@/features/resources/environments/AgentReach', () => ({ AgentReach: () => null }));
vi.mock('@/features/resources/agents/ProgramBuild', () => ({ EnvironmentPrograms: () => null }));
vi.mock('@/features/help/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), useHelpOpener: () => vi.fn() }));
vi.mock('@/features/help/Hint', () => ({ Hint: () => null }));
vi.mock('@/shell/Page', async (load) => ({ ...await load<object>(), Page: ({ children }: { children: ReactNode }) => <main>{children}</main>, PageHeader: ({ title }: { title: ReactNode }) => <header><h1>{title}</h1></header> }));

const notFound = () => new ApiError({ type: 'orch:error:not_found', code: 'not_found', title: '', detail: '', status: 404, request_id: '' }, null);
const unavailable = () => new ApiError({ type: 'orch:error:internal', code: 'internal', title: '', detail: '', status: 503, request_id: '' }, null);
function draw() {
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const scene = () => <QueryClientProvider client={cache}><EnvironmentScreen environmentId={detailEnvironment.id} tab="overview" onTab={vi.fn()} /></QueryClientProvider>;
  const view = show(scene());
  return { cache, view, again: () => view.rerender(scene()) };
}
beforeEach(async () => { await setLocale('en'); vi.clearAllMocks(); });
afterEach(async () => { cleanup(); await setLocale('en'); });

it.each(['en', 'zh-CN'] as const)('names the environment it was reading as deleted, with the way back to the list (%s)', async (locale) => {
  await setLocale(locale);
  read.mockResolvedValueOnce(detailEnvironment);
  const { cache, again } = draw();
  expect(await screen.findByRole('heading', { name: detailEnvironment.name })).toBeVisible();
  // The environment's feed says it is gone: what the page held is taken away and the next read is refused.
  read.mockRejectedValue(notFound());
  act(() => { cache.removeQueries({ queryKey: environmentKey(detailEnvironment.id) }); });
  again();
  expect(await screen.findByText(i18n.t('environments.deleted', { name: detailEnvironment.name }))).toBeVisible();
  expect(screen.queryByText(i18n.t('environments.readFailed'))).not.toBeInTheDocument();
  const back = screen.getByRole('link', { name: i18n.t('screens.heading.back', { place: i18n.t('screens.environments.title') }) });
  expect(back).toHaveAttribute('href', '/resources/environments');
});

it('says that an environment never read here is deleted or not open to the person', async () => {
  read.mockRejectedValue(notFound());
  draw();
  expect(await screen.findByText(i18n.t('environments.gone'))).toBeVisible();
  expect(screen.getByRole('link', { name: i18n.t('screens.heading.back', { place: i18n.t('screens.environments.title') }) })).toHaveAttribute('href', '/resources/environments');
});

it('keeps saying that an environment could not be read when the read failed for another reason', async () => {
  read.mockRejectedValue(unavailable());
  draw();
  expect(await screen.findByText(i18n.t('environments.readFailed'))).toBeVisible();
  expect(screen.queryByText(i18n.t('environments.gone'))).not.toBeInTheDocument();
});

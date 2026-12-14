/** A model list that was never read is read once when its manager opens the Models tab, and only where that can work. */
import { act, cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { refreshProvider } from '@/api/resources';
import type * as ResourcesApi from '@/api/resources';
import { ProviderModels } from '@/features/resources/providers/Models';
import type { Provider } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { planProvider } from '../unit/provider-plan-fixtures';
import { show } from './support';

vi.mock('@/features/help/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), useHelpOpener: () => vi.fn() }));
vi.mock('@/features/help/Hint', () => ({ Hint: () => null }));
vi.mock('@/api/resources', async (load) => ({ ...await load<typeof ResourcesApi>(), refreshProvider: vi.fn() }));
afterEach(async () => { cleanup(); vi.useRealTimers(); vi.clearAllMocks(); await setLocale('en'); });

/** A key provider made with every default a minute ago: its key is set, its container runs, it lacks only a model. */
function fresh(patch: Partial<Provider> = {}): Provider {
  const provider = planProvider({ kind: 'api', key_set: true, status: 'needs_setup', models: [], upstreams: [{ protocol: 'openai-chat', base_url: 'https://openrouter.ai/api/v1', options: {} }], ...patch });
  provider.facts.models_count = null;
  provider.facts.field_times = {};
  provider.facts_state.models = patch.facts_state?.models ?? 'not_read_yet';
  return provider;
}

it.each(['en', 'zh-CN'] as const)('reads a never-read list once, saying that it is being read, in %s', async (locale) => {
  await setLocale(locale);
  vi.mocked(refreshProvider).mockImplementation(() => new Promise<Provider>(() => { /* never answers: the read stays pending */ }));
  const provider = fresh();
  const view = show(<ProviderModels provider={provider} manage />);
  await waitFor(() => expect(refreshProvider).toHaveBeenCalledExactlyOnceWith(provider.id));
  expect(await screen.findByText(i18n.t('providerDetails.models.reading'))).toBeVisible();
  expect(screen.queryByText(i18n.t('providerDetails.models.notRead'))).not.toBeInTheDocument();
  view.rerender(<ProviderModels provider={{ ...provider, revision: provider.revision + 1 }} manage />);
  expect(refreshProvider).toHaveBeenCalledOnce();
});

it('goes on saying that the list is being read after the request answered, until the list or the wait arrives', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const provider = fresh();
  // The server answers as soon as the facts are read; the list is read on and comes by itself.
  vi.mocked(refreshProvider).mockResolvedValue(provider);
  const view = show(<ProviderModels provider={provider} manage />);
  await waitFor(() => expect(refreshProvider).toHaveBeenCalledOnce());
  await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
  expect(screen.getByText(i18n.t('providerDetails.models.reading'))).toBeVisible();
  // Refresh is busy only while the request is: it can be pressed again; and nothing on the screen stays marked busy.
  expect(screen.getByRole('button', { name: i18n.t('providers.overview.refresh') })).not.toHaveAttribute('aria-busy', 'true');
  expect(document.querySelector('[aria-busy="true"]')).toBeNull();
  // The list arrives: its time changes, and the page says what the source reported.
  const told = structuredClone(provider);
  told.facts_state.models = 'empty';
  told.facts.field_times.models = '2026-12-07T18:50:00Z';
  view.rerender(<ProviderModels provider={told} manage />);
  expect(await screen.findByText(i18n.t('providerDetails.models.empty'))).toBeVisible();
  expect(screen.queryByText(i18n.t('providerDetails.models.reading'))).not.toBeInTheDocument();
});

it('says "not read yet" again when nothing came back within the wait', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const provider = fresh();
  vi.mocked(refreshProvider).mockResolvedValue(provider);
  show(<ProviderModels provider={provider} manage />);
  await waitFor(() => expect(refreshProvider).toHaveBeenCalledOnce());
  await act(async () => { await vi.advanceTimersByTimeAsync(89_000); });
  expect(screen.getByText(i18n.t('providerDetails.models.reading'))).toBeVisible();
  await act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
  expect(screen.getByText(i18n.t('providerDetails.models.notRead'))).toBeVisible();
  expect(refreshProvider).toHaveBeenCalledOnce();
});

it('leaves a provider that still needs its key, or whose container is not up, as it is', async () => {
  const keyless = show(<ProviderModels provider={fresh({ key_set: false })} manage />);
  expect(await screen.findByText(i18n.t('providerDetails.models.notRead'))).toBeVisible();
  keyless.unmount();
  const made = fresh();
  const runtime = { ...(planProvider({ kind: 'api' }).runtime ?? {}), state: 'creating' } as NonNullable<Provider['runtime']>;
  show(<ProviderModels provider={{ ...made, runtime }} manage />);
  expect(await screen.findByText(i18n.t('providerDetails.models.notRead'))).toBeVisible();
  expect(refreshProvider).not.toHaveBeenCalled();
});

it('leaves a provider that is ready alone: it has its models, and nothing needs reading for it', async () => {
  show(<ProviderModels provider={fresh({ status: 'ready' })} manage />);
  expect(await screen.findByText(i18n.t('providerDetails.models.notRead'))).toBeVisible();
  expect(refreshProvider).not.toHaveBeenCalled();
});

it('asks nothing of a list that was read', async () => {
  const provider = fresh();
  provider.facts_state.models = 'empty';
  show(<ProviderModels provider={provider} manage />);
  expect(await screen.findByText(i18n.t('providerDetails.models.empty'))).toBeVisible();
  expect(refreshProvider).not.toHaveBeenCalled();
});

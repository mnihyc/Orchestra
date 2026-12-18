/** Two rows of the model list that hold one model name are told apart by their provider, in the row's own words; a name that stands once stays as it is. */
import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';

import { ProviderModelChip, providerModelsOf } from '@/features/composer/ProviderModelChip';
import type { ModelRecents } from '@/generated/api-types';
import { i18n } from '@/i18n';
import { model, options, provider } from '../unit/start-fixtures';
import { show } from './support';

const history = vi.hoisted(() => ({ value: undefined as ModelRecents | undefined }));
vi.mock('@/features/models/history', async (load) => ({ ...await load<object>(),
  useModelHistory: () => ({ history: history.value, read: { isFetching: false }, remember: vi.fn() }) }));

function renderList(): void {
  const listed = options({ providers: [
    { ...provider('own', { models: [model('haiku-5-5'), model('opus')] }), provider: { ...provider('own').provider, name: 'Claude Code', address: 'own9-big' } },
    { ...provider('other', { models: [model('haiku-5-5'), model('sonnet')] }), provider: { ...provider('other').provider, name: 'Claude Code', address: 'own9-small' } },
  ] });
  show(<ProviderModelChip what="Model" searchLabel="Find" providers={providerModelsOf(listed)} current={{ provider: 'own', model: 'opus' }} name="opus" onModel={vi.fn()} />);
}

it('carries the provider in the main text of every recent row whose model name stands twice', async () => {
  history.value = { recent_count: 2, recent: [{ provider_id: 'own', model_name: 'haiku-5-5' }, { provider_id: 'other', model_name: 'haiku-5-5' }] };
  renderList();
  await userEvent.click(screen.getByRole('button', { name: /Model/u }));
  const rows = await screen.findAllByRole('menuitemradio', { name: new RegExp(`HAIKU-5-5${i18n.t('resourceFacts.separator')}`, 'u') });
  expect(rows).toHaveLength(2);
  expect(rows[0]).toHaveAccessibleName(/own9-big/u);
  expect(rows[1]).toHaveAccessibleName(/own9-small/u);
  // A model name that stands once keeps its own words.
  expect(screen.getByRole('menuitemradio', { name: /SONNET/u })).not.toHaveAccessibleName(/own9/u);
});

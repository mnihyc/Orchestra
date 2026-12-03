/** A remembered choice is quiet beside its control; only its exception stands there, named by the control. */
import { act, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import { client } from '@/api/client';
import { requestReader } from '@/lib/readAttempts';
import { bindDeviceChoice, type DeviceChoiceObservation } from '@/lib/viewChoiceFacts';
import { i18n } from '@/i18n';
import { SegmentedControl } from '@/ui/SegmentedControl';
import { Tabs } from '@/ui/Tabs';
import { show } from './support';

const receipt = (over: Partial<DeviceChoiceObservation>): DeviceChoiceObservation => ({
  reader: requestReader('quiet-reader', 1), scope: { kind: 'page', key: 'view', thing: 'quiet-choice' },
  chosen: 'tree', effective: 'tree', saved: 'tree', origin: 'item',
  saved_choice_availability: 'available', read_result: 'available', write_result: 'saved', ...over,
});

function controls(over: Partial<DeviceChoiceObservation>) {
  const arrange = bindDeviceChoice(vi.fn<(value: string) => void>(), receipt(over));
  const tab = bindDeviceChoice(vi.fn<(value: string) => void>(), receipt({ ...over, chosen: 'work', effective: 'work', saved: 'work' }));
  return <>
    <SegmentedControl label="Arrangement" value="tree" onValueChange={arrange} segments={[{ value: 'tree', label: 'Tree' }, { value: 'recent', label: 'Recent' }]} />
    <Tabs label="Sections" value="work" onValueChange={tab} tabs={[{ value: 'work', label: 'Work', panel: <p>Work panel</p> }, { value: 'activity', label: 'Activity', panel: <p>Activity panel</p> }]} />
  </>;
}

async function withReader(run: () => Promise<void>) {
  const original = client.session.getState();
  act(() => client.session.setState({ status: 'signed_in', userId: 'quiet-reader', readerVersion: 1 }));
  try { await run(); } finally { act(() => client.session.setState(original)); }
}

it('adds no button beside remembered choices that were read and saved as usual', async () => {
  await withReader(async () => {
    const page = show(controls({}));
    expect(screen.getByRole('radiogroup', { name: 'Arrangement' })).toBeVisible();
    expect(screen.getByRole('tablist', { name: 'Sections' })).toBeVisible();
    expect(screen.queryByRole('button', { name: /Details/ })).toBeNull();
    expect(page.container.querySelector('[data-fact-disclosure-fragment]')).toBeNull();
    expect(page.container.querySelector('[data-navigation-strip="tabs"] > span:empty')).toBeNull();
  });
});

it('says a choice that could not be saved beside each control, with details named by the control', async () => {
  await withReader(async () => {
    show(controls({ write_result: 'failed' }));
    expect(screen.getAllByText(i18n.t('clientFacts.device.notSaved'))).toHaveLength(2);
    const names = screen.getAllByRole('button', { name: /^Details: / }).map((button) => button.getAttribute('aria-label') ?? button.textContent);
    expect(names).toEqual(['Details: Arrangement', 'Details: Sections']);
    await userEvent.click(screen.getByRole('button', { name: 'Details: Arrangement' }));
    const facts = await screen.findByRole('dialog', { name: 'Details: Arrangement' });
    expect(facts).toHaveTextContent(i18n.t('clientFacts.device.saves.failed'));
    expect(facts).toHaveTextContent('Tree');
  });
});

it('says a saved choice that is no longer offered, and falls back quietly otherwise', async () => {
  await withReader(async () => {
    show(controls({ saved: 'gone', origin: 'default', saved_choice_availability: 'unavailable' }));
    expect(screen.getAllByText(i18n.t('clientFacts.device.unavailableChoice')).length).toBeGreaterThan(0);
    expect(screen.getByRole('button', { name: 'Details: Arrangement' })).toBeVisible();
  });
});

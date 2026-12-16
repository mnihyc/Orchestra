/** Tab navigation keeps the complete keyboard/panel contract and external focus, and every tab in view. */
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, expect, it } from 'vitest';
import { Tabs } from '@/ui/Tabs';
import { show } from './support';

afterEach(cleanup);
function Example({ navigation = true }: { navigation?: boolean }) {
  const [value, setValue] = useState('first');
  return <><button onClick={() => setValue('last')}>External last panel</button><Tabs navigation={navigation} label="Complete tabs" value={value} onValueChange={setValue} tabs={[
    { value: 'first', label: 'First', panel: <p>First content</p> },
    { value: 'blocked', label: 'Unavailable', disabled: true, panel: <p>Unavailable content</p> },
    { value: 'middle', label: 'Middle', panel: <p>Middle content</p> },
    { value: 'last', label: 'Last', panel: <p>Last content</p> },
  ]} /></>;
}
it('includes every enabled tab in arrows and Home/End with the right labelled panel', async () => {
  show(<Example />); const user = userEvent.setup();
  await user.click(screen.getByRole('tab', { name: 'First' })); await user.keyboard('{ArrowRight}');
  await waitFor(() => expect(screen.getByRole('tab', { name: 'Middle' })).toHaveFocus());
  expect(screen.getByRole('tab', { name: 'Unavailable' })).toBeDisabled();
  expect(screen.getByRole('tabpanel', { name: 'Middle' })).toHaveTextContent('Middle content');
  await user.keyboard('{End}'); await waitFor(() => expect(screen.getByRole('tab', { name: 'Last' })).toHaveFocus());
  expect(screen.getByRole('tabpanel', { name: 'Last' })).toHaveTextContent('Last content');
  await user.keyboard('{Home}'); await waitFor(() => expect(screen.getByRole('tab', { name: 'First' })).toHaveFocus());
  expect(screen.getAllByRole('tab', { selected: true })).toHaveLength(1);
});
it('reveals externally chosen content without stealing focus', async () => {
  show(<Example />); const control = screen.getByRole('button', { name: 'External last panel' });
  await userEvent.click(control); expect(control).toHaveFocus();
  expect(screen.getByRole('tab', { name: 'Last' })).toHaveAttribute('aria-selected', 'true');
  expect(screen.getByRole('tabpanel', { name: 'Last' })).toHaveTextContent('Last content');
});
it('keeps externally owned navigation hidden and gives the panel its own region name', () => {
  show(<Example navigation={false} />); expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
  expect(screen.getByRole('region', { name: 'First' })).toHaveTextContent('First content');
});

function PageTabs() {
  const [value, setValue] = useState('overview');
  return <Tabs label="Topic sections" value={value} onValueChange={setValue} tabs={[
    { value: 'overview', label: 'Overview', panel: <p>Overview content</p> },
    { value: 'threads', label: 'Threads', count: 3, panel: <p>Threads content</p> },
    { value: 'environments', label: 'Environments', count: 1, panel: <p>Environments content</p> },
    { value: 'documents', label: 'Documents', panel: <p>Documents content</p> },
    { value: 'settings', label: 'Settings', panel: <p>Settings content</p> },
  ]} />;
}
/** Nothing is laid out here, so the room is taken away as a narrow page does: the row reports 320 px and each tab 100 px. */
async function inNarrowRow(check: () => Promise<void>) {
  const width = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth');
  const room = Object.getOwnPropertyDescriptor(Element.prototype, 'clientWidth');
  Object.defineProperty(HTMLElement.prototype, 'offsetWidth', { configurable: true, get(this: HTMLElement) { return this.matches('[data-tab-value]') ? 100 : 0; } });
  Object.defineProperty(Element.prototype, 'clientWidth', { configurable: true, get(this: Element) { return this.matches('[data-navigation-strip]') ? 320 : 0; } });
  try {
    await check();
  } finally {
    if (width !== undefined) Object.defineProperty(HTMLElement.prototype, 'offsetWidth', width);
    if (room !== undefined) Object.defineProperty(Element.prototype, 'clientWidth', room);
  }
}

it('keeps every tab of a page in view where the room is narrow: the row wraps, and no tab waits behind a menu', async () => {
  await inNarrowRow(async () => {
    show(<PageTabs />); const user = userEvent.setup();
    const list = screen.getByRole('tablist', { name: 'Topic sections' });
    // Five tabs of 100 px in 320 px: all of them stay tabs a person sees, on rows the list wraps onto.
    for (const name of [/^Overview/u, /^Threads/u, /^Environments/u, /^Documents/u, /^Settings/u]) expect(screen.getByRole('tab', { name })).toBeVisible();
    expect(screen.getAllByRole('tab', { hidden: true })).toHaveLength(5);
    expect(list).toHaveClass('flex-wrap');
    // The strip holds its tabs and nothing else to press: no More, no menu.
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    // The keys go through all of them, whichever row a tab stands on.
    await user.click(screen.getByRole('tab', { name: /^Threads/u })); await user.keyboard('{ArrowRight}');
    await waitFor(() => expect(screen.getByRole('tab', { name: /^Environments/u })).toHaveFocus());
    expect(screen.getByRole('tab', { name: /^Environments/u })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tabpanel', { name: /^Environments/u })).toHaveTextContent('Environments content');
    await user.keyboard('{End}'); await waitFor(() => expect(screen.getByRole('tab', { name: /^Settings/u })).toHaveFocus());
    expect(screen.getByRole('tabpanel', { name: /^Settings/u })).toHaveTextContent('Settings content');
    await user.keyboard('{Home}'); await waitFor(() => expect(screen.getByRole('tab', { name: /^Overview/u })).toHaveFocus());
    await user.keyboard('{ArrowLeft}'); await waitFor(() => expect(screen.getByRole('tab', { name: /^Settings/u })).toHaveFocus());
    expect(screen.getAllByRole('tab', { selected: true })).toHaveLength(1);
    for (const name of [/^Overview/u, /^Threads/u, /^Environments/u, /^Documents/u, /^Settings/u]) expect(screen.getByRole('tab', { name })).toBeVisible();
  });
});

function StripTabs() {
  const [value, setValue] = useState('overview');
  return <Tabs strip label="Many names" value={value} onValueChange={setValue} tabs={[
    { value: 'overview', label: 'Overview', panel: <p>Overview content</p> },
    { value: 'threads', label: 'Threads', panel: <p>Threads content</p> },
    { value: 'environments', label: 'Environments', panel: <p>Environments content</p> },
    { value: 'settings', label: 'Settings', panel: <p>Settings content</p> },
  ]} />;
}

it('keeps the names of a strip on one row that scrolls, every tab still reached by the keys and in the tab list', async () => {
  show(<StripTabs />); const user = userEvent.setup();
  const list = screen.getByRole('tablist', { name: 'Many names' });
  expect(list).toHaveClass('flex-nowrap', 'overflow-x-auto');
  expect(list).not.toHaveClass('flex-wrap');
  // Each name keeps its own width and does not break onto a second line inside its tab.
  for (const tab of screen.getAllByRole('tab')) expect(tab).toHaveClass('shrink-0', 'whitespace-nowrap');
  await user.click(screen.getByRole('tab', { name: 'Overview' })); await user.keyboard('{End}');
  await waitFor(() => expect(screen.getByRole('tab', { name: 'Settings' })).toHaveFocus());
  expect(screen.getByRole('tabpanel', { name: 'Settings' })).toHaveTextContent('Settings content');
});

it('brings the chosen name of a strip into view without moving anything else', async () => {
  const scrolls: { left: number }[] = [];
  const own = (name: string) => Object.getOwnPropertyDescriptor(Element.prototype, name);
  const before = ['scrollWidth', 'clientWidth', 'getBoundingClientRect', 'scrollTo'].map((name) => [name, own(name)] as const);
  const isStrip = (element: Element) => element.getAttribute('role') === 'tablist';
  // Nothing is laid out here: the strip is 200 px wide, holds 400 px of names, and the last of them lies beyond its end.
  Object.defineProperty(Element.prototype, 'scrollWidth', { configurable: true, get(this: Element) { return isStrip(this) ? 400 : 0; } });
  Object.defineProperty(Element.prototype, 'clientWidth', { configurable: true, get(this: Element) { return isStrip(this) ? 200 : 0; } });
  Object.defineProperty(Element.prototype, 'getBoundingClientRect', { configurable: true, value(this: Element) {
    const left = isStrip(this) ? 0 : this.getAttribute('data-tab-value') === 'settings' ? 300 : 0;
    const width = isStrip(this) ? 200 : 100;
    return { left, right: left + width, top: 0, bottom: 20, width, height: 20, x: left, y: 0, toJSON: () => ({}) };
  } });
  Object.defineProperty(Element.prototype, 'scrollTo', { configurable: true, value(options?: ScrollToOptions) { scrolls.push({ left: options?.left ?? 0 }); } });
  try {
    show(<Tabs strip label="Many names" value="settings" onValueChange={() => undefined} tabs={[
      { value: 'overview', label: 'Overview', panel: <p>Overview content</p> },
      { value: 'settings', label: 'Settings', panel: <p>Settings content</p> },
    ]} />);
    await waitFor(() => expect(scrolls).toEqual([{ left: 200 }]));
  } finally {
    for (const [name, descriptor] of before) {
      if (descriptor === undefined) Reflect.deleteProperty(Element.prototype, name);
      else Object.defineProperty(Element.prototype, name, descriptor);
    }
  }
});

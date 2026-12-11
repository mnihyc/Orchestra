/** A phone's side sheet is restored only when the same document is loaded again; an address or a first narrow layout after a wide one starts closed. */
import { cleanup } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { client } from '@/api/client';
import { readViewChoice, writeViewChoice } from '@/lib/viewChoices';
import { show } from './support';
import { useNarrowWorkbench } from '@/features/workbench/NarrowViews';
import { forgetSheetStart, noteWideLayout } from '@/features/workbench/phoneSheets';
import { makeContainer } from '@/features/workbench/layout';
import { useWorkbench } from '@/features/workbench/store';

vi.mock('@/features/navigation/area', () => ({ useAreaNavigation: () => null }));
const user = 'narrow-sheet-reader';
const before = client.session.getState();
beforeEach(() => {
  client.session.setState({ status: 'signed_in', userId: user, readerVersion: (before.readerVersion ?? 0) + 1 });
  writeViewChoice(user, 'global', 'mobileContainer', 'conversation');
  writeViewChoice(user, 'global', 'mobileView', 'chat');
  forgetSheetStart();
});
afterEach(() => {
  cleanup(); vi.restoreAllMocks();
  for (const key of ['mobileContainer', 'mobileView']) localStorage.removeItem(`orch.${user}.choices.global.${key}`);
  client.session.setState(before);
});
const loadedAs = (type: string) => vi.spyOn(performance, 'getEntriesByType').mockReturnValue([{ type } as unknown as PerformanceEntry]);
function Phone() { useNarrowWorkbench(); return null; }
const narrowLayout = () => show(<Phone />);
const saved = () => [readViewChoice(user, 'global', 'mobileContainer', ''), readViewChoice(user, 'global', 'mobileView', '')];

it.each(['reload', 'back_forward'])('keeps the open sheet when the same document is loaded again by %s', (type) => {
  loadedAs(type);
  narrowLayout();
  expect(saved()).toEqual(['conversation', 'chat']);
});

it('starts a page opened by its address with every sheet closed and saves the closed value', () => {
  loadedAs('navigate');
  narrowLayout();
  expect(saved()).toEqual(['', '']);
});

it('closes the sheet of the first narrow layout after a wide one, even in a reloaded document, and then leaves later ones alone', () => {
  loadedAs('reload');
  noteWideLayout();
  const first = narrowLayout();
  expect(saved()).toEqual(['', '']);
  first.unmount();
  writeViewChoice(user, 'global', 'mobileContainer', 'team');
  narrowLayout();
  expect(saved()[0]).toBe('team');
});

it('keeps an open Ask in front through a live resize from a wide layout, and only through that', () => {
  writeViewChoice(user, 'global', 'mobileContainer', 'ask');
  writeViewChoice(user, 'global', 'mobileView', '');
  loadedAs('reload');
  noteWideLayout();
  const resized = narrowLayout();
  expect(saved()[0]).toBe('ask');
  resized.unmount();
  // A page opened by its address starts closed, Ask with the rest.
  forgetSheetStart();
  loadedAs('navigate');
  narrowLayout();
  expect(saved()).toEqual(['', '']);
});

it('lets the shell read go on when a restored sheet covers the page that would have been drawn first', () => {
  const shown = vi.fn(), held = useWorkbench.getState().layout;
  useWorkbench.setState({ layout: { ...held, right: { ...held.right, containers: [makeContainer('team', [{ id: 'team-chat', view: 'chat' }])] } } });
  (window as Window & { __orchStartupReads?: unknown }).__orchStartupReads = { contentShown: shown };
  try {
    loadedAs('reload');
    writeViewChoice(user, 'global', 'mobileContainer', 'team');
    narrowLayout();
    expect(saved()[0]).toBe('team');
    expect(shown).toHaveBeenCalled();
  } finally { useWorkbench.setState({ layout: held }); delete (window as Window & { __orchStartupReads?: unknown }).__orchStartupReads; }
});

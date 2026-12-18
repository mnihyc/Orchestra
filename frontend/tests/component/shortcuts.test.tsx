/** A shortcut names its target as its reader may see it and leads there, says when it does not open, and moves or removes only itself; "Add shortcut…" keeps one in the place chosen. */
import { QueryClient, useInfiniteQuery } from '@tanstack/react-query';
import { act, cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type * as Shortcuts from '@/api/shortcuts';
import { sayDeleted, shortcutsKey, shortcutsOfPlaceQuery } from '@/api/shortcuts';
import type { PersonalTarget, Shortcut } from '@/generated/api-types';
import { ShortcutLink, ShortcutMenuButton } from '@/features/navigation/shortcuts';
import { useDialogState } from '@/features/navigation/NodeDialogs';
import { AddShortcutDialog } from '@/features/navigation/ShortcutDialog';
import type { PickedPlace, PlacePickerProps } from '@/features/settings/PlacePicker';
import { i18n, setLocale } from '@/i18n';
import { treeWriter } from '@/realtime/stores/tree';
import { treeNode } from '../doubles/tree-node';
import { show } from './support';

const calls = vi.hoisted(() => ({
  keep: vi.fn<(nodeId: string, target: PersonalTarget) => Promise<Shortcut>>(),
  remove: vi.fn<(id: string) => Promise<void>>(),
  move: vi.fn<(id: string, nodeId: string | null) => Promise<Shortcut>>(),
}));
vi.mock('@/api/shortcuts', async (original) => ({ ...await original<typeof Shortcuts>(), keepShortcut: calls.keep, removeShortcut: calls.remove, moveShortcut: calls.move }));
/** The place picker chooses by its own reads; here it is one button that chooses the place Web / Plans. */
const plans: PickedPlace = { id: 'plans', kind: 'topic', color: null, folder: false, path: 'Acme / Web / Plans' };
vi.mock('@/features/settings/PlacePicker', () => ({
  PlacePicker: ({ label, onChange }: PlacePickerProps) => <button type="button" onClick={() => onChange(plans)}>{label}</button>,
}));

const shortcut = (more: Partial<Shortcut> = {}): Shortcut => ({
  id: 'kept',
  node_id: 'web',
  target: { kind: 'document', id: 'plan' },
  position: '1',
  state: 'open',
  item: { name: 'Launch plan', path: [{ id: 'acme', kind: 'org', name: 'Acme', redacted: false }], org_id: 'acme', archived: false, color: null },
  org_id: null,
  view: null,
  ...more,
});

beforeEach(() => {
  vi.clearAllMocks();
  calls.keep.mockResolvedValue(shortcut({ node_id: 'plans' }));
  calls.remove.mockResolvedValue(undefined);
  calls.move.mockResolvedValue(shortcut());
});
afterEach(async () => { cleanup(); await setLocale('en'); });

it.each(['en', 'zh-CN'] as const)('names an open target and leads to it, with the arrow that says it is a shortcut, in %s', async (locale) => {
  await setLocale(locale);
  show(<ShortcutLink shortcut={shortcut()} className="row" />);
  const link = screen.getByRole('link', { name: /Launch plan/ });
  expect(link).toHaveAttribute('href', '/doc/plan');
  expect(link).toHaveAttribute('draggable', 'true');
  expect(link.querySelector('[data-shortcut-icon="document"]')?.children).toHaveLength(2);
});

it.each(['en', 'zh-CN'] as const)('says nothing of a target that does not open, and leads nowhere, in %s', async (locale) => {
  await setLocale(locale);
  const { rerender } = show(<ShortcutLink shortcut={shortcut({ state: 'unavailable', item: null })} className="row" />);
  expect(screen.getByText(i18n.t('shortcuts.state.unavailable'))).toBeVisible();
  expect(screen.queryByRole('link')).not.toBeInTheDocument();
  expect(document.body.textContent).not.toContain('Launch plan');
  rerender(<ShortcutLink shortcut={shortcut({ state: 'deleted', item: null })} className="row" />);
  expect(screen.getByText(i18n.t('shortcuts.state.deleted'))).toBeVisible();
  expect(screen.queryByRole('link')).not.toBeInTheDocument();
});

it.each(['en', 'zh-CN'] as const)('names a deleted target by its last name, marked deleted, where its reader may know it, in %s', async (locale) => {
  // The server gives the name a deleted target had only to a reader who would find it by that name in its trash; the
  // row says it with the mark, and still opens nothing.
  await setLocale(locale);
  show(<ShortcutLink shortcut={shortcut({ state: 'deleted', item: null, last_name: 'Launch plan' })} className="row" />);
  const row = document.querySelector('[data-shortcut="kept"]');
  expect(screen.getByText('Launch plan')).toBeVisible();
  expect(row?.querySelector('[data-shortcut-mark]')).toHaveTextContent(i18n.t('shortcuts.state.deleted'));
  expect(row).toHaveAttribute('title', i18n.t('shortcuts.state.deletedNamed', { name: 'Launch plan' }));
  expect(screen.queryByRole('link')).not.toBeInTheDocument();
  // A name is never told for a target that is only unavailable to its reader, whatever is held.
  cleanup();
  show(<ShortcutLink shortcut={shortcut({ state: 'unavailable', item: null, last_name: 'Launch plan' })} className="row" />);
  expect(document.body.textContent).not.toContain('Launch plan');
  expect(screen.getByText(i18n.t('shortcuts.state.unavailable'))).toBeVisible();
});

it.each(['en', 'zh-CN'] as const)('says a thread it points to was deleted as soon as the tree has it so, by the name it had, without a reload, in %s', async (locale) => {
  await setLocale(locale);
  const thread = treeNode({ id: 'live-thread', kind: 'thread', parent_id: 'org', name: 'Release notes', tree_seq: 4 });
  treeWriter.reset('org', [treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: 1 }), thread], 4);
  try {
    show(<ShortcutLink shortcut={shortcut({ target: { kind: 'thread', id: 'live-thread' }, item: { ...shortcut().item!, name: 'Release notes' } })} className="row" />);
    expect(screen.getByRole('link', { name: /Release notes/u })).toHaveAttribute('href', '/thread/live-thread');
    // Its deletion arrives as the tree's row (the act's answer, or another person's deletion on the live feed).
    act(() => treeWriter.apply('org', [{ ...thread, deleted: true, tree_seq: 5 }], 5));
    const row = document.querySelector('[data-shortcut="kept"]');
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
    expect(screen.getByText('Release notes')).toBeVisible();
    expect(row?.querySelector('[data-shortcut-mark]')).toHaveTextContent(i18n.t('shortcuts.state.deleted'));
    // Brought back, it opens again.
    act(() => treeWriter.apply('org', [{ ...thread, tree_seq: 6 }], 6));
    expect(screen.getByRole('link', { name: /Release notes/u })).toBeVisible();
  } finally {
    treeWriter.clear();
  }
});

/** The shortcuts a place keeps, as the left bar shows them from the list it read. */
function Kept({ placeId }: { placeId: string }) {
  const { data } = useInfiniteQuery({ ...shortcutsOfPlaceQuery(placeId), enabled: false });
  return <>{data?.pages.flatMap((page) => page.items).map((one) => <ShortcutLink key={one.id} shortcut={one} className="row" />)}</>;
}

it.each(['en', 'zh-CN'] as const)('keeps saying a thread the reader deleted was deleted after the tree lets its row go, before the list is read again, in %s', async (locale) => {
  await setLocale(locale);
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: 1 });
  const thread = treeNode({ id: 'live-thread', kind: 'thread', parent_id: 'org', name: 'Release notes', tree_seq: 4 });
  treeWriter.branch('org', 'org', [thread], 4, [], [org]);
  const kept = shortcut({ target: { kind: 'thread', id: 'live-thread' }, item: { ...shortcut().item!, name: 'Release notes' } });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(shortcutsKey('web'), { pages: [{ items: [kept], next_cursor: null }], pageParams: [null] });
  client.setQueryData(['favorites'], [{ ...kept, id: 'starred', node_id: null }]);
  try {
    show(<Kept placeId="web" />, client);
    expect(screen.getByRole('link', { name: /Release notes/u })).toHaveAttribute('href', '/thread/live-thread');
    // The deletion's answer: the tree drops the row and the shortcuts held to it say so, as the live connection's follower does.
    // The list's own news reaches its readers on the next turn, as in the page, where the tree's next read comes much later.
    await act(async () => {
      sayDeleted(client, new Set(['live-thread', ...treeWriter.drop('live-thread')]));
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    const row = () => document.querySelector('[data-shortcut="kept"]');
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
    expect(row()?.querySelector('[data-shortcut-mark]')).toHaveTextContent(i18n.t('shortcuts.state.deleted'));
    // Its parent's page read again no longer has the row; the list of shortcuts has not answered yet. Nothing opens it again.
    act(() => treeWriter.branch('org', 'org', [], 5, [], [org]));
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
    expect(screen.getByText('Release notes')).toBeVisible();
    expect(row()?.querySelector('[data-shortcut-mark]')).toHaveTextContent(i18n.t('shortcuts.state.deleted'));
    // Starred says it too; what was already deleted or is not open to the reader is left as the server said it.
    expect(client.getQueryData<Shortcut[]>(['favorites'])?.[0]).toMatchObject({ state: 'deleted', last_name: 'Release notes' });
    const before = client.getQueryData(shortcutsKey('web'));
    sayDeleted(client, new Set(['live-thread']));
    expect(client.getQueryData(shortcutsKey('web'))).toBe(before);
  } finally {
    treeWriter.clear();
  }
});

it('moves or removes the shortcut and never its target; one of the person\'s own is unstarred', async () => {
  const user = userEvent.setup();
  const { unmount } = show(<ShortcutMenuButton shortcut={shortcut()} />);
  await user.click(screen.getByRole('button', { name: i18n.t('places.menu.more', { name: 'Launch plan' }) }));
  expect(screen.getAllByRole('menuitem')).toHaveLength(4);
  for (const name of [i18n.t('places.menu.open'), i18n.t('shortcuts.move'), i18n.t('shortcuts.remove')]) expect(screen.getByRole('menuitem', { name })).toBeVisible();
  await user.click(screen.getByRole('menuitem', { name: i18n.t('shortcuts.remove') }));
  await waitFor(() => expect(calls.remove).toHaveBeenCalledWith('kept'));
  expect(await screen.findByText(i18n.t('shortcuts.removed', { name: 'Launch plan' }))).toBeVisible();
  unmount();

  show(<ShortcutMenuButton shortcut={shortcut({ node_id: null })} />);
  await user.click(screen.getByRole('button', { name: i18n.t('places.menu.more', { name: 'Launch plan' }) }));
  await user.click(screen.getByRole('menuitem', { name: i18n.t('shortcuts.move') }));
  expect(useDialogState.getState().current).toMatchObject({ type: 'move-shortcut', name: 'Launch plan' });
  await user.click(screen.getByRole('button', { name: i18n.t('places.menu.more', { name: 'Launch plan' }) }));
  expect(screen.getByRole('menuitem', { name: i18n.t('places.star.unstar') })).toBeVisible();
  expect(screen.queryByRole('menuitem', { name: i18n.t('shortcuts.remove') })).not.toBeInTheDocument();
});

it.each(['en', 'zh-CN'] as const)('keeps a shortcut in the place chosen, says where, and undoes it in %s', async (locale) => {
  await setLocale(locale);
  const user = userEvent.setup();
  const onClose = vi.fn();
  // Notices wait while a dialog is open: the dialog closes as the person's own act ends, and its notice shows then.
  function Asked() {
    const [open, setOpen] = useState(true);
    return <AddShortcutDialog target={{ kind: 'document', id: 'plan', name: 'Launch plan' }} open={open} onClose={() => { onClose(); setOpen(false); }} />;
  }
  show(<Asked />);
  expect(screen.getByRole('dialog', { name: i18n.t('shortcuts.addTitle', { name: 'Launch plan' }) })).toBeVisible();
  const add = screen.getByRole('button', { name: i18n.t('shortcuts.addSubmit') });
  expect(add).toBeDisabled();
  await user.click(screen.getByRole('button', { name: i18n.t('shortcuts.where') }));
  await user.click(add);
  await waitFor(() => expect(calls.keep).toHaveBeenCalledWith('plans', { kind: 'document', id: 'plan' }));
  expect(onClose).toHaveBeenCalled();
  expect(await screen.findByText(i18n.t('shortcuts.added', { name: 'Launch plan', place: 'Plans' }))).toBeVisible();
  await user.click(screen.getByRole('button', { name: i18n.t('places.toast.undo') }));
  await waitFor(() => expect(calls.remove).toHaveBeenCalledWith('kept'));
});

/** Review chooses the existing review layout panel rather than adding a second changes reader. */
import { afterEach, expect, it, vi } from 'vitest';
import { openTurnReview } from '@/features/inspector/reviewTarget';
import { allTabs, makeGroup, open } from '@/features/workbench/layout';
import { useWorkbench } from '@/features/workbench/store';
import type * as Reveal from '@/features/workbench/openView';

const wire = vi.hoisted(() => ({ reveal: vi.fn(), fallback: vi.fn() }));
vi.mock('@/features/workbench/openView', async (original) => ({ ...await original<typeof Reveal>(), revealTab: wire.reveal, revealView: wire.fallback }));
const before = useWorkbench.getState();
afterEach(() => { useWorkbench.setState(before); vi.clearAllMocks(); });

it('retains the panel identity and unsaved file, opens at the exact turn and goes on following the thread in front', () => {
  const choose = vi.fn();
  useWorkbench.setState({ choose, layout: { ...before.layout, main: makeGroup([
    { id: 'review-native', view: 'changes', scope: { mode: 'follow' } }, { id: 'unsaved-file', view: 'file', of: { path: 'work.ts', env: 'environment' } },
  ]) } });
  openTurnReview('actual-thread', 'actual-turn');
  expect(choose).toHaveBeenCalledExactlyOnceWith('review');
  const tabs = allTabs(useWorkbench.getState().layout);
  expect(tabs.filter((tab) => tab.view === 'changes')).toEqual([{ id: 'review-native', view: 'changes', of: { scope: 'turn', turn: 'actual-turn', turnOf: 'actual-thread' }, scope: { mode: 'follow' } }]);
  expect(tabs.some((tab) => tab.id === 'unsaved-file')).toBe(true);
  expect(wire.reveal).toHaveBeenCalledExactlyOnceWith('review-native'); expect(wire.fallback).not.toHaveBeenCalled();
});

it('changes the Changes section already open in the Code panel instead of adding a second one for the thread', () => {
  const choose = vi.fn();
  useWorkbench.setState({ choose, layout: open(before.layout, 'changes', 'right', { scope: 'thread' }) });
  const first = allTabs(useWorkbench.getState().layout).filter((tab) => tab.view === 'changes');
  expect(first).toHaveLength(1);
  openTurnReview('actual-thread', 'last-turn-of-a-run');
  const tabs = allTabs(useWorkbench.getState().layout).filter((tab) => tab.view === 'changes');
  expect(tabs).toHaveLength(1);
  expect(tabs[0]).toMatchObject({ id: first[0]?.id, of: { scope: 'turn', turn: 'last-turn-of-a-run', turnOf: 'actual-thread' }, scope: { mode: 'follow' } });
  expect(wire.reveal).toHaveBeenCalledExactlyOnceWith(first[0]?.id); expect(wire.fallback).not.toHaveBeenCalled();
});

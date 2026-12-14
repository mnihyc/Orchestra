/** An explicit Review act retargets the review layout's existing Changes panel. */
import { allTabs, findTab, mapGroups, setTabTarget } from '@/features/workbench/layout';
import { revealTab, revealView } from '@/features/workbench/openView';
import { useWorkbench } from '@/features/workbench/store';

export function openTurnReview(threadId: string, turnId: string): void {
  const state = useWorkbench.getState();
  state.choose('review');
  const layout = useWorkbench.getState().layout;
  // The panel opens at this turn and goes on following the thread in front: the turn names the thread it was chosen on, and
  // is left alone where another thread is in front.
  const target = { scope: 'turn', turn: turnId, turnOf: threadId };
  // The Changes section already open (in the Code panel or in the middle) is the one Review changes: never a second for one thread.
  const open = allTabs(layout).filter((tab) => tab.view === 'changes');
  const panel = open.find((tab) => findTab(layout, tab.id)?.area === 'main') ?? open[0];
  if (panel === undefined) { revealView('changes', target); return; }
  useWorkbench.getState().change((current) => mapGroups(setTabTarget(current, panel.id, target), (group) => ({ ...group,
    tabs: group.tabs.map((tab) => tab.id === panel.id ? { ...tab, scope: { mode: 'follow' as const } } : tab),
  })));
  revealTab(panel.id);
}

/** The header and shortcut open the Changes panel at the thread in front, and at the turn where one is named. */
export function openThreadChanges(threadId: string, turnId?: string): void {
  const layout = useWorkbench.getState().layout;
  const panel = allTabs(layout).find((tab) => tab.view === 'changes');
  const target = { scope: turnId === undefined ? 'thread' : 'turn', ...(turnId === undefined ? {} : { turn: turnId, turnOf: threadId }) };
  if (panel === undefined) { revealView('changes', target); return; }
  useWorkbench.getState().change((current) => setTabTarget(current, panel.id, target));
  revealTab(panel.id);
}

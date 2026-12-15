/** The plan of the running turn as one line above the composer.
 *
 * The plan of the running turn as one slim line above the composer: "Step 3 of 7 · Patching the
 * handler". Pressing it brings the plan's card in the conversation into view.
 */
import { ListChecks } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { planBefore, turnTasks } from '@/features/timeline/planTasks';
import { runningTurn, threadReadOnly, useThreadPart } from '@/realtime/stores/thread';

/** What the line says of a plan: the one step in progress, how many are in progress, or how many are done. */
export type PlanLineSaying = { kind: 'step'; index: number; text: string } | { kind: 'underway' | 'progress'; number: number } | { kind: 'done' };

/**
 * "Step 3 of 5: <its title>" while one step is in progress; "3 of 5 steps in progress" while several are; "2 of 5 steps done" while none is
 * (between steps); the plan's end once every step is done. The line follows the work, not the first step that is not finished.
 */
export function planLineSaying(steps: readonly { status: string; text: string }[]): PlanLineSaying {
  const underway = steps.flatMap((step, index) => step.status === 'in_progress' ? [index] : []);
  const only = underway.length === 1 ? underway[0] : undefined;
  if (only !== undefined) return { kind: 'step', index: only + 1, text: steps[only]?.text ?? '' };
  if (underway.length > 1) return { kind: 'underway', number: underway.length };
  const done = steps.filter((step) => step.status === 'completed').length;
  return done === steps.length ? { kind: 'done' } : { kind: 'progress', number: done };
}

export function PlanLine({ threadId, onJump }: { threadId: string; onJump: (itemId: string) => void }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const plan = useThreadPart(threadId, (view) => {
    if (threadReadOnly(view) || view.thread?.archived === true) return undefined;
    const turn = runningTurn(view);
    if (turn === null) return undefined;
    for (let at = view.order.length - 1; at >= 0; at -= 1) {
      const item = view.items.get(view.order[at] ?? '');
      if (item?.kind === 'plan' && item.turn_id === turn.id) return item;
    }
    return undefined;
  });
  const before = useThreadPart(threadId, (view) => plan === undefined ? null : planBefore(view, plan));
  if (plan === undefined) return null;
  const steps = turnTasks(plan.payload.steps, before);
  if (steps.length === 0) return null;
  const said = planLineSaying(steps);
  const total = formatNumber(steps.length, locale);
  const label = said.kind === 'step' ? `${t('timeline.planLine.step', { index: formatNumber(said.index, locale), total })}: ${said.text}`
    : said.kind === 'done' ? t('timeline.planLine.done', { count: steps.length, number: total })
      : t(`timeline.planLine.${said.kind}`, { count: steps.length, number: formatNumber(said.number, locale), total });
  return (
    <button
      type="button"
      onClick={() => onJump(plan.id)}
      className="flex w-full items-center gap-2 rounded-md px-3 py-1 text-left text-sm text-text-muted hover:bg-bg-muted hover:text-text"
    >
      <ListChecks aria-hidden />
      <span aria-live="polite" aria-atomic="true" className="min-w-0 flex-1 truncate">{label}</span>
    </button>
  );
}

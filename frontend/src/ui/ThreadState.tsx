/** The server's one thread presentation, shared by icons, tabs, rows and state chips. */
import { forwardRef, useMemo } from 'react';
import { MessageSquareText } from 'lucide-react';
import type { LucideIcon, LucideProps } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';

import type { ThreadDisplay, ThreadDisplayState } from '@/generated/api-types';
import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { useServerNow } from '@/lib/serverClock';
import { formatRelative, formatSpan, useNow, useRunningClock, type TimeContext } from '@/lib/time';
import { useTreeStore } from '@/realtime/stores/tree';
import { containedThreadStates } from '@/lib/threadDisplay';
export { THREAD_URGENCY, isThreadUrgency } from '@/lib/threadDisplay';
import { StateChip, StateIcon, type StateIconProps } from '@/ui/StateChip';
import { Tooltip } from '@/ui/Tooltip';
import { useBackgroundWorking, withBackgroundWork } from '@/features/thread/backgroundWorking';
import { cx } from '@/ui/cx';

/** The display state is supplied by the server; missing metadata never infers private work. */
export const threadDisplayState = (display: ThreadDisplay | null | undefined): ThreadDisplayState | undefined => display?.state;

// Stored guard windows use seconds; the shared duration formatter takes milliseconds.
const SECOND_MS = 1_000;

/** A short localized fragment with only the safe particulars the server supplied. */
export function threadStateLabel(display: ThreadDisplay, t: TFunction, context: TimeContext, now: number | null, toolAccess = false): string {
  const recovery = display.recovery;
  if (recovery !== undefined && recovery !== null) {
    const kind = t(`calls.kinds.${recovery.failure_kind}`);
    if (display.state === 'failed') {
      if (recovery.stop_reason === 'repeat_limit') return t('calls.repeatStopped', {
        kind, count: recovery.count ?? 0,
        occurrences: recovery.count === null ? '–' : formatNumber(recovery.count, context.locale),
        window: recovery.window_secs === null ? '–' : formatSpan(recovery.window_secs * SECOND_MS, context, 'short'),
      });
      return recovery.stop_reason === null ? kind : t(`calls.details.${recovery.stop_reason}`);
    }
    if (display.state === 'queued') {
      const phrase = recovery.stop_reason === 'machine_offline' ? t('calls.details.machine_offline') : recovery.due_at === null || now === null ? t('state.queued') : t(
        recovery.step === 'wait' ? 'threadStates.waitIn' : recovery.step === 'failover' ? 'threadStates.failoverIn' : recovery.continuing ? 'threadStates.continueIn' : 'threadStates.retryIn',
        { time: formatSpan(Math.max(0, Date.parse(recovery.due_at) - now), context, 'short') },
      );
      return recovery.attempts === null ? phrase : `${phrase} · ${t('calls.attempt', {
        attempt: formatNumber(recovery.attempt, context.locale), total: formatNumber(recovery.attempts, context.locale),
      })}`;
    }
  }
  if (display.state === 'queued') return t('threadStates.queued', { count: display.queued_inputs, figure: formatNumber(display.queued_inputs, context.locale) });
  if (display.state === 'held') return t('threadStates.held');
  if (display.state === 'waiting_approval' && display.waiting_inputs > 0) return t('threadStates.waitingInputs', { count: display.waiting_inputs, figure: formatNumber(display.waiting_inputs, context.locale) });
  if (display.state === 'waiting_approval' && display.waiting_for_answer) return t('thread.header.waitingForAnswer');
  if (display.state === 'blocked' && display.blocked_reason === 'unbound') return t('thread.header.needsSetup');
  if (display.state === 'blocked' && display.blocked_reason === 'binding_invalid' && toolAccess) return t('threadStates.blocked', { reason: t('thread.blockedWhy.tool_access') });
  if (display.state === 'blocked' && display.blocked_reason !== null) return t('threadStates.blocked', { reason: t(`thread.blockedWhy.${display.blocked_reason}`) });
  if (display.state === 'finished' && display.finished_at !== null && now !== null) return t('threadStates.finished', { time: formatRelative(display.finished_at, context, now) });
  return t(`state.${display.state}`);
}

/** `toolAccess`: the thread is blocked because its tool access cannot be had, which its head names instead of the agent setup. */
export function useThreadStateLabel(display: ThreadDisplay | null | undefined, toolAccess = false): string | undefined {
  const { t } = useTranslation();
  const context = useFormatContext();
  const now = useNow();
  const recovery = display?.recovery;
  const countdown = display?.state === 'queued' && recovery !== undefined && recovery !== null && recovery.due_at !== null;
  const seconds = useRunningClock(countdown);
  const serverNow = useServerNow(seconds);
  return display === null || display === undefined ? '—' : threadStateLabel(display, t, context, countdown ? serverNow : now, toolAccess);
}

/** An old or incomplete row is not evidence that its work is idle. */
function UnreportedThreadState({ className }: { className?: string | undefined }) {
  const { t } = useTranslation();
  const hint = t('threadStates.notReported');
  return <Tooltip content={hint}><span role="img" aria-label={hint} tabIndex={0}
    className={cx('inline-flex shrink-0 text-text-muted', className)}>—</span></Tooltip>;
}

/** The small state record carried with a thread's existing heading and tab name. */
export interface ThreadIconFacts { id: string; display: ThreadDisplay; rootId?:string }

/** A cached row keeps its identity until its state facts arrive. */
export function threadIconFacts(thread: { id: string; org_id?:string; path?:readonly {id:string}[]; display?: ThreadDisplay | null | undefined } | null | undefined): ThreadIconFacts | undefined {
  if (!thread?.display) return undefined;
  const rootId=thread.org_id??thread.path?.[0]?.id;
  return { id: thread.id, display: thread.display,...(rootId===undefined?{}:{rootId}) };
}

type Props = Omit<StateIconProps, 'state'> & { display: ThreadDisplay | null | undefined; threadId?: string | undefined };

/** A reference without a state payload stays a kind glyph. A known visible thread uses null while
 * its observation is missing; it never invents idle work or consults a private cached row. */
export function ThreadStateIcon({ display: told, threadId, label, className, glyphRef }: Props) {
  const { t } = useTranslation();
  // A thread held on this page whose turn ended with background work still running is drawn as working, as its head says.
  const working = useBackgroundWorking(threadId ?? '');
  const display = withBackgroundWork(told, working);
  const words = useThreadStateLabel(display);
  if (display === undefined) return <MessageSquareText ref={glyphRef} aria-hidden className={cx('size-4 shrink-0 text-text-muted', className)} />;
  if (display === null) return <UnreportedThreadState className={className} />;
  return <StateIcon state={display.state} label={working !== null && display !== told ? t('thread.header.workingInBackground') : label ?? words} className={className} glyphRef={glyphRef} />;
}

/** The same presentation with its readable words where there is room. */
export function ThreadStateChip({ display: told, threadId, className }: Pick<Props, 'display' | 'className' | 'threadId'>) {
  const { t } = useTranslation();
  const working = useBackgroundWorking(threadId ?? '');
  const display = withBackgroundWork(told, working);
  const words = useThreadStateLabel(display);
  const label = working !== null && display !== told ? t('thread.header.workingInBackground') : words;
  if (display === null || display === undefined) return <UnreportedThreadState className={className} />;
  return <StateChip state={display.state} {...(label === undefined ? {} : { label })} {...(className === undefined ? {} : { className })} />;
}

/** Cached, unopened tabs already have a tree state and need no reader of their own. */
export const THREAD_GLYPHS = Object.fromEntries(['waiting_approval', 'blocked', 'failed', 'running', 'queued', 'held', 'finished', 'idle', 'archived'].map((state) => [state, forwardRef<SVGSVGElement, LucideProps>(function ThreadGlyph(props, ref) {
  return <StateIcon state={state as ThreadDisplayState} className={props.className} glyphRef={ref} />;
})])) as Record<ThreadDisplayState, LucideIcon>;

/** A place's end mark uses only authorized facts already held by its existing tree feed. */
export function ContainedThreadStateIcon({ id }: { id: string }) {
  const { t } = useTranslation();
  const trees = useTreeStore((state) => state.byOrg);
  const state = useMemo(() => {
    for (const tree of trees.values()) {
      const found = containedThreadStates(tree.nodes).get(id);
      if (found !== undefined) return found;
    }
    return null;
  }, [trees, id]);
  return state === null ? null : <StateIcon state={state} label={t(`navigation.holds.${state}`)} />;
}

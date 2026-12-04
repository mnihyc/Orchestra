/** The agents of a thread: "N agents" with a dot in the header, and the panel it opens: Main first, then the sub-agents that are active, then the ones that are done. */
import { Bot, MessageSquareText } from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { type AgentEntry, type AgentHistory, activeAgents, agentGroup, agentsLabel, agentsSummary } from '@/features/thread/agents';
import type { BackgroundWork } from '@/generated/api-types';
import { useCompactControls } from '@/features/workbench/Narrow';
import { useFormatContext } from '@/lib/appearance';
import { formatNumber, formatTokens } from '@/lib/format';
import { formatSpan, useRunningClock } from '@/lib/time';
import { Button } from '@/ui/Button';
import { Input } from '@/ui/Input';
import { MiddleText } from '@/ui/MiddleText';
import { ErrorState } from '@/ui/ErrorState';
import { Pagination } from '@/ui/Pagination';
import { SkeletonRows } from '@/ui/Skeleton';
import { StatusDot } from '@/ui/StatusDot';
import { cx } from '@/ui/cx';

/** The groups of the panel, in the order they are drawn. */
const GROUPS = ['active', 'done'] as const;

/** What stands on the header's button: the mark, how many work now, and a dot where one needs a person, one works or one failed. */
export function AgentsFace({ entries, mainRunning = false }: { entries: readonly AgentEntry[]; /** The main agent works: a turn runs. */ mainRunning?: boolean }) {
  const { t } = useTranslation();
  const { dot } = agentsSummary(entries);
  const compact = useCompactControls();
  const active = activeAgents(entries, mainRunning);
  // Where the head is narrow the button is the mark and the number, so that it stays in the row beside the thread's state; its name says the rest.
  return (
    <>
      <Bot aria-hidden />
      {(!compact || active > 0) && <span>{compact ? active : agentsLabel(t, active)}</span>}
      {dot !== null && <StatusDot tone={dot === 'waiting' || dot === 'lost' ? 'warning' : dot === 'failed' ? 'danger' : 'accent'} label={dot === 'lost' ? t('backgroundWake.states.lost') : t(`thread.agents.dot.${dot}`)} />}
    </>
  );
}

/**
 * A word of an entry that gives way whole when the line is short: it is not drawn (its place stays, so that it is drawn again when there is room), never cut to a stump.
 * The entry's tooltip and its name for a screen reader hold it. The order they leave in is the order of their shrink factors: the kind, then the time, then the state's word.
 */
function GivesWay({ children, className, shrink, onWhole, ...rest }: { children: string; className?: string; shrink: string; onWhole?: (whole: boolean) => void } & Record<`data-${string}`, boolean | string | undefined>) {
  const element = useRef<HTMLSpanElement>(null);
  const [whole, setWhole] = useState(true);
  useLayoutEffect(() => {
    const span = element.current;
    if (span === null) return;
    const measure = () => { const fits = span.scrollWidth <= span.clientWidth; setWhole(fits); onWhole?.(fits); };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(measure);
    watch.observe(span);
    return () => watch.disconnect();
  }, [children, onWhole]);
  return <span ref={element} aria-hidden {...rest} className={cx('min-w-0 truncate', shrink, className, !whole && 'invisible')}>{children}</span>;
}

/** One entry: name, where it stands, how long, what it wrote where that was recorded; and one line of what it does or came to. */
function Entry({ entry, now, current, onOpen, onEnd }: { entry: AgentEntry; now: number; current: boolean; onOpen: (id: string) => void; onEnd: ((task: BackgroundWork) => void) | null }) {
  const { t } = useTranslation();
  const format = useFormatContext();
  const task = entry.task;
  const end = onEnd;
  const took = entry.state === 'running' && entry.startedAt !== null ? Math.max(0, now - Date.parse(entry.startedAt)) : entry.durationMs;
  const state = entry.state === 'running' && entry.waiting ? t('thread.agents.waitingApproval') : entry.state === 'recorded' ? t('timeline.step.recordedRunning') : entry.state === 'lost' ? t('backgroundWake.states.lost') : t(`timeline.step.subagentState.${entry.state}`);
  const tools = entry.tools === null || entry.tools === 0 ? null : t('timeline.subagent.tools', { count: entry.tools, number: formatNumber(entry.tools, format.locale) });
  const [spentWhole, setSpentWhole] = useState(true);
  const spent = took !== null && took >= 1_000 ? formatSpan(took, format) : null;
  const figures = [tools,
    entry.tokensOut === null ? null : t('thread.agents.tokens', { value: formatTokens(entry.tokensOut, format.locale) })].filter((part) => part !== null).join(' · ');
  const label = [entry.name, entry.role, state, entry.waiting ? t('thread.agents.dot.waiting') : null,
    took !== null && took >= 1_000 ? formatSpan(took, format) : null, tools,
    entry.tokensOut === null ? null : t('thread.agents.tokens', { value: formatTokens(entry.tokensOut, format.locale) }), entry.line?.text ?? null].filter((part) => part !== null).join(' · ');
  return (
    <li className="flex items-start gap-1" data-agent={entry.id}>
      <button type="button" aria-label={label} title={entry.role === null ? entry.name : `${entry.name} · ${entry.role}`} aria-current={current || undefined} onClick={() => onOpen(entry.id)}
        className="focus-inset flex min-w-0 flex-1 flex-col rounded-md px-2 py-1 text-left hover:bg-bg-muted aria-[current=true]:bg-bg-muted">
        <span className="flex min-w-0 items-center gap-2 text-sm">
          <Bot className="shrink-0 text-text-muted" aria-hidden />
          {/* The task keeps its room and is cut in its middle where it does not fit; the time gives way first, then the state to its dot. */}
          <MiddleText text={entry.name} className="min-w-56 flex-1 basis-0 font-medium text-text" />
          {entry.role !== null && <GivesWay shrink="shrink-[1000000]" data-agent-kind className="text-xs text-text-muted">{entry.role}</GivesWay>}
          {spent !== null && <GivesWay shrink="shrink-[100000]" onWhole={setSpentWhole} className="text-xs tabular-nums text-text-muted">{spent}</GivesWay>}
          <StatusDot tone={entry.waiting ? 'warning' : entry.state === 'running' ? 'accent' : entry.state === 'failed' ? 'danger' : entry.state === 'completed' ? 'success' : 'off'} label={state} />
          <GivesWay shrink="shrink-[10000]" className="text-text-muted">{state}</GivesWay>
        </span>
        {(spent !== null || figures !== '' || entry.line !== null) && <span className="truncate text-xs text-text-muted">{spent !== null && !spentWhole && <span className="tabular-nums">{spent}{(figures !== '' || entry.line !== null) && ' · '}</span>}{figures !== '' && <span className="tabular-nums">{figures}</span>}{figures !== '' && entry.line !== null && ' · '}{entry.line !== null && <span>{entry.line.text}</span>}</span>}
      </button>
      {end !== null && task !== null && task.can_end && <Button size="sm" variant="ghost" aria-label={t('backgroundWake.endNamed', { name: entry.name })} onClick={() => end(task)}>{t('composer.stop')}</Button>}
    </li>
  );
}

export function AgentsPanel({ entries, current, onMain, onOpen, onEnd, history }: {
  history?: AgentHistory;
  entries: readonly AgentEntry[];
  /** The step of the sub-agent shown in place of the main conversation, or `null` while Main is shown. */
  current: string | null;
  onMain: () => void;
  onOpen: (id: string) => void;
  /** Stops a running one; `null` where the reader may not. */
  onEnd: ((task: BackgroundWork) => void) | null;
}) {
  const { t } = useTranslation();
  const now = useRunningClock(entries.some((entry) => entry.state === 'running'));
  const [local, setLocal] = useState('');
  const query = history?.query ?? local;
  const setQuery = history?.setQuery ?? setLocal;
  const wanted = query.trim().toLocaleLowerCase();
  const matches = history !== undefined ? entries : entries.filter((entry) => wanted === '' || `${entry.name}\n${entry.line?.text ?? ''}`.toLocaleLowerCase().includes(wanted));
  return (
    <div className="flex w-[min(24rem,calc(100vw-2rem))] min-w-80 max-w-full flex-col gap-1" data-agents-panel>
      <Input label={t('thread.agents.search')} hideLabel placeholder={t('thread.agents.search')} value={query} onChange={(event) => setQuery(event.target.value)} />
      <button type="button" aria-current={current === null || undefined} onClick={onMain}
        className="focus-inset flex items-center gap-2 rounded-md px-2 py-1 text-left text-sm font-medium text-text hover:bg-bg-muted aria-[current=true]:bg-bg-muted">
        <MessageSquareText className="shrink-0 text-text-muted" aria-hidden />{t('thread.agents.main')}
      </button>
      <div className="max-h-80 min-h-0 overflow-y-auto" aria-busy={history?.loading === true}>
      {history?.loading === true && <div role="status" aria-label={t('thread.agents.loading')}><SkeletonRows rows={2} /></div>}
      {GROUPS.map((group) => {
        const listed = matches.filter((entry) => agentGroup(entry) === group);
        return listed.length === 0 ? null : (
          <section key={group} aria-label={t(`thread.agents.${group}`)}>
            <h3 className="px-2 pt-1 text-xs font-medium text-text-subtle">{t(`thread.agents.${group}`)}</h3>
            <ul className="flex max-h-72 flex-col overflow-y-auto">
              {listed.map((entry) => <Entry key={entry.id} entry={entry} now={now} current={current === entry.id} onOpen={onOpen} onEnd={onEnd} />)}
            </ul>
          </section>
        );
      })}
      {matches.length === 0 && history?.loading !== true && (history?.error === null || history?.error === undefined) && history?.hasMore !== true && <p className="px-2 py-1 text-sm text-text-muted">{t('thread.agents.noMatch')}</p>}
      {history !== undefined && <>
        {history.error !== null && entries.length === 0 ? <ErrorState compact error={history.error} onRetry={history.more} />
          : <Pagination hasMore={history.hasMore} loading={history.loading} error={history.error} onMore={history.more} autoLoad />}
      </>}
      </div>
    </div>
  );
}

/** Harness request and decision card.
 *
 * What the agent asks before it acts, as a card in the conversation where it was asked. While it
 * waits the card has a warning border, the request in full and one button for each answer; for
 * somebody who may not answer it says who can. Once it is decided it is one line (who decided, and
 * what, and when), which opens to the request again; a decision that came too late says who got
 * there first. Answering waits for the live connection, whose state it depends on.
 */
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronDown, ChevronRight, ShieldCheck, ShieldQuestionMark, ShieldX } from 'lucide-react';
import type { TFunction } from 'i18next';
import { useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { asPortApproval, PortApprovalCard } from '@/features/ports/Request';
import { viewedItemQuery } from '@/api/threadHistory';
import { RawCall } from '@/features/timeline/RawCall';
import { useThreadReadRef } from '@/realtime/threadReadContext';
import { approvalKey, approvalQuery } from '@/api/approvals';
import type { Approval, Item } from '@/generated/api-types';
import { useDecision } from '@/features/approvals/Decision';
import { decisionReason } from '@/features/approvals/current';
import { DecisionError } from '@/features/approvals/DecisionError';
import { approvalTitle, ApprovalSubjectScope } from '@/features/approvals/Card';
import { ApprovalDeliveryFacts, approvalDeliveryFragment } from '@/features/approvals/DeliveryFacts';
import { approvalAtItem, approvalOutcome } from '@/features/approvals/current';
import { approvalSnapshot } from '@/features/approvals/snapshot';
import { AnswersForm, decisionOfOption, ElicitationForm, type HarnessApproval, OptionButtons, optionWords, planDecision, RequestBody } from '@/features/approvals/Harness';
import { PREVIEW_LINES } from '@/ui/Preview';
import { PlanAnswer } from '@/features/approvals/PlanAnswer';
import { useConversationTurn, useTimelineContext } from '@/features/timeline/context';
import { ItemFrame } from '@/features/timeline/ItemActions';
import { useThreadPart, useThreadView } from '@/realtime/stores/thread';
import { useShallow } from 'zustand/react/shallow';
import { useAgentSwitch } from '@/features/thread/agentSwitch';
import { approvalStream, subagentOf, subagentTask } from '@/features/timeline/subagents';
import { linkButtonClasses } from '@/ui/link';
import { actionName } from '@/ui/actions';
import { Button } from '@/ui/Button';
import { cx } from '@/ui/cx';
import { ErrorState } from '@/ui/ErrorState';
import { InlineAlert } from '@/ui/InlineAlert';
import { RelativeTime } from '@/ui/RelativeTime';
import { Tooltip } from '@/ui/Tooltip';
import { useFormatContext } from '@/lib/appearance';
import { formatExact, formatSpan, useRunningClock } from '@/lib/time';
import { Skeleton, SkeletonGroup } from '@/ui/Skeleton';
import { TimeOfDay } from '@/ui/TimeOfDay';

type ApprovalItem = Extract<Item, { kind: 'approval' }>;

/** What the decision came to, in the words of the option that was chosen. */
function decidedWhat(approval: Approval, t: TFunction): string {
  if (approval.kind === 'harness') {
    const decision = approval.decision as { option_id?: string } | null;
    const option = approval.request.options.find((candidate) => candidate.id === decision?.option_id);
    if (option !== undefined) return optionWords(option, t);
  }
  switch (approvalOutcome(approval)) {
    case 'answered': return t('approvals.answered');
    case 'approved': return t('approvals.allowed');
    case 'denied':
      return t('approvals.denied');
    case 'expired':
      return t('approvals.expired');
    case 'cancelled':
      return t('approvals.cancelled');
    case 'pending':
      return t('approvals.waiting');
  }
}

/** What the decision came to, as the step it was made for tells it: "Allowed once", "Allowed for this thread", "Denied: the person's note". */
function decisionWords(approval: Approval, t: TFunction): string {
  if (approval.kind === 'harness') {
    const decision = approval.decision as { option_id?: string; note?: string } | null;
    const option = approval.request.options.find((candidate) => candidate.id === decision?.option_id);
    if (option?.style === 'allow' && option.scope === 'once') return t('approvals.decided.once');
    if (option?.style === 'allow' && option.scope === 'thread') return t('approvals.decided.thread');
    if (option?.style === 'allow' && option.scope === 'session') return t('approvals.decided.session');
    if (option?.style === 'deny') return decision?.note !== undefined && decision.note.trim() !== '' ? t('approvals.decided.deniedNote', { note: decision.note.trim() }) : t('approvals.denied');
  }
  return decidedWhat(approval, t);
}

/** The decision of a command or a change of files, in the opened detail of the step it was made for: one line, no card of its own. */
export function StepDecision({ item }: { item: ApprovalItem }) {
  const { t } = useTranslation();
  const id = item.payload.approval_id;
  const inline = approvalSnapshot(item.payload.approval, id);
  const query = useQuery({ ...approvalQuery(id), enabled: inline?.state === 'pending' });
  const approval = approvalAtItem(item, query.data);
  if (approval === undefined || approval.state === 'pending') return null;
  const by = approval.decided_automatically ? ` ${t('approvals.automatically')}` : approval.decided_by !== null ? ` ${t('approvals.by', { name: approval.decided_by.display_name })}` : '';
  return <p className="flex flex-wrap items-baseline gap-x-2 text-sm text-text-muted" data-step-decision={item.id}>
    <span className="inline-flex items-center gap-1">{['approved', 'answered'].includes(approvalOutcome(approval)) ? <ShieldCheck className="text-success" aria-hidden /> : <ShieldX className="text-text-subtle" aria-hidden />}<span>{decisionWords(approval, t)}{by}</span></span>
    {approval.decided_at !== null && <><span aria-hidden>·</span><TimeOfDay at={approval.decided_at} /></>}
  </p>;
}

/** The sub-agent that asks, where it is one and this is not its own conversation: its kind and task, and its step, which opens it. */
function useApprovalAsker(item: ApprovalItem): { id: string | null; words: string } | null {
  const { t } = useTranslation();
  const { threadId, conversation } = useTimelineContext();
  const [id, name, main] = useThreadPart(threadId, useShallow((view) => {
    const stream = approvalStream(view, item);
    // Where the thread has sub-agents, the main agent's own card says so too (not inside a sub-agent's own conversation).
    const mainAsks = stream === null && conversation === undefined
      && ([...view.streams.keys()].some((key) => key !== 'main') || [...view.items.values()].some((held) => held.kind === 'tool_call' && held.payload.tool.kind === 'subagent'));
    const agent = stream === null || conversation?.stream === stream ? null : subagentOf(view, stream);
    const tool = agent?.payload.tool;
    if (agent === null || tool?.kind !== 'subagent') return [null, null, mainAsks] as const;
    const role = tool.role === null || tool.role.trim() === '' ? null : tool.role.trim();
    return [agent.id, [role, subagentTask(tool)].filter((part) => part !== null).join(' · '), false] as const;
  }));
  if (id === null) return main ? { id: null, words: t('approvals.askedByMain') } : null;
  return { id, words: t('approvals.askedBySubagent', { agent: name === '' ? t('timeline.step.subagentUnnamed') : name }) };
}

/** Who asks, as a link into its own conversation where the screen can show it there. */
function AskerLink({ asker }: { asker: { id: string | null; words: string } }) {
  const switchTo = useAgentSwitch();
  return switchTo === null || asker.id === null ? <span data-approval-asker>{asker.words}</span>
    : <button type="button" data-approval-asker onClick={() => asker.id !== null && switchTo(asker.id)} className={cx(linkButtonClasses, 'focus-inset text-xs')}>{asker.words}</button>;
}

function DecidedLine({ approval, turnId, lostTo, asker, children }: { approval: Approval; turnId: string | null; lostTo: Approval | null; asker: { id: string | null; words: string } | null; children?: React.ReactNode }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const turn = useConversationTurn(turnId);
  const what = approval.state === 'cancelled' && turn?.error?.code === 'turn_lost'
    ? t('inbox.actions.approvalCancelled') : decidedWhat(approval, t);
  const Icon = ['approved', 'answered'].includes(approvalOutcome(approval)) ? ShieldCheck : approval.state === 'pending' ? ShieldQuestionMark : ShieldX;
  return (
    <div className="flex flex-col gap-2 rounded-lg border border-border bg-surface px-3 py-2">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((on) => !on)}
        className="flex w-full items-center gap-2 rounded-md text-left text-sm text-text-muted hover:text-text"
      >
        {open ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />}
        <Icon className={['approved', 'answered'].includes(approvalOutcome(approval)) ? 'text-success' : 'text-text-subtle'} aria-hidden />
        <span className="flex min-w-0 flex-1 flex-wrap gap-x-3 gap-y-1">
          {/* Decided, it is a step: its title keeps to two lines (a long command whole when it is opened, and on hover). */}
          <span data-overflow-text={approvalTitle(approval,t)} className="line-clamp-2 font-medium wrap-anywhere text-text">{approvalTitle(approval,t)}</span><span>{what}
          {approval.decided_automatically ? ` ${t('approvals.automatically')}` : approval.decided_by !== null ? ` ${t('approvals.by', { name: approval.decided_by.display_name })}` : ''}
          </span>{approval.decided_at !== null && <TimeOfDay at={approval.decided_at} />}
          {approvalDeliveryFragment(approval,t) !== null && <span>{approvalDeliveryFragment(approval,t)}</span>}
          {asker !== null && <span data-approval-asker>{asker.words}</span>}
        </span>
      </button>
      {lostTo !== null && (
        <p role="status" className="text-sm text-text-muted">
          {t('approvals.alreadyAnswered', { name: lostTo.decided_by?.display_name ?? t('approvals.someoneElse') })}
        </p>
      )}
      {open && <>{children}<ApprovalDeliveryFacts approval={approval} /></>}
    </div>
  );
}

/** A question's confirmed answers remain readable after its editable form closes. */
function QuestionAnswers({ approval }: { approval: HarnessApproval }) {
  const { t } = useTranslation();
  if (approval.request.request_kind !== 'user_input') return null;
  const decision = approval.decision;
  const answers: unknown = typeof decision === 'object' && decision !== null && 'answers' in decision ? decision.answers : undefined;
  return <dl className="flex flex-col gap-2 text-sm">{approval.request.detail.questions.map((question) => {
    const value: unknown = typeof answers === 'object' && answers !== null && question.id in answers ? (answers as Record<string, unknown>)[question.id] : undefined;
    const words = Array.isArray(value) ? value.filter((word): word is string => typeof word === 'string').join(', ') : '';
    return <div key={question.id}>{question.question !== approval.title && <dt className="font-medium">{question.question}</dt>}<dd className="text-text-muted">{words === '' ? t('approvals.unanswered') : words}</dd></div>;
  })}</dl>;
}

/** How long a request has waited, on the page's running clock: "Requested 12s ago". Its exact moment is in the tooltip. */
function RequestedAgo({ at }: { at: string }) {
  const { t } = useTranslation();
  const context = useFormatContext();
  const clock = useRunningClock(true);
  return <Tooltip content={formatExact(at, context)}><time dateTime={at} className="text-xs text-text-subtle">{t('approvals.requestedAgo', { time: formatSpan(Math.max(0, clock - Date.parse(at)), context) })}</time></Tooltip>;
}

/** Whether an element's content goes on below what it shows: a fade at its foot tells the reader there is more to scroll to. */
function useCutBelow(element: HTMLElement | null): boolean {
  const [cut, setCut] = useState(false);
  useEffect(() => {
    if (element === null) return;
    const read = () => setCut(element.scrollHeight - element.scrollTop - element.clientHeight > 4);
    read();
    element.addEventListener('scroll', read, { passive: true });
    const watch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(read);
    watch?.observe(element);
    for (const child of Array.from(element.children)) watch?.observe(child);
    return () => { element.removeEventListener('scroll', read); watch?.disconnect(); };
  }, [element]);
  return element !== null && cut;
}

/** A waiting request is one compact card: what is asked and who asks it on one line, the command or the difference under it
 * (about eight lines, whole when asked for, scrolling inside the card), and the answers in one row that never scrolls away. */
function HarnessPending({ approval, itemId, threadId, onLost, asker, pager }: { approval: HarnessApproval; itemId: string; threadId: string; onLost: (approval: Approval) => void; asker: { id: string | null; words: string } | null; pager?: React.ReactNode }) {
  const { t } = useTranslation();
  const { live } = useTimelineContext();
  const owner = useThreadPart(threadId, (view) => view.thread?.owner ?? null);
  const decision = useDecision(approval.id, { onLost });
  const [whole, setWhole] = useState(false);
  const body = useId();
  const request = approval.request;
  const may = approval.can_decide && live;
  const busy = decision.pending;
  const reason = decisionReason(approval, live, busy, t);
  const answers = request.request_kind !== 'user_input' && request.request_kind !== 'mcp_elicitation' && request.request_kind !== 'plan';
  // A plan's text scrolls inside the card; its two answers stand at the card's foot, outside the part that scrolls.
  const plan = request.request_kind === 'plan';
  // A question or a form of a program is the same: its fields scroll inside their own box and the answering act stands at the card's foot.
  const form = request.request_kind === 'user_input' || request.request_kind === 'mcp_elicitation';
  const scrolls = answers || plan || form;
  const [bodyEl, setBodyEl] = useState<HTMLDivElement | null>(null);
  const cutBelow = useCutBelow(plan ? bodyEl : null);
  const where = request.request_kind === 'command' ? request.detail.cwd : null;
  // A difference is cut to its first lines until it is asked for whole; a command is cut by its own block.
  const cut = request.request_kind === 'file_change' && (request.detail.changes.length > 1 || request.detail.changes.some((change) => (change.diff ?? '').split('\n').length > PREVIEW_LINES + 2));
  return (
    <ApprovalSubjectScope subject={approval.title}><section
      aria-label={approval.title}
      data-approval={itemId}
      data-tutorial-target="approval-card"
      style={{ maxHeight: 'var(--approval-max-height, none)', ...(request.request_kind === 'file_change' ? { '--diff-max-height': cut && !whole ? '10rem' : 'none' } as React.CSSProperties : {}) }}
      className={cx('flex min-h-0 flex-col gap-2 rounded-lg border-2 border-warning bg-surface px-3 py-2', !scrolls && 'overflow-y-auto')}
    >
      {/* The item's own menu button stands over the card's top right corner: the pager keeps clear of it. */}
      <header className={cx('flex items-start gap-2', pager !== undefined && 'pe-5')}>
        <ShieldQuestionMark className="mt-0.5 shrink-0 text-warning" aria-hidden />
        <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
          <h3 data-approval-title title={approval.title} className="line-clamp-2 min-w-0 max-w-full text-sm font-semibold wrap-anywhere text-text">{approval.title}</h3>
          {asker !== null && <span className="text-xs text-text-subtle"><AskerLink asker={asker} /></span>}
          {where !== null && <span className="text-xs wrap-anywhere text-text-subtle">{t('approvals.in', { directory: where })}</span>}
          <RequestedAgo at={approval.created_at} />
        </div>
        {pager}
      </header>
      <div className={cx((plan || form) && 'relative flex min-h-0 flex-1 flex-col')}>
      <div ref={plan ? setBodyEl : undefined} className={cx('min-w-0 flex flex-col gap-2', scrolls && 'min-h-0 flex-1', scrolls && !form && 'overflow-y-auto')} data-approval-body id={body}>
        <RequestBody request={request} compact />
        {request.request_kind === 'user_input' ? (
          <AnswersForm
            questions={request.detail.questions}
            disabled={!may || busy} reason={reason}
            pending={busy} docked
            onSend={(answers) => decision.decide({ answers }, t('approvals.sendAnswers'))}
          />
        ) : request.request_kind === 'mcp_elicitation' ? (
          <ElicitationForm
            schema={request.detail.schema}
            message={request.detail.message}
            disabled={!may || busy} reason={reason}
            pending={busy} docked
            onSend={(action, content) => decision.decide({ action, ...(content === undefined ? {} : { content }) }, t('approvals.accept'))}
          />
        ) : null}
      </div>
      {plan && cutBelow && <div aria-hidden className="pointer-events-none absolute inset-x-0 bottom-0 h-8 bg-linear-to-b from-transparent to-surface" data-approval-fade />}
      </div>
      {request.request_kind === 'plan' && (
        <PlanAnswer disabled={!may} reason={reason} pending={decision.pressed === t('plan.proceed') ? 'proceed' : decision.pressed === t('plan.keepPlanning') ? 'keep' : null}
          onProceed={() => decision.decide(planDecision(true), t('plan.proceed'))}
          onKeepPlanning={(words) => decision.decide(planDecision(false, words), t('plan.keepPlanning'))} />
      )}
      {cut && <button type="button" aria-expanded={whole} aria-controls={body} onClick={() => setWhole(!whole)} className={cx(linkButtonClasses, 'focus-inset min-h-6 self-start text-sm')}>{t(whole ? 'ui.preview.showLess' : 'ui.preview.showAll')}</button>}
      {answers && (
        <OptionButtons target={request.request_kind === 'command' ? request.detail.command : approval.title} compact
          options={request.options}
          disabled={!may || busy} reason={reason}
          pressed={decision.pressed}
          onChoose={(option, note) => decision.decide(decisionOfOption(option, note), option.label)}
        />
      )}
      {!approval.can_decide && (
        <p className="text-sm text-text-muted">
          {owner === null ? t('approvals.waitingForAnswer') : t('approvals.waitingForAnswerBy', { names: owner.display_name })}
        </p>
      )}
      {approval.can_decide && !live && <p className="text-sm text-text-muted">{t('approvals.waitForLine')}</p>}
      {decision.error !== null && <DecisionError error={decision.error} />}
    </section></ApprovalSubjectScope>
  );
}

function CapabilityPending({ approval, itemId, onLost }: { approval: Extract<Approval, { kind: 'capability' }>; itemId: string; onLost: (approval: Approval) => void }) {
  const { t } = useTranslation();
  const { live } = useTimelineContext();
  const decision = useDecision(approval.id, { onLost });
  const request = approval.request;
  const title = approvalTitle(approval,t);
  return (
    <section aria-label={title} data-approval={itemId} className="flex flex-col gap-3 rounded-lg border-2 border-warning bg-surface px-3 py-3">
      <header className="flex items-start gap-2">
        <ShieldQuestionMark className="mt-0.5 text-warning" aria-hidden />
        <div className="flex min-w-0 flex-1 flex-col">
          <h3 className="text-base font-semibold text-text">{title}</h3>
          <p className="text-xs text-text-subtle">
            {t('approvals.requested')} <RelativeTime at={approval.created_at} />
          </p>
        </div>
      </header>
      <p className="text-sm text-text">{request.reason}</p>
      {request.consequences.length > 0 && (
        <ul className="list-disc pl-6 text-sm text-text-muted">
          {request.consequences.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button action="approve" aria-label={actionName('approve', title)} variant="secondary" pending={decision.pressed === t('approvals.approve')} disabled={!approval.can_decide || !live || decision.pending} reason={decisionReason(approval, live, decision.pending, t)} onClick={() => decision.decide({ approve: true }, t('approvals.approve'))}>
          {t('approvals.approve')}
        </Button>
        <Button action="deny" aria-label={actionName('deny', title)} variant="danger-ghost" disabled={!approval.can_decide || !live || decision.pending} reason={decisionReason(approval, live, decision.pending, t)} onClick={() => decision.decide({ approve: false }, t('approvals.refuse'))}>
          {t('approvals.refuse')}
        </Button>
      </div>
      {decision.error !== null && <DecisionError error={decision.error} />}
    </section>
  );
}

/** The source stays in the same admitted history and is fetched only when its work detail is opened. */
function NativeQuestionWorkBody({ item, sourceId }: { item: ApprovalItem; sourceId: string }) {
  const { t } = useTranslation();
  const { threadId } = useTimelineContext();
  const read = useThreadReadRef(threadId);
  const view = useThreadView(read);
  const held = view.items.get(sourceId);
  const options = viewedItemQuery(read, sourceId);
  const query = useQuery({ ...options, enabled: held === undefined && view.thread !== null && view.closed === null && options.enabled });
  if (view.closed !== null) return <p className="text-sm text-text-muted">{t('threadViews.unavailable')}</p>;
  const source = held ?? query.data;
  if (source === undefined) return query.isError ? <ErrorState compact error={query.error} onRetry={() => void query.refetch()} /> : <SkeletonGroup read={query}><Skeleton className="h-10 w-full" /></SkeletonGroup>;
  if (source.kind !== 'tool_call' || source.thread_id !== item.thread_id || source.turn_id !== item.turn_id) return <p className="text-sm text-text-muted">{t('threadViews.unavailable')}</p>;
  return <RawCall item={source} />;
}

function NativeQuestionWork({ item }: { item: ApprovalItem }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const sourceId = item.parent_item_id;
  if (sourceId === null) return null;
  return <details className="mt-2 rounded-lg border border-border px-3 py-2" onToggle={(event) => setOpen(event.currentTarget.open)}>
    <summary className="cursor-pointer text-sm text-text-muted">{t('thread.header.workDetail')}</summary>
    {open && <div className="pt-3"><NativeQuestionWorkBody item={item} sourceId={sourceId} /></div>}
  </details>;
}

export function ApprovalCard({ item, pinned = false, pager }: { item: ApprovalItem; pinned?: boolean; pager?: React.ReactNode }) {
  const { t } = useTranslation();
  const { threadId, live, pinApprovals } = useTimelineContext();
  const queryClient = useQueryClient();
  const id = item.payload.approval_id;
  const inline = approvalSnapshot(item.payload.approval, id);
  const query = useQuery({ ...approvalQuery(id), enabled: inline === undefined && (pinned || pinApprovals !== true) });
  const first = useRef(true);
  const [lostTo, setLostTo] = useState<Approval | null>(null);
  useEffect(() => {
    // Other views observe this same entry without fetching. Never overwrite a confirmed decision
    // with a pending item that was delivered before the person's POST returned.
    if (inline !== undefined && inline.state !== 'pending') queryClient.setQueryData(approvalKey(id), inline);
  }, [inline, id, queryClient]);
  useEffect(() => {
    if (inline !== undefined) return;
    // The item's status mirrors the approval's: when it changes, somebody decided, and the card is read again.
    if (first.current) {
      first.current = false;
      return;
    }
    void queryClient.invalidateQueries({ queryKey: approvalKey(id) });
  }, [item.status, item.seq_updated, id, inline, queryClient]);

  // A confirmed local decision wins over an older pending item until its live replacement arrives.
  const approval = approvalAtItem(item, query.data);
  const asker = useApprovalAsker(item);
  // The card docked above the composer owns a waiting form; the conversation has no row for it.
  if (pinApprovals === true && !pinned && item.status === 'pending' && (approval === undefined || approval.state === 'pending')) return null;
  const portApproval = asPortApproval(approval);
  let body: React.ReactNode;
  if (approval === undefined) {
    body = query.isSuccess ? <ErrorState compact error={null} message={t('approvals.incomplete')}
      action={<Button size="sm" pending={query.isRefetching} onClick={() => void query.refetch()}>{t('common.tryAgain')}</Button>} /> : query.isError ? (
      <ErrorState compact error={query.error} retrying={query.isRefetching} onRetry={() => void query.refetch()} />
    ) : (
      <SkeletonGroup read={query} className="flex flex-col gap-2 rounded-lg border border-border px-3 py-3">
        <Skeleton className="h-4 w-1/3" />
        <Skeleton className="h-10 w-full" />
      </SkeletonGroup>
    );
  } else if (portApproval !== null) {
    body = <PortApprovalCard approval={portApproval} live={live} />;
  } else if (approval.state === 'pending' && item.status === 'pending') {
    body =
      approval.kind === 'harness' ? (
        <HarnessPending approval={approval} itemId={item.id} threadId={threadId} onLost={setLostTo} asker={asker} {...(pager === undefined ? {} : { pager })} />
      ) : approval.kind === 'capability' ? (
        <CapabilityPending approval={approval} itemId={item.id} onLost={setLostTo} />
      ) : (
        <InlineAlert tone="warning" title={approval.title}>
          {t('approvals.elsewhere')}
        </InlineAlert>
      );
  } else {
    body = (
      <DecidedLine approval={approval} turnId={item.turn_id} lostTo={lostTo} asker={asker}>
        {approval.kind === 'harness' && (approval.request.request_kind === 'user_input' ? <QuestionAnswers approval={approval} /> : <RequestBody request={approval.request} />)}
      </DecidedLine>
    );
  }
  return (
    <ItemFrame item={item} label={t('timeline.approval.menu')}>
      {body}
      {approval?.kind === 'harness' && (approval.request.request_kind === 'user_input' || approval.request.request_kind === 'mcp_elicitation') && <NativeQuestionWork item={item} />}
    </ItemFrame>
  );
}

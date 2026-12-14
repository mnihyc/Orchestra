/** The acts on a turn: try it again, fork from it, ask aside about it, pick it, copy it or its address.
 *
 * They stand in the toolbar of the turn's answer; a turn that has no answer (it ended without a message, or its
 * conversation is read from a stored record) carries the same toolbar under its work. Both share the existing
 * input, fork, side and context flows, and both say when the turn ended and what it used.
 */
import { useNoFilesReason } from '@/features/files/machineDoors';
import { useState, type ReactNode } from 'react';
import { linkTo, referenceTo } from '@/lib/links';
import { ContextMenu } from '@/ui/ContextMenu';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Copy, Ellipsis, GitFork, Link, ListChecks, MessageSquareDashed, ScrollText } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useShallow } from 'zustand/react/shallow';
import { jobQuery, isOver } from '@/api/forks';
import { planRestore, restoreFiles } from '@/api/source';
import { retryTurn, sendInput } from '@/api/threads';
import { RestoreDialog } from '@/features/source/Restore';
import { confirmable, restoreTurnActionState } from '@/features/source/words';
import { useTurnChanges } from '@/features/timeline/TurnFiles';
import { openChange } from '@/features/change/target';
import { openGiven } from '@/features/inspector/givenFocus';
import { sideAvailable, sideRefusal } from '@/features/side-threads/availability';
import { openSideAsk } from '@/features/side-threads/ask';
import { threadCapabilities } from '@/features/thread/cached';
import { useImmediateFork } from '@/features/thread/ImmediateFork';
import { useConversationOrder, useTimelineContext } from '@/features/timeline/context';
import { HoverActions } from '@/features/timeline/HoverActions';
import { selectionMarkdown } from '@/features/timeline/SelectionBar';
import { TurnFigures } from '@/features/timeline/TurnFigures';
import type { Turn } from '@/generated/api-types';
import { newActKey } from '@/lib/requests';
import { turnPasteSource } from '@/lib/turnPasteSource';
import { useThreadReadRef } from '@/realtime/threadReadContext';
import { threadViewOf, threadWriter, useThreadPart } from '@/realtime/stores/thread';
import { IconButton } from '@/ui/IconButton';
import { ErrorAlert } from '@/ui/ErrorState';
import { Menu, type MenuEntry } from '@/ui/Menu';
import { copyText } from '@/ui/clipboard';

/** What a turn is made of, as the acts on it need it: its items, the records of what the agent was given, and the message that began it. */
export interface TurnScope {
  ids: readonly string[];
  records: readonly string[];
  inputItemId?: string;
}

export function useTurnScope(threadId: string, turnId: string): TurnScope {
  const order = useConversationOrder(threadId);
  const ids = useThreadPart(threadId, useShallow((view) => order.filter((id) => view.items.get(id)?.turn_id === turnId)));
  const records = useThreadPart(threadId, useShallow((view) => [...new Set(order.flatMap((id) => {
    const item = view.items.get(id);
    return item?.turn_id === turnId && item.kind === 'marker' && item.payload.marker === 'orch_context' ? [item.payload.data.model_input_id] : [];
  }))]));
  const inputItemId = useThreadPart(threadId, (view) => order.find((id) => {
    const item = view.items.get(id);
    return item?.turn_id === turnId && item.kind === 'user_message';
  }));
  return { ids, records, ...(inputItemId === undefined ? {} : { inputItemId }) };
}

function ImmediateForkAction({ turn, blocked, fork }: { turn: Turn; blocked: string | null; fork: ReturnType<typeof useImmediateFork> }) {
  const { t } = useTranslation();
  return <><IconButton size="sm" icon={<GitFork aria-hidden />} label={t('timeline.selection.forkNow')}
    blocked={blocked !== null || fork.pending} reason={blocked !== null || fork.pending ? `${t('timeline.selection.forkNow')} · ${blocked ?? t('change.forkNow.making')}` : undefined} onClick={() => fork.start(turn.ordinal)} /></>;
}

export interface TurnActs {
  /** Whether the reader may act on the turn, or only copy its address. */
  interactive: boolean;
  /** Copy the turn as Markdown. */
  copy: ReactNode;
  retry: ReactNode;
  fork: ReactNode;
  /** The turn's own menu. */
  entries: MenuEntry[];
  /** What the menu of an answer lacks of it: copying the whole turn, and what the agent was given. */
  extra: MenuEntry[];
  /** What the acts put on the screen when they are pressed: the fork's confirmation, the retry's error. */
  after: ReactNode;
}

export function useTurnActs(turn: Turn, scope: TurnScope): TurnActs {
  const { t } = useTranslation();
  const context = useTimelineContext();
  const read = useThreadReadRef(context.threadId);
  const thread = useThreadPart(context.threadId, (held) => held.thread);
  const fork = useImmediateFork(thread);
  const turns = useThreadPart(context.threadId, (held) => held.turns);
  const last = ![...turns.values()].some((candidate) => candidate.ordinal > turn.ordinal);
  const stopped = turn.state === 'failed' || turn.state === 'interrupted';
  const { inputItemId, records } = scope;
  const original = useThreadPart(context.threadId, (held) => turnPasteSource(held.inputs, held.items, turn.input_id, inputItemId));
  const items = useThreadPart(context.threadId, useShallow((held) => scope.ids.flatMap((id) => held.items.get(id) ?? [])));
  const reason = context.readOnly === true ? t('messageVersions.activeActions') : thread?.archived === true ? t('thread.archived.lineAnonymous') : !context.canInteract ? t('composer.row.readOnly')
    : !context.live ? t('approvals.waitForLine') : !stopped && !last ? t('thread.turnActions.retryMiddle')
    : stopped && thread?.blocked?.detail === 'call_recovery' ? t('thread.turnActions.retryHandled') : !stopped && (turn.state !== 'completed' || original === undefined || original.length === 0) ? t('thread.turnActions.noInput') : null;
  // A turn that changed files says what becomes of them: the retry keeps them, or puts them back first through the turn's recording.
  const queryClient = useQueryClient();
  const changes = useTurnChanges(context.threadId, turn.id);
  const changed = changes.files.length > 0 ? changes.files.length : changes.reported;
  const noFiles = useNoFilesReason(thread?.environment?.id, changed > 0 && context.readOnly !== true && context.inspection === undefined);
  const mayRestore = changed > 0 && !restoreTurnActionState(thread, turn, true, context.readOnly === true, t, noFiles).review && noFiles === null && turn.before_snapshot_id !== null && thread?.environment !== null && thread?.environment !== undefined;
  const [reviewing, setReviewing] = useState(false);
  /** Puts the turn's files back by its recording, as the restore of the turn does: false where the plan needs a person to read it (the restore opens). */
  const restoreFirst = async (): Promise<boolean> => {
    const environmentId = thread?.environment?.id;
    if (environmentId === undefined || turn.before_snapshot_id === null) return false;
    const plan = await planRestore(environmentId, turn.before_snapshot_id, {});
    if (!confirmable(plan)) { setReviewing(true); return false; }
    let job = await restoreFiles(environmentId, plan.preflight_id, newActKey());
    while (!isOver(job.state)) {
      await new Promise((resolve) => setTimeout(resolve, 600));
      job = await queryClient.query({ ...jobQuery(job.id), staleTime: 0 });
    }
    if (job.state !== 'succeeded') throw new Error(t('thread.turnActions.restoreFailed'));
    return true;
  };
  const retry = useMutation({
    mutationFn: async (how: { restore: boolean }) => {
      // Re-select admitted input at the press; this is an ordinary repeated input, never a native command replay.
      const held = threadViewOf(read);
      const content = turnPasteSource(held.inputs, held.items, turn.input_id, inputItemId);
      if (!stopped && ([...held.turns.values()].some((one) => one.ordinal > turn.ordinal) || content === undefined || content.length === 0)) throw new Error(t('thread.turnActions.noInput'));
      if (how.restore && !await restoreFirst()) return null;
      if (stopped) return retryTurn(read, turn.id, newActKey());
      return sendInput(read, { content: [...(content ?? [])], delivery: 'queue', clientId: newActKey() });
    },
    onSuccess: (reply) => { if (reply !== null) threadWriter.apply(read, { inputs: [reply.input] }); },
  });
  // Both choices exist only where the person may restore; with one, Retry acts at once and its tooltip says the files stay.
  const retryChoices = [
    { id: 'retry-keep', label: t('timeline.footer.retryKeep'), onSelect: () => retry.mutate({ restore: false }) },
    { id: 'retry-restore', label: t('timeline.footer.retryRestore', { count: changed }), onSelect: () => retry.mutate({ restore: true }) },
  ];
  const filesStay = changed > 0 && !mayRestore ? `${t('timeline.footer.retry')} · ${t('timeline.footer.filesStay')}` : undefined;
  const forkReason = context.readOnly === true ? t('messageVersions.activeActions') : threadCapabilities(thread)?.fork !== true || (thread?.side_of !== null && thread?.side_of !== undefined)
    ? t('thread.turnActions.forkUnavailable') : thread?.archived === true ? t('thread.archived.lineAnonymous') : null;
  const sideReason = sideRefusal(thread, t, thread?.sides?.acting === true);
  const anchor = [...items].reverse().find((item) => item.kind === 'agent_message') ?? items.at(-1);
  const continuation = useThreadPart(context.threadId, (held) => held.read?.projection?.viewed_continuation_id);
  const origin = context.inspection?.threadId ?? context.threadId;
  const interactive = context.inspection === undefined;
  const contextEntry: MenuEntry[] = records.length === 0 ? [] : [{ id: 'context', label: t('threadViews.given.context'), icon: <ScrollText aria-hidden />,
    onSelect: () => records.length === 1 && records[0] !== undefined ? openGiven(context.threadId, { record: records[0] }) : openGiven(context.threadId, { turn: turn.id }) }];
  const copyEntry: MenuEntry = { id: 'copy-turn', label: t('thread.turnActions.copy'), icon: <Copy aria-hidden />, disabled: items.length === 0 ? t('thread.turnActions.noItems') : false,
    onSelect: () => void copyText(selectionMarkdown(items), t('thread.turnActions.copied')) };
  const copy = () => { void copyText(selectionMarkdown(items), t('thread.turnActions.copied')); };
  const retryOff = reason ?? (retry.isPending ? t('common.loading') : false);
  const quickEntries: MenuEntry[] = interactive ? [
      changed > 0 && mayRestore
        ? { type: 'sub', id: 'retry', action: 'retryTurn', label: t('timeline.footer.retry'), entries: retryChoices.map((choice) => ({ ...choice, disabled: retryOff })) }
        : { id: 'retry', action: 'retryTurn', label: t('timeline.footer.retry'), disabled: retryOff, onSelect: () => retry.mutate({ restore: false }) },
      { id: 'fork-now', label: t('timeline.selection.forkNow'), icon: <GitFork aria-hidden />, disabled: forkReason ?? (fork.pending ? t('change.forkNow.making') : false), onSelect: () => fork.start(turn.ordinal) },
  ] : [];
  const entries: MenuEntry[] = [
    { id: 'copy', label: t('thread.turnActions.copy'), icon: <Copy aria-hidden />, disabled: items.length === 0 ? t('thread.turnActions.noItems') : false, onSelect: copy },
    ...quickEntries,
    { id: 'fork-to', label: t('timeline.selection.forkTo'), icon: <GitFork aria-hidden />, disabled: forkReason ?? false,
      onSelect: () => thread?.program?.id === 'orch' ? fork.start(turn.ordinal)
        : openChange({ kind: 'thread', id: context.threadId, name: context.threadName }, { kind: 'fork', toTurn: turn.ordinal }) },
    ...(thread !== null && thread.side_of === null && sideAvailable(thread) ? [{ id: 'side', label: t('side.item.ask'), icon: <MessageSquareDashed aria-hidden />,
      disabled: context.readOnly === true ? t('messageVersions.activeActions') : !context.canInteract ? t('composer.row.readOnly') : sideReason,
      onSelect: () => openSideAsk({ threadId: context.threadId, threadName: context.threadName, toTurn: turn.ordinal, text: '', read }) } as MenuEntry] : []),
    { id: 'select-turn', label: t('timeline.selection.turn'), icon: <ListChecks aria-hidden />, disabled: context.readOnly === true ? t('messageVersions.activeActions') : false, onSelect: () => context.selection.pick(scope.ids) },
    ...contextEntry,
    { id: 'copy-link', label: t('timeline.actions.copyLink'), icon: <Link aria-hidden />, disabled: anchor === undefined ? t('thread.turnActions.noItems') : false,
      onSelect: () => { if (anchor !== undefined) void copyText(linkTo({ kind: 'thread', id: origin }, { turn: turn.ordinal, item: anchor.id, ...(continuation === undefined ? {} : { continuation }) }), t('common.linkCopied')); } },
    { id: 'copy-reference', label: t('people.reference.copy'), icon: <Link aria-hidden />,
      onSelect: () => void copyText(referenceTo({ kind: 'thread', id: origin, name: t('people.reference.turn', { number: turn.ordinal }) }, { turn: turn.ordinal }), t('people.reference.copied')) },
  ];
  return {
    interactive,
    copy: <IconButton size="sm" icon={<Copy aria-hidden />} label={t('thread.turnActions.copy')} reason={t(items.length === 0 ? 'thread.turnActions.noItems' : 'thread.turnActions.copyAbout')} blocked={items.length === 0}
      onClick={() => void copyText(selectionMarkdown(items), t('thread.turnActions.copied'))} />,
    retry: changed > 0 && mayRestore && reason === null
      ? <Menu label={t('timeline.footer.retry')} align="end" entries={retryChoices} trigger={<IconButton size="sm" action="retryTurn" label={t('timeline.footer.retry')} pending={retry.isPending} />} />
      : <IconButton size="sm" action="retryTurn" label={t('timeline.footer.retry')} blocked={reason !== null} reason={reason === null ? filesStay : `${t('timeline.footer.retry')} · ${reason}`} pending={retry.isPending} onClick={() => retry.mutate({ restore: false })} />,
    fork: thread !== null && threadCapabilities(thread)?.fork === true ? <ImmediateForkAction turn={turn} blocked={forkReason} fork={fork} />
      : <IconButton size="sm" icon={<GitFork aria-hidden />} label={t('timeline.selection.forkNow')} blocked reason={`${t('timeline.selection.forkNow')} · ${forkReason ?? t('thread.turnActions.forkUnavailable')}`} />,
    entries: interactive ? entries : entries.filter((entry) => 'id' in entry && (entry.id === 'copy' || entry.id === 'copy-link' || entry.id === 'copy-reference')),
    extra: [copyEntry, ...quickEntries, ...contextEntry],
    after: <>{fork.confirmation}{interactive && retry.error !== null && <ErrorAlert error={retry.error} />}
      {reviewing && thread !== null && <RestoreDialog thread={thread} snapshotId={turn.before_snapshot_id} onClose={() => setReviewing(false)} />}</>,
  };
}

/** The toolbar of a turn that has no answer to carry it: copy, try again, fork, the time and what the turn used, and the rest of its acts in a menu. */
export function TurnActions({ turn, children }: { turn: Turn; children?: (actions: ReactNode) => ReactNode }) {
  const { t } = useTranslation();
  const { threadId } = useTimelineContext();
  const scope = useTurnScope(threadId, turn.id);
  const acts = useTurnActs(turn, scope);
  const at = turn.completed_at ?? turn.started_at;
  const actions = <div className="group/turn flex min-h-(--control-sm) items-center">
        <HoverActions owner="turn">
          {acts.copy}
          {acts.interactive && <>{acts.retry}{acts.fork}</>}
          {at !== null && <TurnFigures threadId={threadId} turn={turn} at={at} />}
          <Menu label={t('thread.turnActions.more')} align="end" entries={acts.entries} trigger={<IconButton size="sm" label={t('thread.turnActions.more')} icon={<Ellipsis aria-hidden />} />} />
        </HoverActions>
        {acts.after}
      </div>;
  return <ContextMenu label={t('thread.turnActions.more')} entries={acts.entries}><div className="contents">{children === undefined ? actions : children(actions)}</div></ContextMenu>;
}

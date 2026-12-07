/** One turn's admitted file changes, as one card at the end of the turn: "3 files changed +10 −3", opening the list, with Review.
 *
 * It stands once, under a turn that is over, and never says the same thing twice; opening the list does not open another
 * history or workspace.
 */
import { ChevronDown, ChevronRight } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { Turn } from '@/generated/api-types';
import { FileLink } from '@/features/files/FileLink';
import { openTurnReview } from '@/features/inspector/reviewTarget';
import { useConversationOrder, useTimelineContext } from '@/features/timeline/context';
import { useShallow } from 'zustand/react/shallow';
import { useThreadPart } from '@/realtime/stores/thread';
import { Button } from '@/ui/Button';
import { Input } from '@/ui/Input';
import { FileChanges } from '@/features/timeline/tools/FileChange';
import { Dialog } from '@/ui/Dialog';
import { Tooltip } from '@/ui/Tooltip';
import { VirtualList } from '@/ui/VirtualList';

import { noticeWords, observationOf, partialReason, recordingNoticeOf, turnChanges, turnFilesLabel, type TurnChanges } from './turnChanges';
export { turnChanges, turnFilesLabel, type TurnChanges };

/** What several turns changed together: each file once (the last turn's entry stands), the lines of every turn added up, the coverage the weakest of them. */
export function joinChanges(parts: readonly TurnChanges[]): TurnChanges {
  const [only] = parts;
  if (only !== undefined && parts.length === 1) return only;
  const files = new Map<string, TurnChanges['files'][number]>();
  let added = 0, removed = 0, reported = 0, partial = false;
  let coverage: TurnChanges['coverage'] = 'observed';
  for (const part of parts) {
    for (const file of part.files) files.set(file.change.path, file);
    added += part.added; removed += part.removed; reported += part.reported; partial ||= part.partial;
    if (part.coverage === 'tools' || coverage === 'tools') coverage = 'tools';
    else if (part.coverage === 'scoped') coverage = 'scoped';
  }
  return { files: [...files.values()], added, removed, reported, partial, coverage, unrecorded: files.size === 0 && parts.some((part) => part.unrecorded) };
}

/** `turnIds`: the turns of one run (`runs.ts`), whose changes are the run's together. */
export function useTurnChanges(threadId: string, turnId: string, turnIds?: readonly string[]): TurnChanges {
  const items = useThreadPart(threadId, (view) => view.items);
  const order = useConversationOrder(threadId);
  const context = useTimelineContext();
  const stream = context.threadId === threadId ? context.conversation?.stream ?? 'main' : 'main';
  const ids = turnIds ?? [turnId];
  const held = useThreadPart(threadId, useShallow((view) => ids.map((id) => view.turns.get(id))));
  const turns = stream === 'main' ? (context.threadId === threadId && context.conversation !== undefined ? ids.map((id) => context.conversation?.turns.get(id)) : held) : ids.map(() => undefined);
  // The main conversation's turn counts every stream's edits, a sub-agent's among them; a sub-agent's own page counts its own.
  const only = stream === 'main' ? undefined : stream;
  const seen = JSON.stringify(turns.map((turn) => [turn?.files_changed_paths, turn?.files_added, turn?.files_removed, turn?.files_changed_complete]));
  const named = ids.join('|');
  return useMemo(() => joinChanges(named.split('|').map((id, at) => {
    const { observed, complete, lines } = observationOf(turns[at]);
    return turnChanges(items, order, id, { ...(only === undefined ? {} : { stream: only }), observed, complete, lines });
  })),
  // The turns are compared by what of them is read here: their ids and their observed files.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  [items, order, only, named, seen]);
}

/** The reason a turn's count is not the observed one, for its tooltip; null where it is. */
export function usePartialReason(threadId: string, changes: Pick<TurnChanges, 'coverage'>): string | null {
  const { t } = useTranslation();
  const notice = useThreadPart(threadId, (view) => recordingNoticeOf(view.turns.values()));
  return changes.coverage === 'observed' ? null : partialReason(t, notice);
}

export function TurnFiles({ turn, changes }: { turn: Turn; changes: TurnChanges }) {
  if (changes.files.length > 0) return <FileDisclosure turn={turn} changes={changes} />;
  return changes.unrecorded ? <NotRecorded turn={turn} /> : null;
}

/** A turn whose changes nobody recorded says so, and why, where its count would stand: never the silence of "no file changed". */
function NotRecorded({ turn }: { turn: Turn }) {
  const { t } = useTranslation();
  const { threadId } = useTimelineContext();
  const notice = useThreadPart(threadId, (view) => recordingNoticeOf(view.turns.values()));
  return <p data-turn-unrecorded={turn.id} className="min-w-0 rounded-lg border border-border bg-surface px-3 py-2 text-sm text-text-muted">
    {t('thread.turnFiles.notRecorded')} {noticeWords(t, notice)}
  </p>;
}

function FileDisclosure({ turn, changes }: { turn: Turn; changes: TurnChanges }) {
  const { t } = useTranslation();
  const { threadId, inspection, conversation } = useTimelineContext();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [reviewing, setReviewing] = useState(false);
  const reason = usePartialReason(threadId, changes);
  const count = changes.files.length;
  const large = count > 10;
  const wanted = large ? query.trim().toLocaleLowerCase() : '';
  const shown = useMemo(() => changes.files.filter(({ change }) => wanted === '' || change.path.toLocaleLowerCase().includes(wanted) || change.old_path?.toLocaleLowerCase().includes(wanted) === true), [changes.files, wanted]);
  const line = (change: TurnChanges['files'][number]['change']) => <div className="flex min-w-0 flex-wrap items-center gap-2 py-1">
    <code className="min-w-0 flex-1 wrap-anywhere">{change.path}</code>
    {change.change !== null && <span className="shrink-0 text-xs text-text-muted tabular-nums">{t('timeline.step.changed', { added: change.added, removed: change.removed })}</span>}
    {change.change === 'delete' ? <Tooltip content={t('inspector.changes.deleted')}><span aria-disabled="true" className="text-text-muted">{t('inspector.changes.openFile')}</span></Tooltip>
      : <FileLink path={change.path}>{t('inspector.changes.openFile')}</FileLink>}
  </div>;
  return <div data-turn-files={turn.id} className="flex min-w-0 flex-col rounded-lg border border-border bg-surface text-sm">
    <div className="flex min-h-(--control-md) min-w-0 items-center gap-2 pr-1 pl-3">
      <button type="button" aria-expanded={open} onClick={() => setOpen((on) => !on)} className="flex min-h-8 min-w-0 flex-1 items-center gap-2 rounded-md text-left" data-turn-changes={turn.id}>
        {open ? <ChevronDown className="shrink-0 text-text-subtle" aria-hidden /> : <ChevronRight className="shrink-0 text-text-subtle" aria-hidden />}
        <Tooltip content={reason ?? ''}>
          <span className="min-w-0 truncate">{turnFilesLabel(t, changes)}{(changes.added > 0 || changes.removed > 0) && <> · {t('thread.turnFiles.toolLines', { added: changes.added, removed: changes.removed })}</>}</span>
        </Tooltip>
      </button>
      {inspection === undefined && <Button size="sm" variant="ghost" onClick={() => conversation?.stream === undefined ? openTurnReview(threadId, turn.id) : setReviewing(true)}>{t('thread.turnFiles.review')}</Button>}
    </div>
    {open && <div className="flex min-w-0 flex-col gap-2 border-t border-border px-3 py-2">
      {large && <Input type="search" label={t('thread.turnFiles.find')} hideLabel placeholder={t('thread.turnFiles.find')} value={query} onChange={(event) => setQuery(event.target.value)} />}
      {large ? <VirtualList className="h-64 overflow-y-auto" startAtEnd={false} follow={false} count={shown.length}
        label={t('thread.turnFiles.list')} keyOf={(index) => shown[index]?.change.path ?? String(index)} estimate={() => 36}
        render={(index) => { const file = shown[index]; return file === undefined ? null : line(file.change); }} />
        : <ul className="flex max-h-80 min-w-0 flex-col gap-1 overflow-y-auto" aria-label={t('thread.turnFiles.list')}>
          {shown.map(({ change }) => <li key={change.path}>{line(change)}</li>)}
        </ul>}
      {shown.length === 0 && <p className="text-sm text-text-muted">{t('thread.turnFiles.noMatches')}</p>}
    </div>}
    {reviewing && <Dialog open onOpenChange={setReviewing} title={t('views.changes.title')}>
      <div className="flex min-h-0 flex-col gap-2">
        <Input label={t('thread.turnFiles.find')} hideLabel placeholder={t('thread.turnFiles.find')} value={query} onChange={(event) => setQuery(event.target.value)} />
        <div className="max-h-[70vh] min-h-0 overflow-y-auto">
          {shown.map(({ change, itemId }) => change.change === null ? <div key={change.path}>{line(change)}</div> : <FileChanges key={`${itemId}:${change.path}`} changes={[change]} itemId={itemId ?? undefined} />)}
          {shown.length === 0 && <p className="text-sm text-text-muted">{t('thread.turnFiles.noMatches')}</p>}
        </div>
      </div>
    </Dialog>}
  </div>;
}

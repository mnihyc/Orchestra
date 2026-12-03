/** Changes in the header row: how many files the selected turn changed, opening that same Changes view.
 *
 * The number is the one the end of the turn shows: the files the server observed it change, whether or not the
 * rows of the turn are all held here; where it observed nothing it is what the file tools reported, said in the same
 * words. The lines the turn added and removed stand beside it where the rows to count them are held. A turn that
 * changed nothing or has not ended shows the mark and a dash.
 */
import { FileDiff } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';

import type { Item, Turn } from '@/generated/api-types';
import { isOver } from '@/features/timeline/rows';
import { observationOf, partialReason, recordingNoticeOf, turnChanges, turnFilesLabel, type TurnChanges } from '@/features/timeline/turnChanges';
import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { threadRowFrame, useThreadPart } from '@/realtime/stores/thread';
import { Button } from '@/ui/Button';
import { Tooltip } from '@/ui/Tooltip';

export interface LineCounts {
  files: number;
  added: number;
  removed: number;
}

/** What this turn's file changes added and removed, and how many distinct paths were changed. */
export function turnLineCounts(items: ReadonlyMap<string, Item>, order: readonly string[], turnId: string, turn?: Pick<Turn, 'files_changed_paths' | 'files_changed_complete'>): LineCounts {
  const changes = turnChanges(items, order, turnId, { stream: 'main', ...observationOf(turn) });
  return { files: changes.files.length, added: changes.added, removed: changes.removed };
}

export function ChangesButton({ threadId, turnId, onOpen }: { threadId: string; turnId: string | null; onOpen: () => void }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const items = useThreadPart(threadId, (view) => threadRowFrame(view).items);
  const order = useThreadPart(threadId, (view) => view.order);
  const turn = useThreadPart(threadId, (view) => turnId === null ? undefined : view.turns.get(turnId));
  const notice = useThreadPart(threadId, (view) => recordingNoticeOf(view.turns.values()));
  const hasOlder = useThreadPart(threadId, (view) => view.hasOlder);
  const hasNewer = useThreadPart(threadId, (view) => view.hasNewer);
  // The turn's rows are all here when its first message is: only then are the lines and the tools' own count whole.
  const held = !hasNewer && (!hasOlder || turn !== undefined && order.some((id) => {
    const item = items.get(id);
    return item?.kind === 'user_message' && item.turn_id === turnId && item.payload.input_id === turn.input_id;
  }));
  const { observed: paths, complete } = observationOf(turn);
  const observed = paths !== undefined && paths !== null;
  const changes = useMemo<TurnChanges | null>(() => turnId === null || turn !== undefined && !isOver(turn) || !observed && !held ? null
    : turnChanges(items, order, turnId, { stream: 'main', observed: paths, complete }), [items, order, turnId, turn, observed, held, paths, complete]);
  const lines = changes !== null && held;
  const added = changes === null ? '' : formatNumber(changes.added, locale), removed = changes === null ? '' : formatNumber(changes.removed, locale);
  const count = changes === null ? 0 : changes.files.length;
  const name = changes === null || count === 0 ? t(changes === null ? 'thread.frame.changesUnknown' : 'views.changes.title')
    : `${turnFilesLabel(t, changes)}${lines && (changes.added > 0 || changes.removed > 0) ? ` · ${t('thread.frame.changesCounts', { added, removed })}` : ''}`;
  const reason = changes === null || changes.coverage === 'observed' || count === 0 ? null : partialReason(t, notice);
  return (
    <Tooltip content={reason === null ? name : `${name} — ${reason}`}>
      <Button size="sm" variant="ghost" aria-label={name} icon={<FileDiff aria-hidden />} onClick={onOpen}>
        {changes === null || count === 0 ? <span className="text-text-muted">–</span>
          : <><span className="tabular-nums">{formatNumber(count, locale)}</span>{lines && (changes.added > 0 || changes.removed > 0) && <><span className="text-success-text">{`+${added}`}</span><span className="text-danger-text">{`−${removed}`}</span></>}</>}
      </Button>
    </Tooltip>
  );
}

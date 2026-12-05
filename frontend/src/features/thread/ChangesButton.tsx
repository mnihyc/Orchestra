/** Changes in the header row: how many files the thread has changed since it started, and the lines, opening the Changes view on them.
 *
 * It is the thread's, not a turn's (the end of a turn says the turn's): each turn counts as every screen counts it, by the
 * files the server observed it change and the totals it wrote at its end, and by what the file tools reported where it
 * observed nothing; the files of the turns are the union, and the lines their sum. A thread that changed nothing shows
 * the mark and a dash.
 */
import { FileDiff } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';

import { observationOf, partialReason, recordingNoticeOf, scopeCoverage, turnChanges, filesCountLabel } from '@/features/timeline/turnChanges';
import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { threadRowFrame, useThreadPart } from '@/realtime/stores/thread';
import { Button } from '@/ui/Button';
import { Tooltip } from '@/ui/Tooltip';

export function ChangesButton({ threadId, onOpen }: { threadId: string; onOpen: () => void }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const items = useThreadPart(threadId, (view) => threadRowFrame(view).items);
  const order = useThreadPart(threadId, (view) => view.order);
  const turns = useThreadPart(threadId, (view) => view.turns);
  const notice = useThreadPart(threadId, (view) => recordingNoticeOf(view.turns.values()));
  const total = useMemo(() => {
    const paths = new Set<string>();
    let added = 0, removed = 0;
    for (const turn of turns.values()) {
      const counted = turnChanges(items, order, turn.id, observationOf(turn));
      for (const file of counted.files) paths.add(file.change.path);
      added += counted.added; removed += counted.removed;
    }
    return { files: paths.size, added, removed };
  }, [items, order, turns]);
  const coverage = useMemo(() => scopeCoverage(turns.values()), [turns]);
  const none = total.files === 0;
  const lines = total.added > 0 || total.removed > 0;
  const name = none ? t('views.changes.title') : `${filesCountLabel(t, coverage, total.files)}${lines ? ` · ${t('thread.turnFiles.toolLines', { added: formatNumber(total.added, locale), removed: formatNumber(total.removed, locale) })}` : ''}`;
  const reason = none || coverage === 'observed' ? null : partialReason(t, notice);
  return (
    <Tooltip content={reason === null ? name : `${name} — ${reason}`}>
      <Button size="sm" variant="ghost" aria-label={name} icon={<FileDiff aria-hidden />} onClick={onOpen}>
        {none ? <span className="text-text-muted">–</span>
          : <><span className="tabular-nums">{formatNumber(total.files, locale)}</span>{lines && <><span className="text-success-text">{`+${formatNumber(total.added, locale)}`}</span><span className="text-danger-text">{`−${formatNumber(total.removed, locale)}`}</span></>}</>}
      </Button>
    </Tooltip>
  );
}

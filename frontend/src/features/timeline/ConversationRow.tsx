/** Every conversation surface draws the same classified turn rows. */
import { useMemo } from 'react';
import { useTimelineContext } from '@/features/timeline/context';
import { NewLine } from '@/features/timeline/Catchup';
import { BeforeOrchHeading } from '@/features/timeline/items/BeforeOrch';
import { MarkerLine } from '@/features/timeline/items/Marker';
import { StartLine } from '@/features/timeline/items/StartLine';
import { ItemRow } from '@/features/timeline/ItemRow';
import { RetainedMessage, RetainedMessagePage, UnsentMessage } from '@/features/timeline/RetainedMessage';
import type { Row } from '@/features/timeline/rows';
import { SideThreadLaneRow } from '@/features/timeline/SideThreadLane';
import { WorkGroup } from '@/features/timeline/Steps';
import { TurnFooter } from '@/features/timeline/TurnFooter';
import { useThreadPart } from '@/realtime/stores/thread';

function MarkersRow({ ids }: { ids: readonly string[] }) {
  const { threadId } = useTimelineContext();
  const items = useThreadPart(threadId, (view) => view.items);
  const first = items.get(ids[0] ?? '');
  const others = useMemo(() => ids.slice(1).flatMap((id) => { const item = items.get(id); return item?.kind === 'marker' ? [item] : []; }), [ids, items]);
  return first?.kind === 'marker' ? <MarkerLine item={first} others={others} /> : null;
}

function NewLineRow() {
  const { threadId } = useTimelineContext();
  return <NewLine threadId={threadId} />;
}

/** One row of the conversation. */
export function ConversationRow({ row }: { row: Row }) {
  switch (row.kind) {
    case 'retained':
      return <RetainedMessage input={row.input} />;
    case 'retainedMore':
      return <RetainedMessagePage group={row.group} />;
    case 'item':
      return <ItemRow id={row.id} answer={row.answer === true} named={row.named === true} />;
    case 'work':
      return <WorkGroup rowKey={row.key} turnId={row.turnId} ids={row.ids} last={row.last} live={row.live} only={row.only} turnIds={row.turnIds} />;
    case 'markers':
      return <MarkersRow ids={row.ids} />;
    case 'side':
      return <SideThreadLaneRow id={row.id} {...(row.closedId === undefined ? {} : { closedId: row.closedId })} {...(row.sourceTurn === undefined ? {} : { sourceTurn: row.sourceTurn })} />;
    case 'footer':
      return <TurnFooter turnId={row.turnId} inputItemId={row.inputItemId} answered={row.answered === true} lined={row.lined === true} runTurnIds={row.runTurnIds} />;
    case 'divider':
      return <NewLineRow />;
    case 'before':
      return <BeforeOrchHeading />;
    case 'start':
      return <StartLine ids={row.ids} />;
    case 'unsent':
      return <UnsentMessage inputId={row.inputId} />;
  }
}

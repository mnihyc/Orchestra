/** The thread a screen of it is drawn from. */
import { skipToken, useQuery } from '@tanstack/react-query';

import { nodeKey } from '@/api/nodes';
import type { Node, Thread } from '@/generated/api-types';
import { isThreadForScreen } from '@/features/thread/cached';
import type { ThreadView } from '@/realtime/stores/thread';

/**
 * The thread the screen is drawn from: its own once the opening has come and, until then, the row of a thread just made (or one that another
 * screen listed in full) that the places already hold. The head, the box, the way to the thread in the left bar and the frame's name of the
 * place all start from it, so that nothing of the page waits for the opening to say what the creation has already said.
 */
export function useScreenThread(threadId: string, view: ThreadView): { row: Thread | null; thread: Thread | null } {
  const held = useQuery<Node>({ queryKey: nodeKey(threadId), queryFn: skipToken }).data;
  const row = isThreadForScreen(view.thread, threadId) ? view.thread : null;
  const thread = row ?? (view.loaded === 'none' && view.error === null && view.closed === null && isThreadForScreen(held, threadId) ? held : null);
  return { row, thread };
}

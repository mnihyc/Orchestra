/** The read behind a topic's list of threads: one definition for the list and for the reads its page starts first. */
import { everythingQuery } from '@/api/everything';

/** `reader` names the session (`<user>:<reader version>`), `q` is the search text as it stands in the box, and
 * `participating` the list's own choice. */
export const topicThreadsQuery = (reader: string, topicId: string, q: string, participating: boolean) =>
  everythingQuery(reader, topicId, { scope: 'mine', kinds: ['thread'], q, owner: null, createdFrom: '', createdTo: '',
    sort: 'created', direction: 'asc', showArchived: true, participating });

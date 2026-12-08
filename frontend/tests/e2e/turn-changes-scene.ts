/** One scene of what a turn changed, for the cases and for looking at the screens: the first turn has tool edits (a file created and then edited with nothing, one edited)
 * and files a command wrote, among the paths the server observed; the second turn was not observed and has one tool edit. */
import type { EnvironmentChange } from '../../src/generated/api-types.ts';
import { agentMessage, change, command, fileChange, turn, userMessage } from '../doubles/thread-rows.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import type { Rows } from '../doubles/threads.ts';

export const SCENE_MAIN = '01a23cb6-0000-7000-8000-000000000000';

const lines = `@@ -0,0 +1,22 @@\n${Array.from({ length: 22 }, (_, index) => `+export const line${index} = ${index};`).join('\n')}\n`;

/** The paths turn one's observation names: the two files tools wrote and two a command wrote. */
export const OBSERVED = ['web/slugify.js', 'web/README.md', 'web/csvjoin.js', 'web/package.json'];

export function sceneRows(): Rows {
  const at = (minutes: number) => new Date(Date.parse('2026-12-03T10:00:00Z') + minutes * 60_000).toISOString();
  const done = (id: string, ordinal: number, inputId: string, startedAt: string, completedAt: string) => turn(id, { ordinal, state: 'completed', inputId, startedAt, completedAt });
  return {
    items: [
      userMessage('u1', 'Make the slugify module with its test', { author: ADA, turn: 't1', inputId: 'in-1', at: at(0) }),
      fileChange('f-create', { turn: 't1', at: at(1), changes: [change('web/slugify.js', lines, { change: 'add' })] }),
      fileChange('f-empty', { turn: 't1', at: at(2), changes: [change('web/slugify.js', '', { change: 'modify' })] }),
      command('c-shell', { turn: 't1', at: at(3), command: "cat > web/csvjoin.js <<'EOF'", exit: 0 }),
      fileChange('f-readme', { turn: 't1', at: at(4), changes: [change('web/README.md', '@@ -1 +1,2 @@\n-# Web\n+# Web\n+Slugify and csvjoin.\n')] }),
      agentMessage('a1', 'Built slugify and csvjoin, and the README.', { turn: 't1', at: at(5) }),
      userMessage('u2', 'Add a later helper', { author: ADA, turn: 't2', inputId: 'in-2', at: at(10) }),
      fileChange('f-later', { turn: 't2', at: at(11), changes: [change('web/later.ts', '@@ -0,0 +1 @@\n+export const later = 1;\n', { change: 'add' })] }),
      agentMessage('a2', 'Added the helper.', { turn: 't2', at: at(12) }),
    ],
    turns: [
      { ...done('t1', 1, 'in-1', at(0), at(5)), files_changed: 4, files_changed_paths: OBSERVED, files_changed_complete: true },
      done('t2', 2, 'in-2', at(10), at(12)),
    ],
  };
}

/** What the changes read answers from the tool calls: every edit of the scene. */
export function sceneChanges(thread: string): { changes: EnvironmentChange[] } {
  const rows = sceneRows().items ?? [];
  const changes = rows.flatMap((item): EnvironmentChange[] => item.kind === 'tool_call' && item.payload.tool.kind === 'file_change'
    ? item.payload.tool.changes.map((one) => ({ ...one, item_id: item.id, thread_id: thread, at: item.updated_at })) : []);
  return { changes };
}

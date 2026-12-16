/** A turn that was stopped or failed keeps what the agent had written in view, above the line that says how the turn ended. */
import { describe, expect, it } from 'vitest';

import type { Item } from '@/generated/api-types';
import { buildRows, classifyAgentMessages, type Row, type RowOptions } from '@/features/timeline/rows';
import { EMPTY_VIEW, type ThreadView, viewFromRows } from '@/realtime/stores/thread';

import { me, userRef } from '../doubles/fixtures';
import { agentMessage, command, reasoning, turn, userMessage } from '../doubles/thread-rows';

const ADA = userRef(me(1, 'ada', 'Ada Lovelace'));
const options: RowOptions = { detail: 'normal', hideHistory: false, meId: null };

function viewOf(items: Item[], state: 'completed' | 'interrupted' | 'failed' | 'running'): ThreadView {
  const numbered = items.map((item, index) => ({ ...item, seq_created: index + 1, seq_updated: index + 1 }));
  return viewFromRows(EMPTY_VIEW, { items: numbered, turns: [turn('t1', { ordinal: 1, state, inputId: 'u-input' })], inputs: [], thread: null }, false);
}

/** What the walked thread held: a count the agent was writing line by line as commentary, with a thought before it. */
const written = (): Item[] => [
  userMessage('person', 'Count to three thousand', { author: ADA, turn: 't1' }),
  reasoning('thought', 'Thinking about the count', { turn: 't1' }),
  agentMessage('numbers', '1\n2\n3\n4', { turn: 't1', phase: 'commentary' }),
];
const kinds = (rows: Row[]): string[] => rows.map((row) => `${row.kind}${row.kind === 'item' ? `:${row.id}` : ''}`);

describe('the text of a turn that was stopped', () => {
  it('stands above the line that says it was stopped, not inside it', () => {
    const rows = buildRows(viewOf(written(), 'interrupted'), options);
    expect(kinds(rows)).toEqual(['item:person', 'item:numbers', 'work', 'footer']);
    expect(rows.find((row) => row.kind === 'work')).toMatchObject({ last: true, ids: ['thought'] });
  });

  it('stands there when the turn failed', () => {
    expect(kinds(buildRows(viewOf(written(), 'failed'), options))).toEqual(['item:person', 'item:numbers', 'work', 'footer']);
  });

  it('stands alone when the turn had no other work, and the footer says who stopped it', () => {
    const rows = buildRows(viewOf(written().filter((item) => item.id !== 'thought'), 'interrupted'), options);
    expect(kinds(rows)).toEqual(['item:person', 'item:numbers', 'footer']);
    expect(rows.at(-1)).not.toHaveProperty('lined');
  });

  it('stays in the line of a turn that completed, where it is a sentence between the steps', () => {
    const rows = buildRows(viewOf(written(), 'completed'), options);
    expect(kinds(rows)).toEqual(['item:person', 'work', 'footer']);
    expect(rows.find((row) => row.kind === 'work')).toMatchObject({ ids: ['thought', 'numbers'] });
  });

  it('is not moved when a tool ran after it: only what was written after the last step is in view', () => {
    const items = [...written(), command('late', { command: 'ls', output: 'ok', exit: 0, turn: 't1' })];
    const rows = buildRows(viewOf(items, 'interrupted'), options);
    expect(kinds(rows)).toEqual(['item:person', 'work', 'footer']);
  });

  it('is told apart from the answer of a finished turn in the classification', () => {
    const { answers, visible } = classifyAgentMessages(viewOf(written(), 'interrupted'));
    expect(answers.size).toBe(0);
    expect(visible.has('numbers')).toBe(true);
  });
});

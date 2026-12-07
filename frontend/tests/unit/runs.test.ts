/** A run: the turn somebody started and every turn that its background work woke, up to the next turn somebody started; and how the conversation draws it. */
import { describe, expect, it } from 'vitest';
import type { Item, MarkerPayload, Turn } from '@/generated/api-types';
import { buildRows, type Row, type RowOptions } from '@/features/timeline/rows';
import { buildRuns } from '@/features/timeline/runs';
import { EMPTY_VIEW, viewFromRows, type ThreadView } from '@/realtime/stores/thread';
import { me, userRef } from '../doubles/fixtures';
import { agentMessage, command, marker, turn, userMessage } from '../doubles/thread-rows';

const ADA = userRef(me(1, 'ada', 'Ada Lovelace'));
const OPTIONS: RowOptions = { detail: 'normal', hideHistory: false, meId: null };
const wake = (id: string, inTurn: string, input: string, label = 'Build slugify', admitted = true): Item => marker(id, { marker: 'background_wake', data: { admitted, input_id: input,
  causes: [{ id: `${id}-task`, kind: 'subagent', label, state: 'completed', can_end: false, exit_code: null, name: null, nickname: null, native_item_ref: 'x' }] } } as unknown as MarkerPayload, { turn: admitted ? inTurn : null });
const t = (id: string, ordinal: number, input: string, start: number, end: number, more: Partial<Turn> = {}): Turn => ({ ...turn(id, { ordinal, state: 'completed', inputId: input,
  startedAt: new Date(Date.parse('2026-12-04T06:00:00Z') + start * 1000).toISOString(), completedAt: new Date(Date.parse('2026-12-04T06:00:00Z') + end * 1000).toISOString() }), ...more });
function viewOf(items: Item[], turns: Turn[]) {
  const numbered = items.map((item, index) => ({ ...item, seq_created: index + 1, seq_updated: index + 1 }));
  return viewFromRows(EMPTY_VIEW, { items: numbered, turns, inputs: [], thread: null }, false);
}
const work = (rows: Row[]) => rows.filter((row) => row.kind === 'work');
const rows = (all: Row[]) => all.flatMap((row) => row.kind === 'item' ? [row.id] : []);
const footers = (rows: Row[]) => rows.flatMap((row) => row.kind === 'footer' ? [row.turnId] : []);

/** One message; its turn ends with work in the background; three turns follow by themselves. */
function woken(): { items: Item[]; turns: Turn[] } {
  return {
    items: [
      userMessage('ask', 'Build three modules', { author: ADA, turn: 't1', inputId: 'in1' }),
      command('c1', { command: 'ls', exit: 0, turn: 't1' }),
      agentMessage('say1', 'I will pick this up when the sub-agents finish', { turn: 't1', phase: 'final' }),
      wake('w2', 't2', 'in2', 'Main loop'),
      command('c2', { command: 'node --test', exit: 0, turn: 't2' }),
      agentMessage('say2', 'The loop is done', { turn: 't2', phase: 'final' }),
      wake('w3', 't3', 'in3', 'Build slugify'),
      command('c3', { command: 'cat slugify.js', exit: 0, turn: 't3' }),
      agentMessage('say3', 'All three modules are written', { turn: 't3', phase: 'final' }),
    ],
    turns: [t('t1', 1, 'in1', 0, 31), t('t2', 2, 'in2', 75, 80), t('t3', 3, 'in3', 150, 154)],
  };
}

describe('what a run is', () => {
  it('is one turn where no background work woke another', () => {
    const { runs } = buildRuns(viewOf([], [t('t1', 1, 'in1', 0, 5), t('t2', 2, 'in2', 10, 20)]));
    expect(runs.map((run) => run.turnIds)).toEqual([['t1'], ['t2']]);
  });
  it('holds the three turns that background work woke, in order', () => {
    const { items, turns } = woken();
    const { runs, of } = buildRuns(viewOf(items, turns));
    expect(runs.map((run) => run.turnIds)).toEqual([['t1', 't2', 't3']]);
    expect(of.get('t3')?.id).toBe('t1');
    expect([...runs[0]?.wakes ?? []]).toEqual([['t2', 'w2'], ['t3', 'w3']]);
  });
  it('ends at a message a person sent, which starts a new run that the next wake joins', () => {
    const { items, turns } = woken();
    const more = [...items, userMessage('again', 'Count to three', { author: ADA, turn: 't4', inputId: 'in4' }), wake('w5', 't5', 'in5')];
    const { runs } = buildRuns(viewOf(more, [...turns, t('t4', 4, 'in4', 200, 210), t('t5', 5, 'in5', 220, 225)]));
    expect(runs.map((run) => run.turnIds)).toEqual([['t1', 't2', 't3'], ['t4', 't5']]);
  });
  it('starts with a schedule\'s turn, which no wake marker names', () => {
    const scheduled = userMessage('tick', 'Check the build', { author: ADA, turn: 't2', inputId: 'in2', source: 'system' });
    const { runs } = buildRuns(viewOf([scheduled], [t('t1', 1, 'in1', 0, 5), t('t2', 2, 'in2', 10, 20)]));
    expect(runs.map((run) => run.turnIds)).toEqual([['t1'], ['t2']]);
  });
  it('knows a woken turn by the input its marker names when the marker stands outside the turn', () => {
    const outside = wake('w2', 'none', 'in2');
    const { runs } = buildRuns(viewOf([{ ...outside, turn_id: null }], [t('t1', 1, 'in1', 0, 5), t('t2', 2, 'in2', 10, 20)]));
    expect(runs.map((run) => run.turnIds)).toEqual([['t1', 't2']]);
  });
  it('does not take a wake that is still held as a turn', () => {
    const { runs } = buildRuns(viewOf([wake('w2', 't2', 'in2', 'x', false)], [t('t1', 1, 'in1', 0, 5), t('t2', 2, 'in2', 10, 20)]));
    expect(runs.map((run) => run.turnIds)).toEqual([['t1'], ['t2']]);
  });
});

describe('how the conversation draws a run', () => {
  it('is one work line with every step and each wake, the said text where it was written, and one end card', () => {
    const { items, turns } = woken();
    const rows = buildRows(viewOf(items, turns), OPTIONS);
    expect(work(rows)).toHaveLength(1);
    // What was said at the end of the turns before the last stands in the line at its place among the steps; the last answer stands below it.
    expect(work(rows)[0]).toMatchObject({ turnId: 't1', ids: ['c1', 'say1', 'w2', 'c2', 'say2', 'w3', 'c3'], turnIds: ['t1', 't2', 't3'], last: true, live: false });
    expect(rows.flatMap((row) => row.kind === 'item' ? [row.id] : [])).toEqual(['ask', 'say3']);
    expect(rows.find((row) => row.kind === 'item' && row.id === 'say3')).toMatchObject({ answer: true });
    expect(footers(rows)).toEqual(['t3']);
    expect(rows.find((row) => row.kind === 'footer')).toMatchObject({ runTurnIds: ['t1', 't2', 't3'] });
  });
  it('keeps the end card of a turn that did not complete', () => {
    const { items, turns } = woken();
    const stopped = turns.map((one) => one.id === 't2' ? { ...one, state: 'interrupted' as const } : one);
    expect(footers(buildRows(viewOf(items, stopped), OPTIONS))).toEqual(['t2', 't3']);
  });
  it('leaves the text of a turn in view while no turn has begun after it, and takes it into the line when one does', () => {
    const { items, turns } = woken();
    const before = buildRows(viewOf(items.slice(0, 3), turns.slice(0, 1)), OPTIONS);
    expect(rows(before)).toEqual(['ask', 'say1']);
    expect(work(before)[0]?.ids).toEqual(['c1']);
    const after = buildRows(viewOf(items.slice(0, 6), turns.slice(0, 2)), OPTIONS);
    expect(rows(after)).toEqual(['ask', 'say2']);
    expect(work(after)[0]?.ids).toEqual(['c1', 'say1', 'w2', 'c2']);
  });
  it('is live while its last turn runs, and its first turn alone is as it was', () => {
    const { items, turns } = woken();
    const running = turns.map((one) => one.id === 't3' ? { ...one, state: 'running' as const, completed_at: null } : one);
    expect(work(buildRows(viewOf(items, running), OPTIONS))[0]).toMatchObject({ last: true, live: true });
    const alone = buildRows(viewOf(items.slice(0, 3), turns.slice(0, 1)), OPTIONS);
    expect(work(alone)[0]).toMatchObject({ ids: ['c1'], last: true, only: true });
    expect(work(alone)[0]?.turnIds).toBeUndefined();
    expect(footers(alone)).toEqual(['t1']);
  });
  it('draws a person\'s message between two woken turns as its own run', () => {
    const { items, turns } = woken();
    const more = [...items, userMessage('again', 'Count', { author: ADA, turn: 't4', inputId: 'in4' }), command('c4', { command: 'seq 3', exit: 0, turn: 't4' }),
      agentMessage('say4', 'One two three', { turn: 't4', phase: 'final' })];
    const rows = buildRows(viewOf(more, [...turns, t('t4', 4, 'in4', 200, 210)]), OPTIONS);
    expect(work(rows).map((row) => row.ids)).toEqual([['c1', 'say1', 'w2', 'c2', 'say2', 'w3', 'c3'], ['c4']]);
    expect(footers(rows)).toEqual(['t3', 't4']);
  });
  it('draws every turn as it ran where the work is not folded, with one end card for the run', () => {
    const { items, turns } = woken();
    const rows = buildRows(viewOf(items, turns), { ...OPTIONS, detail: 'verbose' });
    expect(work(rows)).toHaveLength(0);
    expect(rows.flatMap((row) => row.kind === 'item' ? [row.id] : [])).toContain('w2');
    expect(footers(rows)).toEqual(['t3']);
  });
});

describe('the end card of a run that is not over', () => {
  const withWork = (state: 'running' | 'completed') => {
    const view = viewOf(woken().items.slice(0, 3), [t('t1', 1, 'in1', 0, 31)]);
    return { ...view, thread: { background: { tasks: [{ id: 'x', state, kind: 'subagent', item_id: 'i', turn_id: 't1', input_id: 'in1', label: 'x', author: null, can_end: false, end_id: null, lost_at: null }], setting: true, effective: true, held_completions: 0, refresh_deferred: false },
      current_turn_id: null, archived: false, state: 'idle' } as unknown as ThreadView['thread'], closed: null };
  };
  it('has no end card while background work runs and no turn does', () => {
    expect(footers(buildRows(withWork('running'), OPTIONS))).toEqual([]);
    expect(footers(buildRows(withWork('running'), { ...OPTIONS, detail: 'verbose' }))).toEqual([]);
  });
  it('has its end card once the work is over', () => {
    expect(footers(buildRows(withWork('completed'), OPTIONS))).toEqual(['t1']);
  });
  it('keeps the ending of a turn that was stopped, whatever still runs', () => {
    const view = withWork('running');
    const stopped = { ...view, turns: new Map([['t1', { ...view.turns.get('t1')!, state: 'interrupted' as const }]]) };
    expect(footers(buildRows(stopped, OPTIONS))).toEqual(['t1']);
  });
});

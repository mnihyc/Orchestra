/** What each item of a thread is to the reader (conversation, work or diagnostics), and what that leaves of a new thread's first turn in each way of reading. */
import { describe, expect, it } from 'vitest';

import type { AgentRef, Item, MarkerPayload, ProviderRef } from '@/generated/api-types';
import { rowKind, type RowKind } from '@/features/timeline/rowKinds';
import { buildRows, type Row, type RowOptions } from '@/features/timeline/rows';
import { EMPTY_VIEW, viewFromRows } from '@/realtime/stores/thread';

import { me, userRef } from '../doubles/fixtures';
import { agentMessage, announcement, approvalItem, command, errorItem, marker, plan, reasoning, turn, userMessage } from '../doubles/thread-rows';

const ADA = userRef(me(1, 'ada', 'Ada Lovelace'));
const AT = '2026-10-01T10:00:00.000Z';
const AGENT = { id: 'agent-1', name: 'Codex', address: 'acme.codex', disabled: false, harness: 'codex', harness_kind: 'codex', machine: null } as unknown as AgentRef;
const PROVIDER = { id: 'provider-1', name: 'OpenAI-API-R4', address: 'acme.openai', harness: null, harness_kind: null, kind: 'api', placement: 'managed', status: 'ready' } as unknown as ProviderRef;

/** A report of the harness, as the adapters make it. */
function report(change: string, value: unknown, more: Record<string, unknown> = {}, id = `report-${change}`): Item {
  return marker(id, { marker: 'harness_changed', data: { program: 'Codex', change, subject: null, previous: { state: 'unsupported' }, value,
    expected: { state: 'unsupported' }, changed: false, diverged: false, next_turn: false, turn_id: null, reported_at: AT, ...more } } as unknown as MarkerPayload);
}
const history = (id: string, payload: unknown): Item => marker(id, payload as MarkerPayload);
const created = (): Item => history('created', { marker: 'created', data: { by: ADA, agent: null, provider: null, environment: null, model: null, effort: null } });
const prepared = (): Item => history('prepared', { marker: 'source_prepared', data: { by: ADA, directory: 'repo', branch: null, head: null, job_id: 'job-1' } });
const started = (resumed = false, id = 'started'): Item => history(id, { marker: 'segment_started', data: { agent: AGENT, provider: PROVIDER, ordinal: 1, resumed, segment_id: 'segment-1' } });

describe('the kind of an item', () => {
  const table: [string, Item, RowKind][] = [
    // The conversation: what people and the agent say, what waits for a person, an error, and a contradiction.
    ['a message of a person', userMessage('u', 'hello', { author: ADA }), 'conversation'],
    ['an answer of the agent', agentMessage('a', 'ready'), 'conversation'],
    ['an announcement', announcement('n', { title: 'Maintenance', body: 'Tonight', from: ADA }), 'conversation'],
    ['an error', errorItem('e', 'The model was rerouted', { code: 'model_rerouted' }), 'conversation'],
    ['an approval that waits', approvalItem('p', 'approval-1'), 'conversation'],
    ['a thread created', created(), 'conversation'],
    ['a source prepared', prepared(), 'conversation'],
    ['an agent started', started(), 'conversation'],
    ['a thread renamed', history('renamed', { marker: 'renamed', data: { by: ADA, from: 'a', to: 'b' } }), 'conversation'],
    ['a setting that differs from the request', report('model', 'gpt-6', { diverged: true, next_turn: true }), 'conversation'],
    ['an MCP server that failed to start', report('mcp_startup', { status: 'failed', message: 'no such file' }, {}, 'mcp-failed'), 'conversation'],
    ['a hook that blocked the action', report('hook', { status: 'blocked' }), 'conversation'],
    ['a hook that failed', report('hook', { status: 'failed' }, {}, 'hook-failed'), 'conversation'],
    ['a rate limit that rejected requests', report('rate_limit', { status: 'rejected' }), 'conversation'],
    ['a rate limit warning', report('rate_limit', { status: 'allowed_warning' }, {}, 'rate-warning'), 'conversation'],
    ['managed launch settings that differ', report('managed_settings_readback', { status: 'mismatch' }), 'conversation'],
    ['an event that says the session lost its writes', report('system_event', { kind: 'session_writes_lost' }), 'conversation'],
    ['an event that says a response was refused', report('system_event', { kind: 'model_refusal_no_fallback' }, {}, 'refused'), 'conversation'],
    // The work: what the agent did in a turn.
    ['reasoning', reasoning('r', 'Thinking'), 'work'],
    ['a plan', plan('pl', []), 'work'],
    ['a command', command('c', { command: 'ls', output: '', exit: 0 }), 'work'],
    ['an approval that was decided', { ...approvalItem('decided', 'approval-2'), status: 'approved' }, 'work'],
    ['a conversation that was compacted', history('compacted', { marker: 'compacted', data: { duration_ms: null } }), 'conversation'],
    ['a compaction the harness reported', report('context_compaction', { duration_ms: null }), 'conversation'],
    ['the context given to the agent', history('context', { marker: 'orch_context', data: { model_input_id: 'input-1', purpose: 'input' } }), 'work'],
    // Diagnostics: the program's own state.
    ['the session status', report('session_status', { type: 'active', active_flags: [] }), 'diagnostics'],
    ['the session going idle', report('session_status', { type: 'idle', active_flags: [] }, {}, 'idle'), 'diagnostics'],
    ['an MCP server starting', report('mcp_startup', { status: 'starting', message: null }, { subject: 'orch' }, 'mcp-starting'), 'diagnostics'],
    ['an MCP server ready', report('mcp_startup', { status: 'ready', message: null }, { subject: 'orch' }, 'mcp-ready'), 'diagnostics'],
    ['the collaboration mode', report('collaboration_mode', { mode: 'default', settings: { model: 'gpt-6-luna', reasoning_effort: 'medium' } }, { next_turn: true }), 'diagnostics'],
    ['the collaboration instructions', report('collaboration_instructions', null, { next_turn: true }), 'diagnostics'],
    ['the effort echoed back after a person chose it', report('effort', 'medium', { next_turn: true }), 'diagnostics'],
    ['the model echoed back after a person chose it', report('model', 'gpt-6-luna', { next_turn: true }, 'model-echo'), 'diagnostics'],
    ['the approval mode', report('approval_mode', { policy: 'never' }), 'diagnostics'],
    ['the sandbox mode', report('sandbox_mode', { type: 'workspaceWrite' }), 'diagnostics'],
    ['the environment connection', report('environment_connection', 'connected'), 'diagnostics'],
    ['reply buffering', report('reply_buffering', { show_ui: false }), 'diagnostics'],
    ['a native goal', report('native_goal', { status: 'active' }), 'diagnostics'],
    ['the session closing', report('session_lifecycle', 'closed'), 'diagnostics'],
    ['the managed launch settings as the program reports them', report('managed_settings_readback', { status: 'reported' }, {}, 'readback-ok'), 'diagnostics'],
    ['a managed setting that was read back', report('managed_setting', 'on', { subject: 'fast' }), 'diagnostics'],
    ['a hook that ran', report('hook', { status: 'completed' }, { subject: 'preToolUse' }, 'hook-ran'), 'diagnostics'],
    ['a notice of the program', report('system_event', { kind: 'notification', title: 'Indexed' }, {}, 'notice'), 'diagnostics'],
    ['a rate limit that allows requests', report('rate_limit', { status: 'allowed' }, {}, 'rate-ok'), 'diagnostics'],
    ['a program mode of a protocol agent', report('mode', 'code'), 'diagnostics'],
    ['the settings of a protocol agent', report('settings', { temperature: 0.2 }), 'diagnostics'],
    ['an event that is not recognised', report('unrecognized_event', { count: 1 }, { subject: 'warning' }), 'diagnostics'],
    ['the read state of a Codex thread, not recognised', report('unrecognized_event', { count: 1 }, { subject: 'thread/readState/changed' }, 'read-state'), 'diagnostics'],
  ];

  it.each(table)('is named for %s', (_label, item, kind) => {
    expect(rowKind(item)).toBe(kind);
  });
});

const options = (more: Partial<RowOptions> = {}): RowOptions => ({ detail: 'normal', hideHistory: false, meId: null, ...more });

function viewOf(items: Item[], turns = [turn('t1', { ordinal: 1, state: 'completed', inputId: 'u-input' })]) {
  const numbered = items.map((item, index) => ({ ...item, seq_created: index + 1, seq_updated: index + 1 }));
  return viewFromRows(EMPTY_VIEW, { items: numbered, turns, inputs: [], thread: null }, false);
}

const ids = (rows: Row[]): string[] => rows.flatMap((row) => row.kind === 'item' ? [row.id] : row.kind === 'markers' || row.kind === 'start' || row.kind === 'work' ? [...row.ids] : []);

/** What the owner saw on a new thread with one "hello", in the order it was made. */
function firstTurn(): Item[] {
  return [
    created(), prepared(), started(),
    report('mcp_startup', { status: 'starting', message: null }, { subject: 'orch' }, 'mcp-starting'),
    report('mcp_startup', { status: 'ready', message: null }, { subject: 'orch' }, 'mcp-ready'),
    report('collaboration_mode', { mode: 'default', settings: { model: 'gpt-6-luna', reasoning_effort: 'medium' } }, { next_turn: true }),
    report('effort', 'medium', { next_turn: true }),
    report('collaboration_instructions', null, { next_turn: true }),
    report('session_status', { type: 'active', active_flags: [] }, {}, 'active'),
    report('unrecognized_event', { count: 1 }, { subject: 'warning' }),
    { ...userMessage('hello', 'hello', { author: ADA, turn: 't1' }) },
    agentMessage('answer', 'ready', { turn: 't1' }),
    report('unrecognized_event', { count: 1 }, { subject: 'thread/readState/changed', turn_id: 't1' }, 'read-state'),
    report('session_status', { type: 'idle', active_flags: [] }, { turn_id: 't1' }, 'idle'),
  ];
}

describe('the first turn of a new thread', () => {
  it.each(['normal', 'verbose'] as const)('is the start line, the message and the answer in %s reading', (detail) => {
    const rows = buildRows(viewOf(firstTurn()), options({ detail }));
    expect(rows.filter((row) => row.kind !== 'footer').map((row) => row.kind)).toEqual(['start', 'item', 'item']);
    expect(rows[0]).toMatchObject({ kind: 'start', ids: ['created', 'prepared', 'started'] });
    expect(ids(rows)).toEqual(['created', 'prepared', 'started', 'hello', 'answer']);
  });

  it('shows every line of it, the beginning one by one, when diagnostics are asked for', () => {
    const rows = buildRows(viewOf(firstTurn()), options({ detail: 'diagnostics' }));
    expect(rows.some((row) => row.kind === 'start')).toBe(false);
    expect(ids(rows)).toEqual(firstTurn().map((item) => item.id));
  });

  it('keeps its footer after the answer although the status lines that follow it are not drawn', () => {
    const rows = buildRows(viewOf(firstTurn()), options());
    expect(rows.at(-1)).toMatchObject({ kind: 'footer', turnId: 't1' });
  });

  it('stands as ordinary lines when no agent was started, and when the session was only resumed', () => {
    const lonely = buildRows(viewOf([created(), prepared()], []), options());
    expect(lonely.map((row) => row.kind)).toEqual(['markers']);
    expect(ids(lonely)).toEqual(['created', 'prepared']);
    const resumed = buildRows(viewOf([created(), started(true)], []), options());
    expect(resumed.some((row) => row.kind === 'start')).toBe(false);
  });

  it('leaves no start line where the history of the thread is hidden', () => {
    const rows = buildRows(viewOf(firstTurn()), options({ hideHistory: true }));
    expect(ids(rows)).toEqual(['hello', 'answer']);
  });
});

describe('an answer that is said twice', () => {
  const said = (first: Item, second: Item): string[] => ids(buildRows(viewOf([userMessage('hello', 'hello', { author: ADA, turn: 't1' }), first, second]), options()));

  it('stands once, as the answer, when a message that is not the answer is repeated by a later message of the turn', () => {
    expect(said(agentMessage('said', 'ready', { turn: 't1', phase: 'commentary' }), agentMessage('answer', 'ready', { turn: 't1', phase: 'final' }))).toEqual(['hello', 'answer']);
  });

  it('gives the answer of the turn to the message that stays', () => {
    const rows = buildRows(viewOf([userMessage('hello', 'hello', { author: ADA, turn: 't1' }),
      agentMessage('said', 'ready', { turn: 't1', phase: 'commentary' }), agentMessage('answer', 'ready', { turn: 't1', phase: 'final' })]), options());
    expect(rows.find((row) => row.kind === 'item' && row.id === 'answer')).toMatchObject({ answer: true });
  });

  it('keeps both when the texts differ, or when they are of two turns', () => {
    expect(said(agentMessage('said', 'working on it', { turn: 't1', phase: 'commentary' }), agentMessage('answer', 'ready', { turn: 't1', phase: 'final' }))).toEqual(['hello', 'said', 'answer']);
    const turns = [turn('t1', { ordinal: 1, state: 'completed', inputId: 'u-input' }), turn('t2', { ordinal: 2, state: 'completed', inputId: 'u2-input' })];
    const rows = buildRows(viewOf([agentMessage('first', 'ok', { turn: 't1', phase: 'commentary' }), agentMessage('second', 'ok', { turn: 't2', phase: 'final' })], turns), options());
    expect(ids(rows)).toEqual(['first', 'second']);
  });

  it('never hides a message that was given as the answer', () => {
    expect(said(agentMessage('one', 'ready', { turn: 't1', phase: 'final' }), agentMessage('two', 'ready', { turn: 't1', phase: 'final' }))).toEqual(['hello', 'one', 'two']);
  });

  it.each([false, true])('keeps separate equal commentary around a tool retry with diagnostics %s', (diagnostics) => {
    const items = [agentMessage('before', 'Running checks', { turn: 't1', phase: 'commentary' }),
      command('check', { command: 'check', output: 'retry', exit: 1, turn: 't1' }),
      agentMessage('retry', 'Running checks', { turn: 't1', phase: 'commentary' })];
    expect(ids(buildRows(viewOf(items), options({ detail: diagnostics ? 'diagnostics' : 'normal' })))).toEqual(['before', 'check', 'retry']);
  });

  it('keeps both native messages available in Diagnostics when the final repeats commentary', () => {
    const items = [agentMessage('said', 'ready', { turn: 't1', phase: 'commentary' }), agentMessage('answer', 'ready', { turn: 't1', phase: 'final' })];
    expect(ids(buildRows(viewOf(items), options({ detail: 'diagnostics' })))).toEqual(['said', 'answer']);
  });

  it('keeps earlier commentary stable while a later answer streams through equal partial text', () => {
    expect(said(agentMessage('said', 'ready', { turn: 't1', phase: 'commentary' }), agentMessage('answer', 'ready', { turn: 't1', phase: 'final', status: 'in_progress' }))).toEqual(['hello', 'said', 'answer']);
    expect(said(agentMessage('said', 'ready', { turn: 't1', phase: 'commentary' }), agentMessage('answer', 'ready to continue', { turn: 't1', phase: 'final', status: 'in_progress' }))).toEqual(['hello', 'said', 'answer']);
  });

  it.each([
    [' ready', 'ready'],
    ['ready ', 'ready'],
    ['ready', 'ready\n'],
    ['    code', 'code'],
  ])('preserves meaningful whitespace when comparing completed commentary %j and final %j', (commentary, final) => {
    expect(said(agentMessage('said', commentary, { turn: 't1', phase: 'commentary' }), agentMessage('answer', final, { turn: 't1', phase: 'final' }))).toEqual(['hello', 'said', 'answer']);
  });

  it('keeps commentary that is still arriving even when a completed final has equal text', () => {
    expect(said(agentMessage('said', 'ready', { turn: 't1', phase: 'commentary', status: 'in_progress' }), agentMessage('answer', 'ready', { turn: 't1', phase: 'final' }))).toEqual(['hello', 'said', 'answer']);
  });
});

describe('a report that contradicts what the person chose', () => {
  const diverged = report('effort', 'low', { diverged: true, next_turn: true, turn_id: 't1', expected: { state: 'told', value: 'high' } }, 'effort-differs');
  const notice = { ...errorItem('notice', 'Codex reported effort that differs from Orch\'s request for future turns.', { code: 'harness_diverged', turn: 't1' }),
    payload: { code: 'harness_diverged', message: 'Codex reported effort that differs from Orch\'s request for future turns.', retryable: false, details: { turn_id: 't1', change: 'effort', next_turn: true } } } as Item;
  const items = (): Item[] => [userMessage('hello', 'hello', { author: ADA, turn: 't1' }), diverged, notice, agentMessage('answer', 'ready', { turn: 't1' })];

  it('is told once, by the line of the report, and not again by the error the harness adds beside it', () => {
    expect(ids(buildRows(viewOf(items()), options()))).toEqual(['hello', 'effort-differs', 'answer']);
  });

  it('is told by both where diagnostics are asked for', () => {
    expect(ids(buildRows(viewOf(items()), options({ detail: 'diagnostics' })))).toEqual(['hello', 'effort-differs', 'notice', 'answer']);
  });

  it('leaves an error of the turn alone when no report stands beside it', () => {
    const lone = [userMessage('hello', 'hello', { author: ADA, turn: 't1' }), notice, agentMessage('answer', 'ready', { turn: 't1' })];
    expect(ids(buildRows(viewOf(lone), options()))).toEqual(['hello', 'notice', 'answer']);
  });

  it.each(['normal', 'verbose'] as const)('keeps actionable harness reports visible when history is hidden in %s reading', (detail) => {
    const failures = [
      { change: 'effort', value: 'low', more: { diverged: true }, code: 'harness_diverged' },
      { change: 'mcp_startup', value: { status: 'failed', message: 'The server could not start' }, more: { subject: 'Source catalog' }, code: 'mcp_server_failed' },
    ];
    for (const failure of failures) {
      const problem = report(failure.change, failure.value, { ...failure.more, turn_id: 't1' }, 'actionable-report');
      const error = { ...errorItem('paired-notice', 'The program needs attention', { code: failure.code, turn: 't1' }),
        payload: { code: failure.code, message: 'The program needs attention', retryable: false, details: { turn_id: 't1', change: failure.change, ...(failure.change === 'mcp_startup' ? { server: 'Source catalog' } : {}) } } } as Item;
      const source = viewOf([userMessage('hello', 'hello', { author: ADA, turn: 't1' }), problem, error, agentMessage('answer', 'ready', { turn: 't1' })]);
      expect(ids(buildRows(source, options({ detail, hideHistory: true })))).toEqual(['hello', 'actionable-report', 'answer']);
    }
  });

  it('keeps compaction visible when ordinary thread history is hidden', () => {
    const compacted = history('compacted', { marker: 'compacted', data: { duration_ms: null } });
    expect(ids(buildRows(viewOf([compacted]), options({ hideHistory: true })))).toEqual(['compacted']);
  });

  const subjects = [
    ['server', 'mcp_startup', 'mcp_server_failed', 'server', { status: 'failed' }],
    ['setting', 'managed_setting', 'harness_diverged', 'setting', 'workspace'],
  ] as const;

  it.each(subjects)('keeps a different %s notice while suppressing only the notice whose replacement is shown', (_label, change, code, member, value) => {
    const shown = report(change, value, { turn_id: 't1', subject: 'first', diverged: change === 'managed_setting' }, 'subject-report');
    const paired = (id: string, subject: string): Item => {
      const item = errorItem(id, 'A native failure', { code, turn: 't1' });
      if (item.kind !== 'error') throw new Error('The fixture is a notice');
      item.payload.details = { turn_id: 't1', change, [member]: subject };
      return item;
    };
    const rows = buildRows(viewOf([shown, paired('same-notice', 'first'), paired('other-notice', 'second')]), options());
    expect(ids(rows)).toEqual(['subject-report', 'other-notice']);
    const reversed = viewOf([shown, paired('other-notice', 'second'), paired('same-notice', 'first')]);
    expect(ids(buildRows(reversed, options({ hideHistory: true })))).toEqual(['subject-report', 'other-notice']);
    expect(ids(buildRows(reversed, options({ detail: 'diagnostics' })))).toEqual(['subject-report', 'other-notice', 'same-notice']);
  });

  it.each(subjects)('keeps a %s notice when either side has no subject identity', (_label, change, code, member, value) => {
    const shown = report(change, value, { turn_id: 't1', subject: 'first', diverged: change === 'managed_setting' }, 'subject-report');
    const notice = errorItem('unnamed-notice', 'A native failure', { code, turn: 't1' });
    if (notice.kind !== 'error') throw new Error('The fixture is a notice');
    notice.payload.details = { turn_id: 't1', change };
    expect(ids(buildRows(viewOf([shown, notice]), options()))).toEqual(['subject-report', 'unnamed-notice']);
    notice.payload.details = { turn_id: 't1', change, [member]: 'first' };
    const unnamed = report(change, value, { turn_id: 't1', diverged: change === 'managed_setting' }, 'unnamed-report');
    expect(ids(buildRows(viewOf([unnamed, notice]), options()))).toEqual(['unnamed-report', 'unnamed-notice']);
  });

  it('keeps an unrelated error that happens to name the same kind of change', () => {
    const item = errorItem('unrelated', 'The tool failed', { code: 'tool_failed', turn: 't1' });
    if (item.kind !== 'error') throw new Error('The fixture is an error');
    item.payload.details = { turn_id: 't1', change: 'effort' };
    expect(ids(buildRows(viewOf([diverged, item]), options()))).toEqual(['effort-differs', 'unrelated']);
  });

  it.each([false, true])('keeps an actionable report when history is hidden and diagnostics is %s', (diagnostics) => {
    expect(ids(buildRows(viewOf(items()), options({ hideHistory: true, detail: diagnostics ? 'diagnostics' : 'normal' })))).toEqual(
      diagnostics ? ['hello', 'effort-differs', 'notice', 'answer'] : ['hello', 'effort-differs', 'answer'],
    );
  });

  it.each([false, true])('keeps a failed MCP startup in a successful turn with history hidden and diagnostics %s', (diagnostics) => {
    const failure = report('mcp_startup', { status: 'failed', message: 'Credentials expired' }, { turn_id: 't1', subject: 'Source catalog' }, 'mcp-failed');
    const paired = { ...errorItem('mcp-notice', 'The MCP server failed', { code: 'mcp_server_failed', turn: 't1' }),
      payload: { code: 'mcp_server_failed', message: 'The MCP server failed', retryable: false, details: { turn_id: 't1', change: 'mcp_startup', server: 'Source catalog' } } } as Item;
    const rows = buildRows(viewOf([failure, paired, agentMessage('answer', 'ready', { turn: 't1' })]), options({ hideHistory: true, detail: diagnostics ? 'diagnostics' : 'normal' }));
    expect(ids(rows)).toEqual(diagnostics ? ['mcp-failed', 'mcp-notice', 'answer'] : ['mcp-failed', 'answer']);
    expect(rows.at(-1)).toMatchObject({ kind: 'footer', turnId: 't1' });
  });

  it('gives a requested paired notice its own visible destination without enabling unrelated diagnostics', () => {
    const rows = buildRows(viewOf(items()), options({ revealed: new Set(['notice']) }));
    expect(rows.find((row) => row.key === 'notice')).toMatchObject({ kind: 'item', id: 'notice' });
  });
});

describe('an explicitly requested item', () => {
  it('reveals an individual start marker even when lifecycle history is hidden', () => {
    const rows = buildRows(viewOf(firstTurn()), options({ hideHistory: true, revealed: new Set(['prepared']) }));
    expect(rows.find((row) => row.key === 'prepared')).toMatchObject({ kind: 'item', id: 'prepared' });
    expect(ids(rows)).toEqual(['prepared', 'hello', 'answer']);
  });

  it('reveals a diagnostic by its own key and leaves other diagnostics hidden', () => {
    const rows = buildRows(viewOf(firstTurn()), options({ revealed: new Set(['active']) }));
    expect(rows.find((row) => row.key === 'active')).toMatchObject({ kind: 'item', id: 'active' });
    expect(ids(rows)).not.toContain('idle');
  });

  it('keeps a requested work item once in its group for the shared reveal path', () => {
    const work = command('check', { command: 'check', turn: 't1', exit: 0 });
    const rows = buildRows(viewOf([work]), options({ detail: 'normal', revealed: new Set(['check']) }));
    expect(ids(rows)).toEqual(['check']);
    expect(rows.find((row) => row.kind === 'work')).toMatchObject({ ids: ['check'] });
  });
});

describe('a turn that background work woke', () => {
  const wake = marker('woken', { marker: 'background_wake', data: { admitted: true, input_id: 'wake-input', causes: [] } } as unknown as MarkerPayload, { turn: 't1' });
  const instruction = userMessage('instruction', 'Background task "Sleep 25 seconds" finished (exit unknown). Its output is in the item 01a2186b-d579-7524-a861-86c2121a3e8e.',
    { author: ADA, turn: 't1', source: 'system', inputId: 'wake-input' });
  const answer = agentMessage('answer', 'The task finished.', { turn: 't1', phase: 'final' });

  it('says it was woken by its marker and keeps the instruction to the agent to Diagnostics', () => {
    expect(ids(buildRows(viewOf([wake, instruction, answer]), options()))).not.toContain('instruction');
    expect(ids(buildRows(viewOf([wake, instruction, answer]), options({ detail: 'diagnostics' })))).toContain('instruction');
  });

  it('keeps a system message that no wake tells of', () => {
    const other = userMessage('other', 'The environment was restarted while this turn ran.', { author: ADA, turn: 't1', source: 'system', inputId: 'other-input' });
    expect(ids(buildRows(viewOf([wake, other, answer]), options()))).toContain('other');
  });
});

describe('the provider usage state in a thread', () => {
  const warning = (id: string, turnId: string, status = 'allowed_warning'): Item =>
    ({ ...report('rate_limit', { status, limit_type: 'seven_day' }, { turn_id: turnId }, id), turn_id: turnId });
  const twoTurns = [turn('t1', { ordinal: 1, state: 'completed', inputId: 'u-input' }), turn('t2', { ordinal: 2, state: 'completed', inputId: 'u2-input' })];

  it('is told once while it stays as it is, and told again when it changes', () => {
    const items = [
      userMessage('hello', 'hello', { author: ADA, turn: 't1' }), agentMessage('one', 'ok', { turn: 't1' }), warning('first', 't1'),
      userMessage('again', 'again', { author: ADA, turn: 't2' }), agentMessage('two', 'ok', { turn: 't2' }), warning('second', 't2'),
    ];
    expect(ids(buildRows(viewOf(items, twoTurns), options()))).toEqual(['hello', 'one', 'first', 'again', 'two']);
    // The same standing state is kept as it was recorded where everything is asked for.
    expect(ids(buildRows(viewOf(items, twoTurns), options({ detail: 'diagnostics' })))).toContain('second');
    const changed = [...items.slice(0, 5), warning('second', 't2', 'rejected')];
    expect(ids(buildRows(viewOf(changed, twoTurns), options()))).toContain('second');
  });

  it('never stands between two parts of the work of one turn', () => {
    const items = [
      userMessage('hello', 'hello', { author: ADA, turn: 't1' }),
      command('first', { command: 'ls', exit: 0, turn: 't1' }), warning('usage', 't1'),
      command('second', { command: 'pwd', exit: 0, turn: 't1' }), agentMessage('answer', 'ok', { turn: 't1' }),
    ];
    const rows = buildRows(viewOf(items), options());
    const work = rows.filter((row) => row.kind === 'work');
    expect(work).toHaveLength(1);
    expect(work[0]).toMatchObject({ ids: ['first', 'second'] });
    const kinds = rows.map((row) => row.kind === 'item' ? row.id : row.kind);
    expect(kinds.indexOf('usage')).toBeGreaterThan(kinds.indexOf('footer'));
  });
});

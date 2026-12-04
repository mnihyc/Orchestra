/** What the agents' button counts, how a step's own time is taken, what a change that has not run says, and how a long name is cut. */
import { describe, expect, it } from 'vitest';

import { activeAgents, agentsLabel, type AgentEntry } from '@/features/thread/agents';
import { stepRunMs } from '@/features/timeline/approvalSteps';
import { describeStep } from '@/features/timeline/titles';
import type { Approval, Item } from '@/generated/api-types';
import { i18n } from '@/i18n';
import { cutMiddle } from '@/ui/MiddleText';
import { approvalItem, command, fileChange, harnessApproval } from '../doubles/thread-rows';

const entry = (state: AgentEntry['state']): AgentEntry => ({ id: state, stream: state, turnId: null, name: state, role: null, tools: null, state, startedAt: null, durationMs: null, tokensOut: null, waiting: false, line: null, task: null });

describe('the agents that work now', () => {
  it('counts the main agent while a turn runs and each running sub-agent, and nothing else', () => {
    const entries = [entry('running'), entry('completed'), entry('failed'), entry('interrupted'), entry('recorded'), entry('lost'), entry('running')];
    expect(activeAgents(entries, false)).toBe(2);
    expect(activeAgents(entries, true)).toBe(3);
    expect(activeAgents([entry('completed'), entry('completed')], false)).toBe(0);
  });

  it('reads "Agents" without a number while none works', () => {
    expect(agentsLabel(i18n.t.bind(i18n), 0)).toBe('Agents');
    expect(agentsLabel(i18n.t.bind(i18n), 1)).toBe('1 agent');
    expect(agentsLabel(i18n.t.bind(i18n), 3)).toBe('3 agents');
  });
});

describe('a step that has not run', () => {
  it('says what it will do, not a result of nothing', () => {
    const waiting = fileChange('write', { changes: [], status: 'in_progress' });
    if (waiting.kind !== 'tool_call') throw new Error('a tool call');
    const asked = { ...waiting, payload: { ...waiting.payload, title: 'Write check-demo/a.txt' } };
    const title = describeStep(asked, i18n.t.bind(i18n));
    expect(title.text).toBe('Write check-demo/a.txt');
    expect(title.result).toBeNull();
  });

  it('keeps its result once it changed files', () => {
    const done = fileChange('write', { changes: [{ path: 'a.txt', change: 'add', added: 2, removed: 0, binary: false, diff: '+a\n+b', old_path: null, truncated: false }] });
    if (done.kind !== 'tool_call') throw new Error('a tool call');
    expect(describeStep(done, i18n.t.bind(i18n)).result).toBe('+2 −0');
  });
});

describe('a step takes the time of its run', () => {
  const started = '2026-10-01T10:00:00.000Z';
  const step = (durationMs: number | null): Extract<Item, { kind: 'tool_call' }> => {
    const item = command('ls', { command: 'ls -la', exit: durationMs === null ? undefined : 0, at: started, durationMs, ...(durationMs === null ? { status: 'in_progress' as const } : {}) });
    if (item.kind !== 'tool_call') throw new Error('a tool call');
    return item;
  };
  const decidedAt = (at: string): Extract<Item, { kind: 'approval' }> => {
    const approval: Approval = { ...harnessApproval('approval-1', { threadId: 't', itemId: 'a', title: 'ls', requester: { id: 'u', display_name: 'U', handle: 'u', avatar_url: null } as never,
      request: { request_kind: 'command', detail: { command: 'ls -la', cwd: '/', reason: null }, options: [] } as never }), created_at: started, decided_at: at, state: 'approved' };
    const item = approvalItem('a', 'approval-1', { status: 'completed' });
    if (item.kind !== 'approval') throw new Error('an approval');
    return { ...item, payload: { ...item.payload, approval } };
  };

  it('is the whole span where nothing was asked', () => {
    expect(stepRunMs(step(49_000), undefined, null)).toBe(49_000);
  });

  it('leaves out the wait for the approval, which the turn tells once', () => {
    expect(stepRunMs(step(49_000), decidedAt('2026-10-01T10:00:48.000Z'), null)).toBe(1_000);
  });

  it('counts a running step from the decision, and never from before its start', () => {
    const now = Date.parse(started) + 58_000;
    expect(stepRunMs(step(null), decidedAt('2026-10-01T10:00:48.000Z'), now)).toBe(10_000);
    expect(stepRunMs(step(null), decidedAt('2026-10-01T09:59:00.000Z'), now)).toBe(58_000);
    expect(stepRunMs(step(null), undefined, now)).toBe(58_000);
  });
});

describe('a name cut in its middle', () => {
  it('keeps the beginning and the end, and the whole text where it fits', () => {
    const cut = cutMiddle('Build slugify module in walk-demo3 and soak', 20);
    expect(cut.startsWith('Build slug')).toBe(true);
    expect(cut.endsWith('d soak')).toBe(true);
    expect(cut).toContain('…');
    expect(Array.from(cut)).toHaveLength(21);
    expect(cutMiddle('short', 20)).toBe('short');
  });

  it('tells two names that begin alike apart by their ends', () => {
    expect(cutMiddle('Build slugify in walk-demo3 and soak', 14)).not.toBe(cutMiddle('Build wordcount in walk-demo3 and soak', 14));
    expect(cutMiddle('Build slugify in walk-demo3 and soak', 14)).not.toBe(cutMiddle('Build slugify in walk-demo2 and test', 14));
  });
});

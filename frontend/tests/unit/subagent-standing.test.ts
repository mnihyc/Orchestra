/** One function says how a sub-agent stands: its head, its foot, its row and the agents list all read it. */
import { expect, it } from 'vitest';
import { subagentStanding, type SubagentTool } from '@/features/timeline/subagents';

const tool = (state: SubagentTool['state']): SubagentTool => ({ kind: 'subagent', child_stream: 'sub:1', name: 'Build slugify', role: null, prompt: 'p', state, model: null });

it('takes the roster of background work for its word when its program has closed the step that started it', () => {
  expect(subagentStanding(tool('completed'), 'completed', false, { state: 'running' })).toBe('running');
  expect(subagentStanding(tool('completed'), 'completed', false, { state: 'completed' })).toBe('completed');
  expect(subagentStanding(tool('running'), 'in_progress', false, { state: 'stopped' })).toBe('interrupted');
  expect(subagentStanding(tool('running'), 'in_progress', false, { state: 'lost' })).toBe('lost');
});

it('takes the step when the roster says nothing of it', () => {
  expect(subagentStanding(tool('running'), 'in_progress', false, undefined)).toBe('running');
  expect(subagentStanding(tool('running'), 'in_progress', true, undefined)).toBe('recorded');
  expect(subagentStanding(tool('completed'), 'completed', false, undefined)).toBe('completed');
  expect(subagentStanding(tool('failed'), 'failed', false, undefined)).toBe('failed');
  expect(subagentStanding(tool('interrupted'), 'completed', false, undefined)).toBe('interrupted');
});

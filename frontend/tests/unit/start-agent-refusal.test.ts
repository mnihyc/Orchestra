/** The New thread dialog and the composer say one thing of why an agent cannot be chosen, and say "agent program", not "harness". */
import { expect, it } from 'vitest';
import { agentChoicesOf, agentWhy } from '@/features/composer/BindingLists';
import { NO_PICKS, resolve } from '@/features/start/choices';
import { leadingAgents } from '@/features/start/ModelChoice';
import { i18n } from '@/i18n';
import { agent, arrangement, options, provider } from './start-fixtures';

const t = i18n.t.bind(i18n);
const sentence = 'This provider is a subscription of another agent program than this agent profile runs.';
const closed = { ...arrangement('separated', 1, false, 'harness_mismatch'), detail: sentence };

it('gives the same words for an agent that does not work with a provider in the dialog and in the composer', () => {
  const listed = options({ providers: [provider('p1', { agents: [agent('a1')] }), provider('p2', { agents: [agent('sub', { reason: 'harness_mismatch', arrangements: [closed] })] })] });
  const resolved = resolve(listed, NO_PICKS, { suggest: true, respectDefaults: true });
  const dialog = leadingAgents(listed, resolved).find((choice) => choice.id === 'sub');
  const composer = agentChoicesOf(listed, 'p2').find((choice) => choice.id === 'sub');
  if (dialog === undefined || composer === undefined) throw new Error('both lists name the agent');
  expect(agentWhy(dialog, t)).toBe(sentence);
  expect(agentWhy(composer, t)).toBe(agentWhy(dialog, t));
  expect(agentWhy(dialog, t)).not.toContain('harness');
});

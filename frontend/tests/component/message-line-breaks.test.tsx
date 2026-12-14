/** A single line break inside a paragraph of an agent's or a person's message is a line break on the screen; code blocks and lists keep their own rules. */
import { cleanup } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';

import { NOT_PICKING, TimelineContextValue, type TimelineContext } from '@/features/timeline/context';
import { AgentMessage } from '@/features/timeline/items/AgentMessage';
import { UserMessage } from '@/features/timeline/items/UserMessage';
import { setLocale } from '@/i18n';
import { threadWriter } from '@/realtime/stores/thread';
import { agentMessage, userMessage } from '../doubles/thread-rows';
import { me, userRef } from '../doubles/fixtures';
import { snapshot } from '../unit/continuation-fixtures';
import { show } from './support';

const ids: string[] = [];
afterEach(async () => { cleanup(); for (const id of ids.splice(0)) threadWriter.evict(id); await setLocale('en'); });

function drawn(text: string, speaker: 'agent' | 'person') {
  const source = snapshot(); const id = source.thread.id; ids.push(id);
  const item = speaker === 'agent' ? agentMessage('said', text, { turn: 't1' }) : userMessage('said', text, { author: userRef(me(1, 'ada', 'Ada')), turn: 't1' });
  threadWriter.reset(id, { ...source, items: [item] }, false);
  const context: TimelineContext = { threadId: id, threadName: source.thread.name, meId: 'ada', detail: 'normal', layout: 'one', setLayout: () => undefined,
    canInteract: true, canManage: true, live: true, lit: null, selection: NOT_PICKING };
  return show(<TimelineContextValue.Provider value={context}>{item.kind === 'agent_message' ? <AgentMessage item={item} /> : item.kind === 'user_message' ? <UserMessage item={item} /> : null}</TimelineContextValue.Provider>);
}

it.each(['agent', 'person'] as const)('draws a single line break inside %s’s paragraph as a new line, and leaves a code block as it is', (speaker) => {
  const { container } = drawn('1\n2\n3\n\n```\na\nb\n```', speaker);
  const paragraph = container.querySelector('p');
  expect(paragraph?.innerHTML).toBe('1<br>2<br>3');
  // A fenced block keeps its own rules: its lines are its own, with no break element inside.
  expect(container.querySelector('pre')?.querySelector('br')).toBeNull();
});

it('keeps a list and its items as a list of an answer where lines break', () => {
  const { container } = drawn('Steps:\n- one\n- two', 'agent');
  expect(container.querySelectorAll('li')).toHaveLength(2);
});


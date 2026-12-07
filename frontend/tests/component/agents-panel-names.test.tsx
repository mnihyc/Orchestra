/** The agents list names each sub-agent by its task, with its kind as the small second word, on one line. */
import { cleanup, screen, within } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';

import { type AgentEntry } from '@/features/thread/agents';
import { AgentsPanel } from '@/features/thread/AgentsPanel';
import { i18n } from '@/i18n';
import { show } from './support';

afterEach(() => { cleanup(); });

const entry = (more: Partial<AgentEntry>): AgentEntry => ({ id: 'one', stream: 'sub:one', turnId: 't1', name: 'Build slugify module', role: 'general-purpose', tools: 1, state: 'running',
  startedAt: new Date(Date.now() - 187_000).toISOString(), durationMs: null, tokensOut: null, waiting: false, line: null, task: null, ...more });

it('names each sub-agent by its task, with its kind as the small second word on one line', () => {
  show(<AgentsPanel entries={[entry({}), entry({ id: 'two', name: 'Build wordcount module' })]} current={null} onMain={vi.fn()} onOpen={vi.fn()} onEnd={null} />);
  const active = screen.getByRole('region', { name: i18n.t('thread.agents.active') });
  const first = active.querySelector<HTMLElement>('[data-agent="one"] [data-overflow-text]');
  expect(first).toHaveTextContent('Build slugify module');
  expect(active.querySelector('[data-agent="two"] [data-overflow-text]')).toHaveTextContent('Build wordcount module');
  // The kind follows the task in the same line and is the one that gives way first.
  const kind = within(active.querySelector<HTMLElement>('[data-agent="one"]')!).getByText('general-purpose');
  expect(first!.compareDocumentPosition(kind) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(kind.parentElement).toBe(first!.parentElement);
  expect(kind).toHaveClass('shrink-[1000000]', 'text-xs');
  // The entry's tooltip holds the kind too, for the times it is not drawn.
  expect(within(active).getByRole('button', { name: /Build slugify module/ })).toHaveAttribute('title', 'Build slugify module · general-purpose');
  expect(first).not.toHaveClass('shrink-[1000000]');
});

it('says nothing of a kind a sub-agent does not have', () => {
  show(<AgentsPanel entries={[entry({ role: null })]} current={null} onMain={vi.fn()} onOpen={vi.fn()} onEnd={null} />);
  expect(screen.queryByText('general-purpose')).toBeNull();
});


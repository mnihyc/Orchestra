/** A cold load of a thread's address asks the session first and, at its answer, the shell, the thread and the navigation tree together. */
import type { AnyRouter } from '@tanstack/react-router';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';

import { me } from '../doubles/fixtures';
import { Wire } from './continuation-fixtures';
import { beginStartup } from '@/shell/startup';
import { client } from '@/api/client';
import { writeViewChoice } from '@/lib/viewChoices';

const marked = vi.hoisted(() => vi.fn<(name: string) => void>());
vi.mock('@/lib/marks', async (loadOriginal) => ({ ...await loadOriginal<object>(), mark: marked }));
// The address's reads are fetched through the module that also holds the frame (one script of the start, not two); the frame's own
// readers are not what this case is about, so it is left out of the run.
vi.mock('@/shell/Shell', () => ({ Shell: () => null, preloadFrameParts: () => undefined }));

const ORG = '01950000-0000-7000-8000-0000000000aa';
const THREAD = '01950000-0000-7000-8000-0000000000bb';

interface Call { name: string; answeredBefore: number; answer: (response: Response) => void }
const calls: Call[] = [];
let answered = 0;

afterEach(() => {
  // Whatever is still out is answered with a refusal, so that nothing is left waiting.
  for (const call of calls) call.answer(new Response(null, { status: 500 }));
  vi.clearAllTimers(); vi.useRealTimers(); vi.unstubAllGlobals();
});

beforeAll(async () => {
  vi.stubGlobal('WebSocket', function FakeWebSocket() { return new Wire(); });
  await import('@/features/chat/register');
}, 30_000);

it('starts visible readers together and holds the addressed thread’s side panels until its composed screen paints', async () => {
  vi.useFakeTimers();
  let phone = false;
  vi.stubGlobal('matchMedia', (media: string) => ({ media, get matches() { return !phone; }, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
  const reader = me(1, 'first', 'First reader');
  // The device remembers which organization this person last had in the left bar.
  localStorage.setItem(`orch.${reader.id}.org`, ORG);
  vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const request = input instanceof Request ? input : new Request(input, init);
    return new Promise<Response>((resolve) => {
      const name = `${request.method} ${new URL(request.url).pathname.replace('/api/v1', '')}`;
      calls.push({ name, answeredBefore: answered, answer: (response) => { answered += 1; resolve(response); } });
    });
  });
  // The live connection is made but never opens here.
  vi.stubGlobal('WebSocket', function FakeWebSocket() { return new Wire(); });
  const router = { matchRoutes: () => [], routesById: {}, loadRouteChunk: () => undefined } as unknown as AnyRouter;
  const names = () => calls.map((call) => call.name);

  beginStartup(router, `/thread/${THREAD}`, false);
  await vi.waitFor(() => { expect(names()).toEqual(['POST /auth/session']); });

  calls[0]?.answer(Response.json({ user: reader, access_token: 'synthetic-token', access_expires_at: new Date(Date.now() + 900_000).toISOString() }));
  await vi.waitFor(() => { expect(names()).toContain('GET /me/bootstrap'); });
  // The real session fan-out opens the addressed tab and starts it without a mounted body.
  await vi.waitFor(() => { expect(names(), JSON.stringify(calls.map(({ name, answeredBefore }) => ({ name, answeredBefore })))).toHaveLength(6); });

  expect(names()[0]).toBe('POST /auth/session');
  expect(names().slice(1).sort()).toEqual([`GET /me/bootstrap`, `GET /orgs/${ORG}/tree`, `GET /threads/${THREAD}/opening`,
    `GET /nodes/${THREAD}/permissions`, `GET /nodes/${THREAD}/chat-opening`].sort());
  // Every first-screen piece is in flight before any post-session answer: one wave, not a chain.
  expect(calls.slice(1).map((call) => call.answeredBefore)).toEqual([1, 1, 1, 1, 1]);
  // And every step of it is marked, in the order it was taken.
  expect(marked.mock.calls.map(([name]) => name)).toEqual(['start/session-asked', 'start/session-answered', 'start/shell-asked', 'start/tree-asked', 'start/page-read-asked', 'start/page-read-asked', 'tab/opened']);

  // Hidden navigation leaves the tree unread; the addressed page's own first reads still start at once.
  const next = me(2, 'phone', 'Phone reader');
  const phoneOrg = '01950000-0000-7000-8000-0000000000cc';
  localStorage.setItem(`orch.${next.id}.org`, phoneOrg);
  const beforePhone = calls.length;
  phone = true;
  client.adopt({ user: next, access_token: 'synthetic-phone', access_expires_at: new Date(Date.now() + 900_000).toISOString() });
  await vi.waitFor(() => expect(calls.length).toBeGreaterThanOrEqual(beforePhone + 4));
  expect(names().slice(beforePhone).sort()).toEqual(['GET /me/bootstrap', `GET /threads/${THREAD}/opening`, `GET /nodes/${THREAD}/permissions`, `GET /nodes/${THREAD}/chat-opening`].sort());

  const closed = me(3, 'closed', 'Closed navigation reader');
  localStorage.setItem(`orch.${closed.id}.org`, '01950000-0000-7000-8000-0000000000dd');
  writeViewChoice(closed.id, 'global', 'leftOpen', false);
  const beforeClosed = calls.length;
  phone = false;
  client.adopt({ user: closed, access_token: 'synthetic-closed', access_expires_at: new Date(Date.now() + 900_000).toISOString() });
  await vi.waitFor(() => expect(calls.length).toBeGreaterThanOrEqual(beforeClosed + 4));
  expect(names().slice(beforeClosed).sort()).toEqual(['GET /me/bootstrap', `GET /threads/${THREAD}/opening`, `GET /nodes/${THREAD}/permissions`, `GET /nodes/${THREAD}/chat-opening`].sort());

  // The document owns the native thread response; the panel readers must wait for its usable frame.
  let paint!: () => void;
  const painted = new Promise<void>((resolve) => { paint = resolve; });
  vi.stubGlobal('__orchStartupReads', { afterThreadContent: painted, take: () => null });
  const addressed = me(4, 'addressed', 'Addressed reader');
  const beforeAddress = calls.length;
  client.adopt({ user: addressed, access_token: 'synthetic-addressed', access_expires_at: new Date(Date.now() + 900_000).toISOString() });
  await vi.waitFor(() => expect(names().slice(beforeAddress)).toContain(`GET /threads/${THREAD}/opening`));
  await vi.dynamicImportSettled();
  const panels = [`GET /nodes/${THREAD}/permissions`, `GET /nodes/${THREAD}/chat-opening`];
  expect(names().slice(beforeAddress).filter((call) => panels.includes(call))).toEqual([]);
  paint();
  await vi.waitFor(() => expect(names().slice(beforeAddress)).toEqual(expect.arrayContaining(panels)));
});

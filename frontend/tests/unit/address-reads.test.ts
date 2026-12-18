/** A browser that never opened an address asks, with the document's session, exactly the reads its page then asks first. */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { runInNewContext } from 'node:vm';
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest';

import { me } from '../doubles/fixtures';
import { client } from '@/api/client';
import { queryClient } from '@/api/query';
import { parsePageAddress } from '@/features/workbench/contentAddress';
import { writeViewChoice } from '@/lib/viewChoices';
import { startAddressedPageReads } from '@/shell/pageFirstReads';
import { rememberMadeThread } from '@/api/threads';
import type { Thread } from '@/generated/api-types';

const ID = '01950000-0000-7000-8000-0000000000aa';
/** Every resource list and every resource page whose first read the document can ask from its address alone. */
const ADDRESSES = [...['providers', 'agents', 'environments', 'hosts', 'machines', 'templates', 'mcp', 'mounts', 'skills', 'pools'].map((kind) => `/resources/${kind}`),
  ...['providers', 'agents', 'environments', 'hosts', 'machines', 'templates'].map((kind) => `/resources/${kind}/${ID}`)];

/** The reads the document's starter asks with the session for `address` on a device that kept nothing. */
function starterReads(address: string): string[] {
  const asked: string[] = [];
  const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
  const window = { fetch: (path: string) => { asked.push(path); return new Promise<Response>(() => undefined); }, document,
    location: new URL(address, 'https://example.invalid'), AbortController, Intl, Date, TextDecoder, localStorage: { getItem: () => null } };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: [], common: [], pages: [] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  const open = asked[0] ?? '';
  // The shell's own read (the landing, at the application's own address) is every opening's, not the page's.
  return new URLSearchParams(open.slice(open.indexOf('?') + 1)).getAll('read').filter((read) => !/^\/me\/(?:bootstrap|landing)(?:\?|$)/.test(read));
}

const sent: string[] = [];
beforeAll(() => {
  const reader = me(1, 'reader', 'Reader');
  client.adopt({ user: reader, access_token: 'synthetic-token', access_expires_at: new Date(Date.now() + 900_000).toISOString() });
});
// Globals are put back before each case (`unstubGlobals`): each case answers its own.
beforeEach(() => {
  sent.length = 0;
  vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const request = input instanceof Request ? input : new Request(input, init);
    const url = new URL(request.url);
    if (request.method === 'GET') sent.push(url.pathname.replace('/api/v1', '') + url.search);
    return new Promise<Response>(() => undefined);
  });
});
afterEach(() => { queryClient.clear(); localStorage.clear(); });

it.each(ADDRESSES)('asks for %s what its page asks first on a device with no choices', async (address) => {
  const target = parsePageAddress(address);
  if (target === null) throw new Error(`${address} names no page`);
  const lease = startAddressedPageReads(target, `tab-${address}`);
  try {
    await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
    await new Promise((settle) => setTimeout(settle, 20));
    expect(starterReads(address)).toEqual(sent);
  } finally { lease(); }
});

it.each(['providers', 'agents'])('carries the agent program names with the rows of the %s list', (kind) => {
  // The rows name their agent program: read beside the rows at the session, not after the scripts that draw them.
  expect(starterReads(`/resources/${kind}`)).toContain('/harness-kinds');
});

it.each([['', false], ['?tab=overview', false], ['?tab=threads', true], ['?tab=threads&q=login', false]] as const)('asks a topic\'s threads beside the topic for %s, with the search text and the list\'s kept choice', async (search, participating) => {
  const address = `/topic/${ID}${search}`;
  const target = parsePageAddress(address);
  if (target === null) throw new Error(`${address} names no page`);
  // The choice the list keeps for this very page, as the list itself stores it.
  if (participating) writeViewChoice(client.session.getState().userId, `page./topic/${ID}.threads`, 'participating', 'true');
  const lease = startAddressedPageReads(target, `tab-${address}`);
  try {
    await vi.waitFor(() => expect(sent.some((path) => path.startsWith('/everything?'))).toBe(true));
    const asked = new URLSearchParams((sent.find((path) => path.startsWith('/everything?')) ?? '').split('?')[1]);
    expect(asked.get('parent')).toBe(ID);
    expect(asked.get('kinds')).toBe('thread');
    expect(asked.get('q')).toBe(search.includes('q=login') ? 'login' : null);
    expect(asked.get('participating')).toBe(participating ? 'true' : null);
    // Beside the topic's own read, in the same moment.
    expect(sent.some((path) => path.startsWith(`/nodes/${ID}`))).toBe(true);
  } finally { lease(); }
});

it.each(['documents', 'agents', 'activity'])('asks no threads for a topic\'s %s tab, which lists none', async (tab) => {
  const target = parsePageAddress(`/topic/${ID}?tab=${tab}`);
  if (target === null) throw new Error('the address names no page');
  const lease = startAddressedPageReads(target, `tab-topic-${tab}`);
  try {
    await vi.waitFor(() => expect(sent.length).toBeGreaterThan(0));
    await new Promise((settle) => setTimeout(settle, 20));
    expect(sent.some((path) => path.startsWith('/everything?'))).toBe(false);
  } finally { lease(); }
});

it('asks nothing beyond the session and the shell for an address it cannot read alone', () => {
  for (const address of ['/settings/profile', '/', `/project/${ID}`, '/resources/providers?sort=owner']) expect(starterReads(address)).toEqual([]);
});

it('asks a thread just made for its environment beside its opening, and a thread opened for it only once its opening has named it', async () => {
  const environment = '01950000-0000-7000-8000-0000000000e1';
  const address = parsePageAddress(`/thread/${ID}`);
  if (address === null) throw new Error('no page');
  // A thread that was opened, not made here: its environment is learnt from its opening, so nothing is asked of it yet.
  const opened = startAddressedPageReads(address, 'tab-opened');
  await new Promise((settle) => setTimeout(settle, 20));
  expect(sent.filter((path) => path.startsWith('/environments/'))).toEqual([]);
  opened();
  // A thread this page has just made names its environment in the answer to its creation.
  rememberMadeThread({ id: ID, environment: { id: environment, name: 'Lab' } } as unknown as Thread);
  const made = startAddressedPageReads(address, 'tab-made');
  try { await vi.waitFor(() => expect(sent).toContain(`/environments/${environment}/sync`)); } finally { made(); }
});

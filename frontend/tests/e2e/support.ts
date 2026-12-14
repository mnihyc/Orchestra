/** What the end-to-end tests share: putting the fake API into a scenario, signing in as one of its people, and asking the page whether it is accessible. */
import type { Turn } from '../../src/generated/api-types';
import AxeBuilder from '@axe-core/playwright';
import { expect, type Locator, type Page, type Request, type Response, type Route, test } from '@playwright/test';

import { ACME } from '../doubles/fixtures.ts';
import type { SceneName } from '../doubles/thread-scenes.ts';
import type { Rows } from '../doubles/threads.ts';
import type { Scenario } from '../doubles/world.ts';
import { expectUniqueGuideEntries } from '../accessibility/guide-entries.ts';
import { expectOneScrollerPerArea } from '../accessibility/scrolling.ts';
import { expectOneCurrentSection } from '../accessibility/navigation.ts';

export const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;

/** The people of the fake API's team, with what each proves who they are by. */
export const PEOPLE = {
  ada: { login: 'ada', password: 'correct horse battery', name: 'Ada Lovelace' },
  grace: { login: 'grace', password: 'tabulating machine', totp: '246810' },
  linus: { login: 'linus', password: 'double helix model' },
  margaret: { login: 'margaret', password: 'apollo guidance computer' },
  bolted: { login: 'bolted', password: 'locked out of here' },
  /** Reads, and may change nothing. */
  vera: { login: 'vera', password: 'galaxy rotation curves', name: 'Vera Rubin' },
  /** A developer of Acme: opens topics and manages them. */
  dora: { login: 'dora', password: 'compilers and goto', name: 'Dora Developer' },
} as const;

export { ACME };

/**
 * The main area of the screen, named one way at every width: the workbench's own main, whether a desktop's panel or a phone's
 * landmark (the panel's test id is the desktop's alone), and not the reading overlay that covers it while Help is open.
 * It answers whatever the accessibility tree says of it, so a case that looks into the main area while a dialog holds the rest
 * of the page out of that tree still finds it; a case about the landmark as a person's tools see it asks for the role itself.
 */
export function mainArea(page: Page): Locator {
  return page.locator('[data-main-area]:not([data-help-reading])');
}

/**
 * Opens one of a topic's tabs as a person does, from its row: every tab is in view, on a second row where the room is narrow.
 * `name` is the tab's name without the count beside it.
 */
export async function openTopicTab(page: Page, name: string): Promise<void> {
  const words = name.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&');
  const strip = mainArea(page).locator('[data-navigation-strip="tabs"]').filter({ has: page.locator('[data-tab-value="overview"]') }).first();
  await strip.getByRole('tab', { name: new RegExp(`^${words}(?:\\s*\\d+)?$`, 'u') }).click();
}

async function control(path: string, body: unknown = {}): Promise<unknown> {
  const response = await fetch(`${DOUBLE}/__double${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error(`the fake API refused ${path}: ${response.status}`);
  return response.status === 204 ? null : response.json();
}

/** The JSON a streamed browser write delivered, read by the fake server and identified by its response. */
export async function bodySent(request: Request): Promise<unknown> {
  const response = await request.response();
  if (response === null) throw new Error(`No response to ${request.method()} ${request.url()}`);
  const id = response.headers()['x-request-id'];
  if (id === undefined) throw new Error(`The fake server did not identify ${request.method()} ${request.url()}`);
  const received = (await control('/requests')) as { id: string; body: unknown }[];
  const write = received.find((entry) => entry.id === id);
  if (write === undefined) throw new Error(`The fake server did not read the body of ${request.method()} ${request.url()}`);
  return write.body;
}

/** A response whose body was asked for when it arrived. */
export interface Arrived {
  /** The response itself, for what takes one (`replySent`). */
  response: Response;
  status(): number;
  ok(): boolean;
  url(): string;
  request(): Request;
  headers(): Record<string, string>;
  body(): Promise<Buffer>;
  text(): Promise<string>;
  /** As `Response.json()`: untyped, for the case to say what it expects. */
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  json(): Promise<any>;
}

/**
 * The response to a request, with its body asked for the moment it arrives.
 *
 * Every case that reads what the server answered takes it through this one function, or from the fake API's own
 * record of it (`replySent`). Chromium keeps a response's body only for a while and only while its page stands:
 * a body that is asked for after the page has moved on, or on a busy runner some steps later, is gone ("No data found
 * for resource with given identifier"). The cases that read `response.json()` after other steps failed that way,
 * one at a time, on CI. Start it before the act that makes the request: `const reply = arrived(page.waitForResponse(...))`,
 * then do the act, then `(await reply).json()`. The read is begun, not awaited, so a response that never ends (a stream)
 * does not hold the case, and a case that never reads its body costs nothing.
 */
export function arrived(response: Promise<Response>): Promise<Arrived> {
  return response.then((reply) => {
    // Even asked for as it arrives, Chromium sometimes has no body to give (a body the page itself consumed as a stream); the
    // fake API's own record of the answer then stands in for it, as `replySent` gives it.
    const body = reply.body().catch(async (error: unknown) => {
      const kept = await recordedReply(reply);
      if (kept === undefined) throw error;
      return Buffer.from(JSON.stringify(kept.body));
    });
    // Nobody may be waiting for it: a refused read must not end the run as an unhandled rejection.
    body.catch(() => undefined);
    const text = body.then((bytes) => bytes.toString('utf8'));
    text.catch(() => undefined);
    return {
      response: reply,
      status: () => reply.status(),
      ok: () => reply.ok(),
      url: () => reply.url(),
      request: () => reply.request(),
      headers: () => reply.headers(),
      body: () => body,
      text: () => text,
      json: async () => JSON.parse(await text) as unknown,
    };
  });
}

/** Does `act`, and gives back the answer to the request that `matches`, its body asked for as it arrived. */
export async function replyTo(page: Page, matches: (response: Response) => boolean, act: () => Promise<unknown>): Promise<Arrived> {
  const reply = arrived(page.waitForResponse(matches));
  // The wait is already begun; if the act fails first, its own error is the one to show.
  reply.catch(() => undefined);
  await act();
  return reply;
}

/** The server's exact JSON answer remains readable after the page follows its registration outcome. */
export async function replySent(response: Response): Promise<unknown> {
  const id = response.headers()['x-request-id'];
  if (id === undefined) throw new Error(`The fake server did not identify ${response.url()}`);
  const reply = await recordedReply(response);
  if (reply?.status !== response.status()) throw new Error(`No matching JSON answer to ${response.url()}`);
  return reply.body;
}

/** What the fake API kept of its answer to this response's request, if it identified the answer. */
async function recordedReply(response: Response): Promise<{ status: number; body: unknown } | undefined> {
  const id = response.headers()['x-request-id'];
  if (id === undefined) return undefined;
  const received = (await control('/requests')) as { id: string; reply?: { status: number; body: unknown } }[];
  const reply = received.find((entry) => entry.id === id)?.reply ?? ((await control('/reply', { id })) as { status: number; body: unknown } | null) ?? undefined;
  return reply?.status === response.status() ? reply : undefined;
}

/** The Defaults editor reads a place's registry and values through the place's joined opening, and reads them separately
 * only when that opening omits them. A case that supplies its own registry or values gives them here as well as to the
 * separate readers; each supplier is called once for every opening that is read. */
export async function supplyDefaults(page: Page, nodeId: string, supply: { registry?: () => unknown[]; settings?: () => unknown[] }): Promise<void> {
  // A document load asks for the reads it remembers in one opening request (POST /auth/session/open?read=…), which this
  // route never sees; every load of this page starts without that plan, so the chat opening is read where it is supplied.
  await page.addInitScript(() => { try { localStorage.removeItem('orch.openings'); } catch { /* storage refused */ } });
  await page.route(`**/api/v1/nodes/${nodeId}/chat-opening?*`, async (route) => {
    // A read still in flight when the case ends has nothing left to supply.
    const response = await route.fetch().catch(() => null);
    if (response === null) { await route.fallback().catch(() => undefined); return; }
    const body: unknown = await response.json().catch(() => undefined); if (body === undefined) return;
    const defaults = typeof body === 'object' && body !== null && 'defaults' in body ? body.defaults : null;
    if (typeof defaults === 'object' && defaults !== null) {
      const opened = defaults as Record<string, unknown>;
      if (supply.registry !== undefined) Object.assign(opened, { registry: supply.registry(), registry_problem: null, registry_retry_after: null });
      if (supply.settings !== undefined) Object.assign(opened, { settings: supply.settings(), settings_problem: null, settings_retry_after: null });
    }
    await route.fulfill({ response, json: body });
  });
}

/** Puts the fake API into a scenario: a team at work unless something else is asked for. */
export async function scenario(given: Scenario = {}): Promise<void> {
  await control('/reset', given);
}

/** What the fake API "mailed" last to somebody. */
export async function mailed(to: string, kind: 'code' | 'reset' | 'confirm'): Promise<string> {
  const outbox = (await control('/outbox')) as { to: string; kind: string; secret: string }[];
  const found = outbox.filter((mail) => mail.to === to && mail.kind === kind).at(-1);
  if (found === undefined) throw new Error(`nothing of kind ${kind} was mailed to ${to}`);
  return found.secret;
}

/** Takes permissions from somebody without telling their page: what a page that was loaded earlier still believes. */
export async function deny(username: string, permissions: string[]): Promise<void> {
  await control('/deny', { username, permissions });
}

/** Whether the fake system can send mail, which decides what becomes of a personal invitation. */
export async function mailWorks(works: boolean): Promise<void> {
  await control('/mail', { works });
}

/** Changes nodes of the team's tree as the real system would; `lose` withholds the frame that says so. */
export async function changeTree(nodes: Record<string, unknown>[], lose = false): Promise<void> {
  await control('/tree', { org: ACME.org, nodes, lose });
}

/** Ends every live connection, as a restart of the server does. */
export async function dropConnections(): Promise<void> {
  await control('/drop');
}

/** Makes every access token stop being good at once. */
export async function endTokens(): Promise<void> {
  await control('/end-sessions');
}

/** Rows appear in a thread as if the system made them; `lose` keeps them without telling whoever follows the thread. Gives the sequence they got. */
export async function emit(thread: string, rows: Rows, lose = false): Promise<number> {
  const reply = (await control('/thread/emit', { thread, rows, lose })) as { seq: number };
  return reply.seq;
}

/** A piece of growing text, sent as the system sends it. `offset` and `len` are in code points for text, in bytes for output. */
export async function delta(thread: string, piece: { item_id: string; field: 'text' | 'summary' | 'output'; offset: number; len: number; data: string }): Promise<void> {
  await control('/thread/delta', { thread, ...piece });
}

/** A whole conversation at once, from the scenes the doubles know by name. */
export async function playScene(thread: string, name: SceneName, count?: number): Promise<void> {
  await control('/thread/scene', { thread, name, ...(count === undefined ? {} : { count }) });
}

/** What the fake API says of how a thread behaves: that its agent cannot be steered, the limits in its way, how it sends by default, or that it is to forget everything. */
export async function configureThread(thread: string, settings: { cannot_steer?: boolean; limits?: unknown; default_delivery?: 'queue' | 'steer' | 'interrupt'; reset?: boolean }): Promise<void> {
  await control('/thread/set', { thread, ...settings });
}

/** The machine of an environment goes away or comes back; the threads on it are told in their own feed, as the system does. */
export async function setMachinePresence(environment: string, online: boolean): Promise<void> {
  await control('/machine/presence', { environment, online });
}

/** Who is looking at a thread, as the presence frame says. */
export async function setPresence(thread: string, users: unknown[]): Promise<void> {
  await control('/thread/presence', { thread, users });
}

/** The system ends everybody's following of a thread: it was taken from them, or it was deleted. */
export async function closeThread(thread: string, reason: 'revoked' | 'deleted'): Promise<void> {
  await control('/thread/close', { thread, reason });
}

/** A request for approval that the fake API knows, which an approval item of a thread refers to. */
export async function addApproval(approval: unknown): Promise<void> {
  await control('/thread/approval', approval);
}

/** The whole output of a command, which the row holds only the tail of. */
export async function setOutput(item: string, text: string): Promise<void> {
  await control('/thread/output', { item, text });
}

/** What the fake API holds of a thread: its rows, the drafts kept, how far each person has read. */
export async function threadHeld(thread: string): Promise<{
  seq: number;
  items: { id: string }[];
  turns: Pick<Turn, 'id' | 'state' | 'usage'>[];
  inputs: { id: string; state: string; delivery: string; client_id: string | null; queue_held: boolean; content: { type: string; text?: string }[] }[];
  drafts: Record<string, { content: { type: string; text?: string }[] }>;
  read: Record<string, number>;
}> {
  return (await control('/thread/state', { thread })) as never;
}

/** Who the fake API was told is looking at each thread, by connection. */
export async function lookedAt(): Promise<Record<string, boolean[]>> {
  return (await control('/thread/looked-at')) as Record<string, boolean[]>;
}

/**
 * The pattern of a screen's address with the list state it may carry: nothing, the marker alone, or the choices and then the marker. An address is
 * written in that one order whoever writes it and in whatever sequence its parts became known, so no case states an order of its own.
 * `path` is the screen's path (a string, or a pattern of it); `own` are its own parameters, as the address gives them, in its order.
 */
export function screenAddress(path: string | RegExp, own: Record<string, string> = {}): RegExp {
  const special = /[.*+?^${}()|[\]\\]/g;
  const where = typeof path === 'string' ? path.replace(special, '\\$&') : path.source.replace(/^\^/, '').replace(/\$$/, '').replace(/\\\/\?$/, '');
  const params = Object.entries(own).map(([key, value]) => `${key}=${value.replace(special, '\\$&')}`);
  const joint = params.length === 0 ? '[?]' : '&';
  return new RegExp(`${where}\\/?${params.length === 0 ? '' : `[?]${params.join('&')}`}(?:${joint}list=[^&]*&_list=true|${joint}_list=true)?$`);
}

/**
 * A page's document asks for its session and its first reads in one request (POST /auth/session/open). A case that holds
 * or changes one of those reads on its way asks for the session alone, so that the page asks each read by itself where the
 * case's own route sees it.
 */
export async function readsOneByOne(page: Page): Promise<() => Promise<void>> {
  const opens = (url: URL) => url.pathname === '/api/v1/auth/session/open';
  const strip = async (route: Route) => {
    const url = new URL(route.request().url());
    url.search = '';
    await route.continue({ url: url.href });
  };
  await page.route(opens, strip);
  // Ends it: the documents opened afterwards carry their reads with their session again.
  return () => page.unroute(opens, strip);
}

/** One read a case changes: the read's path below the API's base (query left out) and what the page is to see of its data. */
export interface ReadChange { read: RegExp; change: (data: unknown) => unknown }

/** A change of the reads whose path matches `read`, written for the type of data they carry. */
export function readChange<T>(read: RegExp, change: (data: T) => T | undefined): ReadChange {
  return { read, change: (data) => change(data as T) };
}

/**
 * Changes what reads answer, wherever the page receives them. A page asks a read in one of two ways: by itself (a GET of
 * its own), or as a line of the one request that opens its document (POST /auth/session/open streams one line of JSON for
 * the session and one for each read, named by its position in the request's reads, among them the reads this device kept
 * for the address; a sign-in that names reads answers in the same way). Each change applies to both: the line of a read whose path matches goes through `change`, which
 * returns the data as the page is to see it (or changes it in place and returns nothing); the other lines go through as
 * they are. Give every change of a case in one call: two calls would each fetch the opening past the other's.
 */
export async function changeReads(page: Page, changes: ReadChange[]): Promise<void> {
  const base = '/api/v1';
  const path = (read: string) => read.split('?')[0] ?? read;
  const apply = (read: string, data: unknown) => {
    let result = data;
    for (const one of changes) if (one.read.test(path(read))) result = one.change(result) ?? result;
    return result;
  };
  await page.route((url) => url.pathname.startsWith(`${base}/`) && changes.some((one) => one.read.test(url.pathname.slice(base.length))), async (route) => {
    if (route.request().method() !== 'GET') { await route.fallback(); return; }
    const response = await route.fetch();
    if (response.status() !== 200) { await route.fulfill({ response }); return; }
    await route.fulfill({ response, json: apply(new URL(route.request().url()).pathname.slice(base.length), await response.json() as unknown) });
  });
  // Signing in takes the reads of its landing in the same way (POST /auth/login?read=…); a sign-in that names none answers as it does.
  await page.route((url) => url.pathname === `${base}/auth/session/open` || url.pathname === `${base}/auth/login` && url.searchParams.has('read'), async (route) => {
    const reads = new URL(route.request().url()).searchParams.getAll('read');
    const response = await route.fetch();
    const lines = (await response.text()).split('\n').filter((line) => line.trim() !== '').map((line) => {
      const one = JSON.parse(line) as { read?: number; status?: string; data?: unknown };
      const read = one.read === undefined ? undefined : reads[one.read];
      if (read !== undefined && one.status === 'ready') one.data = apply(read, one.data);
      return JSON.stringify(one);
    });
    await route.fulfill({ response, body: `${lines.join('\n')}\n` });
  });
}

/** The reads one opening request of a page asks, as its address lists them (`read=<path>`, in order). */
export function readsOfOpening(request: Request): string[] {
  return new URL(request.url()).searchParams.getAll('read');
}

/**
 * Has the fake API keep requests until the case lets them go. A pattern is matched against `<METHOD> <path and query>`,
 * as the server sees it below its base: `^POST /auth/session/open` holds a page's opening request before it answers at
 * all; `^GET /me/bootstrap` holds that one read inside the opening while the session's line (and the other reads) go out.
 */
export async function holdRequests(...patterns: string[]): Promise<void> {
  await control('/holds', { holds: patterns });
}

/** How many requests wait at each hold now, by the pattern of the hold. */
export async function heldRequests(): Promise<Record<string, number>> {
  return (await control('/held')) as Record<string, number>;
}

/** Lets go the requests of one hold, or of every hold. */
export async function releaseRequests(pattern?: string): Promise<void> {
  await control('/release', pattern === undefined ? {} : { hold: pattern });
}

/** Signs in with a name and a password, and waits for the workbench. */
export async function signIn(page: Page, person: { login: string; password: string } = PEOPLE.ada): Promise<void> {
  await page.goto('/login');
  await page.getByLabel('Username or email address').fill(person.login);
  await page.getByLabel('Password', { exact: true }).fill(person.password);
  const accepted = page.waitForResponse((response) => response.request().method() === 'POST' && new URL(response.url()).pathname.endsWith('/auth/login'));
  await page.getByRole('button', { name: 'Sign in' }).click();
  expect((await accepted).status()).toBe(200);
  // The saved destination can be a document, thread, settings page or empty workbench.
  await expect(page.locator('[data-main-area]')).toBeVisible();
  // The frame is mounted while its landing route is still loading. Let that navigation finish
  // before a test chooses another address or starts counting its requests.
  await page.waitForLoadState('networkidle');
}

/**
 * What one audit of a page is allowed to take besides what the test itself needs. Axe walks every
 * element of the page, which for a page of a few thousand elements (the gallery of the controls, a list of
 * hundreds of rows) takes seconds on a quiet machine and a quarter of a minute on a busy one. That is the
 * audit's own cost, not the product's, so each audit adds this to the time of the test that asks for it.
 */
const AUDIT_ALLOWANCE_MS = 20_000;

/**
 * Asks the page, as it stands, whether anything on it is a serious barrier: nothing serious or
 * critical may be found, in the theme that is given. A list that has opened over the page and shut the
 * page off for a screen reader is asked on its own, with the selector `within`: the page behind it is
 * hidden by design, and what it holds that can take the keyboard is held away from it by the list.
 */
/** The dialog in front, which shuts the page behind it off: what it covers is hidden from a screen reader and inert. */
const OPEN_PROMPT = '[data-prompt-current="true"]';

export async function expectAccessible(page: Page, theme: 'light' | 'dark' = 'light', asked?: string): Promise<void> {
  test.info().setTimeout(test.info().timeout + AUDIT_ALLOWANCE_MS);
  await page.emulateMedia({ colorScheme: theme });
  // The theme follows the system on a page that was told nothing else; let it be drawn.
  await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
  // A change of theme changes the colours of every control that has any, over a moment (the chosen segment of a picker goes from one
  // ground and one ink to the other). A page asked in the middle of it is asked about colours it never rests in: let every transition
  // that is running end. A repeating animation (a spinner) is no change of colour and is not waited for.
  await expect.poll(() => page.evaluate(() => document.getAnimations()
    .filter((animation) => animation.playState === 'running' && animation.effect?.getComputedTiming().iterations !== Infinity).length)).toBe(0);
  // With a dialog open only the dialog is asked. The page behind is shut off, though the reader keeps its live regions
  // announced, which leaves their ancestors seeming reachable while everything else in them is inert.
  const within = asked ?? (await page.locator(OPEN_PROMPT).count() > 0 ? OPEN_PROMPT : undefined);
  await expectUniqueGuideEntries(page, within);
  await expectOneScrollerPerArea(page, within);
  await expectOneCurrentSection(page, within);
  // What an open dialog covers is hidden from a screen reader (marked by the dialog) and inert: nobody can reach or read it,
  // so it is no barrier and is not asked.
  const audit = new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa']).exclude('[inert]').exclude('[data-aria-hidden="true"]');
  const results = await (within === undefined ? audit : audit.include(within)).analyze();
  const grave = results.violations.filter((violation) => violation.impact === 'serious' || violation.impact === 'critical');
  expect(
    grave.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(' ')).join(' | ')}`),
    `in the ${theme} theme`,
  ).toEqual([]);
}

/** The same in both themes. */
export async function expectAccessibleInBothThemes(page: Page, within?: string): Promise<void> {
  await expectAccessible(page, 'light', within);
  await expectAccessible(page, 'dark', within);
  await page.emulateMedia({ colorScheme: 'light' });
}

// ---------------------------------------------------------------- finding things

/** Fills the fake API with this many names (topics, threads, documents of Web), for a finder that has many to look through. */
export async function fillNames(count: number): Promise<void> {
  await control('/search/names', { count });
}

/** Holds every answer of the names and of the search back for this long, to look at what a slow answer shows. */
export async function holdSearch(ms: number): Promise<void> {
  await control('/search/latency', { ms });
}

/** Makes the lookup of names fail, or work again. */
export async function failNames(failing: boolean): Promise<void> {
  await control('/search/fail', { names: failing });
}

/** The values of the secrets that were written to the fake system, by place and name: no request of the API gives one back, and a test must see that it arrived. */
export async function secretsWritten(): Promise<Record<string, string>> {
  return (await control('/settings/secrets')) as Record<string, string>;
}

/** How long the colours of a page take to settle after the theme changes: they move over 200 ms, and a page asked in the middle of that reads as too pale. */
const THEME_SETTLES_MS = 350;

/** The same in both themes, with each given the time to settle first; for pages with long lists, where the change takes longest under load. */
export async function expectAccessibleSettled(page: Page, within?: string): Promise<void> {
  for (const theme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme: theme });
    await page.waitForTimeout(THEME_SETTLES_MS);
    await expectAccessible(page, theme, within);
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

/** A page opens with its first reads in one request (`POST /auth/session/open?read=…`, fed6bdafc0), which the routes of a case never see:
 * with that request refused the page asks each read itself, and the case's route is the one that answers it. */
export async function readsApartFromOpening(page: Page): Promise<void> {
  await page.route('**/api/v1/auth/session/open*', (route) => route.abort('failed'));
}

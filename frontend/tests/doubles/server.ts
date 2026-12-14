/** The fake API as a server: the requests the screens before sign-in and the workbench make, answered from memory, and the live connection that keeps a tree current.
 *
 * Run it by itself to look at the application without a real system behind it:
 *
 *     node tests/doubles/server.ts            (listens on 127.0.0.1:31871)
 *     ORCH_DEV_API=http://127.0.0.1:31871 npm run dev
 *
 * The end-to-end tests start it the same way and steer it through the requests under `/__double`,
 * which no real system has: put it into a scenario, read what it "mailed", change a tree.
 */
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import { randomUUID } from 'node:crypto';
import { Readable } from 'node:stream';

import { WebSocketServer, type WebSocket } from 'ws';
import type { Job, MeLandingReply } from '../../src/generated/api-types.ts';

import { type SceneName, sceneOf } from './thread-scenes.ts';
import { type Answer, type Person, Refusal, type Subscriber, World } from './world.ts';
import { bootstrap } from './bootstrap.ts';
import { sessionThreadOpening, threadOpening, threadOpeningPart } from './thread-opening.ts';
import { chatOpening, nodeChatOpening, documentPages, nodeOverview, orgOverview, orgLandingPlaces } from './screen-openings.ts';
import { installScreenFixture } from './screen-gate.ts';

const BASE = '/api/v1';
const HOST = '127.0.0.1';
const PORT = Number(process.env.ORCH_DOUBLE_PORT ?? 31871);
const TRACE_HTTP = process.env.ORCH_DOUBLE_TRACE === '1';
let nextTrace = 0;
let activeTraces = 0;

const world = new World(process.argv.includes('--fresh') ? { scenario: 'fresh' } : {});
const requestIds = new WeakMap<IncomingMessage, string>();
const receivedRequests: { id: string; method: string; path: string; body: Record<string, unknown>; reply?: { status: number; body: unknown } }[] = [];

/**
 * The JSON the double answered last, by request id. A page can give a request up once its headers are in (its query moved on), and
 * the browser then keeps no body to read; the test asks here for what was sent. Only the latest are kept: a case reads the answer
 * to what it has just done, and ORCH_DOUBLE_KEPT_REPLIES (default 256) is far more than the answers that pass in between.
 */
const KEPT_REPLIES = Number(process.env.ORCH_DOUBLE_KEPT_REPLIES ?? 256);
const keptReplies = new Map<string, { status: number; json: string }>();

function cookiesOf(request: IncomingMessage): Record<string, string> {
  const jar: Record<string, string> = {};
  for (const part of (request.headers.cookie ?? '').split(';')) {
    const at = part.indexOf('=');
    if (at > 0) jar[part.slice(0, at).trim()] = part.slice(at + 1).trim();
  }
  return jar;
}

async function bodyOf(request: IncomingMessage): Promise<Record<string, unknown>> {
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk as Buffer);
  try {
    const value: unknown = chunks.length === 0 ? {} : JSON.parse(Buffer.concat(chunks).toString('utf8'));
    const body = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
    const path = new URL(request.url ?? '/', `http://${HOST}`).pathname;
    // A browser cannot expose a streamed upload's body to Playwright. Keep what the server
    // actually read, correlated with its response, so concurrent writes stay distinguishable.
    if (path.startsWith(`${BASE}/`)) receivedRequests.push({ id: requestIds.get(request) ?? '', method: request.method ?? 'GET', path: path.slice(BASE.length), body });
    return body;
  } catch {
    throw new Refusal(400, 'request.invalid', 'the body is not JSON', { errors: [] });
  }
}

function send(response: ServerResponse, answer: Answer, requestId: string): void {
  const headers: Record<string, string | string[]> = { 'X-Request-Id': requestId, 'Cache-Control': 'no-store', ...answer.headers };
  const cookies = Object.entries(answer.cookies ?? {}).map(([name, value]) =>
    value === null
      ? `${name}=; Max-Age=0; Path=${BASE}/auth; HttpOnly; Secure; SameSite=Strict`
      : `${name}=${value}; Max-Age=2592000; Path=${BASE}/auth; HttpOnly; Secure; SameSite=Strict`,
  );
  if (cookies.length > 0) headers['Set-Cookie'] = cookies;
  if (answer.text !== undefined) {
    headers['Content-Type'] = 'text/plain; charset=utf-8';
    response.writeHead(answer.status, headers).end(answer.text);
    return;
  }
  if (answer.bytes !== undefined) {
    response.writeHead(answer.status, headers).end(answer.bytes);
    return;
  }
  if (answer.lines !== undefined) {
    if (answer.kept !== undefined) {
      const kept = JSON.stringify(answer.kept);
      const asked = receivedRequests.find((entry) => entry.id === requestId);
      if (asked !== undefined) asked.reply = { status: answer.status, body: JSON.parse(kept) as unknown };
      keptReplies.set(requestId, { status: answer.status, json: kept });
      for (const oldest of keptReplies.keys()) { if (keptReplies.size <= KEPT_REPLIES) break; keptReplies.delete(oldest); }
    }
    response.writeHead(answer.status, headers);
    void (async () => {
      for await (const line of answer.lines ?? []) response.write(`${line}\n`);
      response.end();
    })().catch(() => { response.destroy(); });
    return;
  }
  if (answer.body === undefined) {
    response.writeHead(answer.status, headers).end();
    return;
  }
  const problem = answer.status >= 400;
  const body = problem ? { ...(answer.body as object), request_id: requestId } : answer.body;
  headers['Content-Type'] = problem ? 'application/problem+json' : 'application/json';
  const json = JSON.stringify(body);
  // Navigation can retire Chromium's copy of an auth or opening response before the test reads it.
  // Keep the exact JSON bytes' value with the same request receipt as its uploaded body.
  const received = receivedRequests.find((entry) => entry.id === requestId);
  if (received !== undefined) received.reply = { status: answer.status, body: JSON.parse(json) as unknown };
  keptReplies.set(requestId, { status: answer.status, json });
  for (const oldest of keptReplies.keys()) { if (keptReplies.size <= KEPT_REPLIES) break; keptReplies.delete(oldest); }
  response.writeHead(answer.status, headers).end(json);
}

/** The requests of the API that the double answers. Anything else is, honestly, not there. */
async function api(request: IncomingMessage, path: string, query: URLSearchParams, requestId: string): Promise<Answer> {
  const method = request.method ?? 'GET';
  const csrf = request.headers['x-orch-csrf'];
  const csrfHeader = Array.isArray(csrf) ? csrf[0] : csrf;
  const route = `${method} ${path}`;
  const bearer = request.headers.authorization;

  switch (route) {
    case 'GET /meta':
      return { status: 200, body: world.metaFor(bearer) };
    case 'POST /setup':
      return world.setup(await bodyOf(request));
    case 'POST /auth/login': {
      const signedIn = world.login(await bodyOf(request));
      // A sign-in that names reads goes on with them, as the real server's does: the session's line, then each read's.
      // A case that reads the sign-in's answer (its session) still finds it when the answer went on in lines.
      return signedIn.status === 200 && query.getAll('read').length > 0 ? { ...openingLines(request, query, signedIn, requestId), kept: signedIn.body } : signedIn;
    }
    case 'POST /auth/email-code':
      return world.emailCode(await bodyOf(request));
    case 'POST /auth/session':
      return world.restoreSession(cookiesOf(request), csrfHeader);
    case 'POST /auth/session/open':
      receivedRequests.push({ id: requestId, method, path, body: {} });
      return pageOpening(request, query, csrfHeader, requestId);
    case 'POST /auth/refresh':
      return world.refresh(cookiesOf(request), csrfHeader);
    case 'POST /auth/logout':
      return world.logout(cookiesOf(request), csrfHeader);
    case 'POST /auth/register':
      return world.register(await bodyOf(request));
    case 'GET /auth/name-availability':
      return world.nameAvailability(query.get('name') ?? '');
    case 'POST /auth/recovery':
      return world.recovery(await bodyOf(request));
    case 'POST /auth/recovery/confirm':
      return world.recoveryConfirm(await bodyOf(request));
    case 'POST /auth/verify-email':
      return world.verifyEmail(await bodyOf(request));
    case 'POST /auth/verify-email/resend':
      return world.verifyResend(await bodyOf(request));
    case 'GET /me':
      return { status: 200, body: world.caller(bearer).me };
    case 'GET /me/admin-mode':
      return { status: 200, body: world.adminMode(bearer) };
    case 'GET /me/authority':
      return { status: 200, body: { person: world.caller(bearer).me, admin_mode: world.adminMode(bearer),
        orgs: world.orgsOf(world.browserPerson(bearer)), meta: world.metaFor(bearer) } };
    case 'PUT /me/admin-mode':
      return world.setAdminMode(bearer, await bodyOf(request));
    case 'POST /me/admin-openings':
      return world.openings.cached(bearer, await bodyOf(request), requestId);
    case 'GET /me/bootstrap':
    case 'GET /me/landing': {
      const person = world.caller(bearer);
      const zone = request.headers['x-orch-timezone'];
      if (typeof zone === 'string' && person.me.timezone_mode === 'device' && person.me.timezone !== zone) world.updateMe(person, { timezone: zone, timezone_mode: 'device', timezone_report: true });
      const shell = await bootstrap(world, person, bearer);
      if (route === 'GET /me/bootstrap') return { status: 200, body: shell };
      const sidebar = shell.state.sidebar;
      const place: unknown = typeof sidebar === 'object' && sidebar !== null && 'last_place' in sidebar ? sidebar.last_place : null;
      const saved = typeof place === 'object' && place !== null && 'node_id' in place && typeof place.node_id === 'string'
        && 'route' in place && typeof place.route === 'string' && place.route.replace(/\/$/, '') === '/thread/' + place.node_id ? place.node_id : null;
      const id = query.get('thread') ?? saved;
      const thread = id === null ? { status: 'omitted' as const } : await threadOpeningPart(world, world.browserPerson(bearer), id, requestId);
      return { status: 200, body: { shell, thread_id: id, thread } satisfies MeLandingReply };
    }
    case 'PATCH /me':
      return world.updateMe(world.caller(bearer), await bodyOf(request));
    case 'POST /invitations/accept':
      return world.accept(world.caller(bearer), await bodyOf(request));
    case 'GET /orgs':
      return { status: 200, body: world.orgsOf(world.browserPerson(bearer)) };
    default:
  }

  const overview = /^GET \/orgs\/([^/]+)\/overview$/.exec(route);
  if (overview?.[1] !== undefined) {
    receivedRequests.push({ id: requestId, method, path, body: {} });
    const person = world.browserPerson(bearer);
    return { status: 200, body: query.has('resolve_ids')
      ? { mode: 'places', nodes: await orgLandingPlaces(world, person, overview[1], query) }
      : { mode: 'overview', data: await orgOverview(world, person, overview[1], query) } };
  }
  const addressed = /^POST \/auth\/session\/thread\/([^/]+)$/.exec(route);
  if (addressed?.[1] !== undefined) {
    receivedRequests.push({ id: requestId, method, path, body: {} });
    return sessionThreadOpening(world, addressed[1], cookiesOf(request), csrfHeader, requestId);
  }
  const opening = /^GET \/threads\/([^/]+)\/opening$/.exec(route);
  if (opening?.[1] !== undefined) {
    receivedRequests.push({ id: requestId, method, path, body: {} });
    const requested = query.get('limit');
    return { status: 200, body: await threadOpening(world, world.browserPerson(bearer), opening[1], requested === null ? undefined : Number(requested)) };
  }
  const chat = /^GET \/chats\/([^/]+)\/opening$/.exec(route);
  if (chat?.[1] !== undefined) return { status: 200, body: await chatOpening(world, world.browserPerson(bearer), chat[1], query) };
  const scopes = /^GET \/nodes\/([^/]+)\/chat-opening$/.exec(route);
  if (scopes?.[1] !== undefined) return { status: 200, body: await nodeChatOpening(world, world.browserPerson(bearer), scopes[1], query) };
  const nodeHome = /^GET \/nodes\/([^/]+)\/overview$/.exec(route);
  if (nodeHome?.[1] !== undefined) return { status: 200, body: await nodeOverview(world, world.browserPerson(bearer), nodeHome[1], query) };

  const documents = /^GET \/nodes\/([^/]+)\/document-pages$/.exec(route);
  if (documents?.[1] !== undefined) return { status: 200, body: await documentPages(world, world.browserPerson(bearer), documents[1], query) };

  const recovery = /^GET \/auth\/recovery\/([^/]+)$/.exec(route);
  if (recovery?.[1] !== undefined) return world.recoveryCheck(decodeURIComponent(recovery[1]));

  const lookup = /^GET \/invitations\/lookup\/([^/]+)$/.exec(route);
  if (lookup?.[1] !== undefined) return world.lookup(decodeURIComponent(lookup[1]));

  const bySlug = /^GET \/orgs\/by-slug\/([^/]+)$/.exec(route);
  if (bySlug?.[1] !== undefined) return world.orgBySlug(world.browserPerson(bearer), decodeURIComponent(bySlug[1]));

  const tree = /^GET \/orgs\/([^/]+)\/tree$/.exec(route);
  if (tree?.[1] !== undefined) {
    const since = query.get('since');
    const person = world.browserPerson(bearer);
    const reply = world.tree(person, tree[1], since === null ? null : Number(since), query);
    if (reply.status === 200 && since === null && !query.has('cursor')) {
      try {
        const settings = await world.requestFeeds.read(person, `/nodes/${tree[1]}/settings`);
        return { ...reply, body: { ...(reply.body as object), settings: settings.body } };
      } catch (error) { if (!(error instanceof Refusal) || error.answer.status !== 403) throw error; }
    }
    return reply;
  }

  const start = /^GET \/auth\/oidc\/([^/]+)\/start$/.exec(route);
  if (start !== null) {
    // No identity provider stands behind the double: every sign-in through one comes back refused.
    return { status: 302, headers: { Location: '/login?error=denied' } };
  }

  // Everything else is the world's parts', in their order (resources, threads, chats, places): each answers what is its own.
  const person = world.browserPerson(bearer);
  // A part that takes a body that is not JSON (a file's bytes) reads the request itself, before anything reads it as JSON.
  for (const { part } of world.parts) {
    const answer = (await part.raw?.(person, request, method, path, query)) ?? null;
    if (answer !== null) return answer;
  }
  const given = method === 'GET' ? {} : await bodyOf(request);
  for (const { part } of world.parts) {
    const header = request.headers['idempotency-key'];
    const answer = (await part.handle?.(person, method, path, query, given, typeof header === 'string' ? header : undefined, requestId)) ?? null;
    if (answer !== null) return answer;
  }
  // A request of the real API that the double does not play is still a request that needs somebody signed in.
  throw new Refusal(404, 'not_found', `the double does not answer ${route}`);
}

/**
 * How long the server takes for a read whose path and query match: a case sets them (`/__double/read-delays`) to play a
 * slow read of the real server, and a reset clears them. Each read is delayed alone, also inside a page's opening.
 */
const readDelays: { pattern: RegExp; ms: number }[] = [];

/**
 * Requests the server keeps until a case lets them go: a case sets them (`/__double/holds`), asks how many wait
 * (`/__double/held`) and lets them go (`/__double/release`); a reset lets every one go and clears them. A request is
 * matched as `<METHOD> <path and query>`, so one pattern holds the opening request itself (`^POST /auth/session/open`)
 * and another one read inside it (`^GET /me/bootstrap`): the reads of a page's opening stream each as it is ready.
 */
const holds: { source: string; pattern: RegExp; waiting: number; open: Promise<void>; let: () => void }[] = [];

function releaseHolds(source?: string): void {
  for (let at = holds.length - 1; at >= 0; at -= 1) {
    const hold = holds[at];
    if (hold === undefined || (source !== undefined && hold.source !== source)) continue;
    holds.splice(at, 1);
    hold.let();
  }
}

/** One request of the API as the real server answers it, with the bookkeeping its successful reads do. */
async function nativeAnswer(request: IncomingMessage, path: string, query: URLSearchParams, requestId: string): Promise<Answer> {
  const asked = `${path}${query.size === 0 ? '' : `?${query.toString()}`}`;
  const held = holds.filter((each) => each.pattern.test(`${request.method ?? 'GET'} ${asked}`));
  for (const hold of held) { hold.waiting += 1; await hold.open; hold.waiting -= 1; }
  const delay = request.method === 'GET' ? readDelays.find((each) => each.pattern.test(asked))?.ms ?? 0 : 0;
  if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
  const result = await api(request, path, query, requestId);
  if (result.status >= 200 && result.status < 300) {
    world.openings.finishJson(request.headers.authorization, request.method ?? 'GET', path,
      query, result.body, request.headers['x-orch-opening'], requestId);
  }
  const view = request.headers['x-orch-view'];
  if (request.method === 'GET' && result.status < 300 && typeof view === 'string' && request.headers.authorization !== undefined) {
    try {
      const { noteView } = await import('./view-read.ts');
      noteView(world, world.browserPerson(request.headers.authorization), view, result.body);
    } catch { /* Personal bookkeeping never changes a successful native page answer. */ }
  }
  return result;
}

/**
 * A page's first screen in one request, as the real server answers POST /auth/session/open: the session restored from the
 * cookie, then each read of the query answered as that read answers the restored session, one line of JSON each.
 */
function pageOpening(request: IncomingMessage, query: URLSearchParams, csrf: string | undefined, requestId: string): Answer {
  const restored = world.restoreSession(cookiesOf(request), csrf);
  if (restored.status !== 200) return restored;
  return openingLines(request, query, restored, requestId);
}

/** The lines of an opening for a session that is given: the session's, then each read of the query as that read answers it. */
function openingLines(request: IncomingMessage, query: URLSearchParams, restored: Answer, requestId: string): Answer {
  const session = (restored.body ?? null) as { access_token: string } | null;
  const lines = [JSON.stringify({ session })];
  if (session !== null) {
    const carried: Record<string, string> = { authorization: `Bearer ${session.access_token}` };
    for (const name of ['x-orch-view', 'x-orch-timezone', 'x-orch-opening']) {
      const value = request.headers[name];
      if (typeof value === 'string') carried[name] = value;
    }
    const refused = { type: 'orch:error:request.invalid', code: 'request.invalid', title: 'The request is not valid', status: 400,
      detail: 'a read is a path of the API below its base, with its query' };
    const parts = query.getAll('read').map(async (read, index) => {
      if (!/^\/[^/]/.test(read)) return JSON.stringify({ read: index, status: 'failed', retry_after: null, problem: { ...refused, request_id: requestId } });
      const url = new URL(read, 'http://double.invalid');
      const native = Object.assign(Readable.from([]), { method: 'GET', url: `${BASE}${read}`, headers: carried }) as unknown as IncomingMessage;
      const answer = await nativeAnswer(native, url.pathname, url.searchParams, requestId)
        .catch((error: unknown) => { if (error instanceof Refusal) return error.answer; throw error; });
      if (answer.text !== undefined || answer.bytes !== undefined) return JSON.stringify({ read: index, status: 'failed', retry_after: null, problem: { ...refused, request_id: requestId } });
      if (answer.status < 300) return JSON.stringify({ read: index, status: 'ready', data: answer.body ?? null });
      const retry = answer.headers?.['Retry-After'] ?? answer.headers?.['retry-after'];
      return JSON.stringify({ read: index, status: 'failed', retry_after: retry !== undefined && /^\d+$/.test(retry) ? Number(retry) : null,
        problem: { ...(answer.body as object), request_id: requestId } });
    });
    // Each part goes out as soon as it is ready, as the real server sends it: a slow read holds back no other.
    const ready = parts.map((part, index) => part.then((line) => ({ index, line })));
    const pending = new Map(ready.map((part, index) => [index, part]));
    const stream = async function* (): AsyncGenerator<string> {
      yield lines[0] ?? '';
      while (pending.size > 0) {
        const { index, line } = await Promise.race(pending.values());
        pending.delete(index);
        yield line;
      }
    };
    return { ...restored, body: undefined, headers: { ...restored.headers, 'Content-Type': 'application/x-ndjson' }, lines: stream() };
  }
  return { ...restored, body: undefined, headers: { 'Content-Type': 'application/x-ndjson' }, bytes: Buffer.from(`${lines.join('\n')}\n`) };
}

/** The requests only the double has, by which a test steers it. */
async function control(request: IncomingMessage, path: string): Promise<Answer> {
  const body = await bodyOf(request);
  switch (path) {
    case '/reset':
      // Nobody is who they were: every live connection ends, and each client finds out when it comes back.
      for (const socket of sockets) socket.close(1012);
      receivedRequests.length = 0;
      readDelays.length = 0;
      releaseHolds();
      keptReplies.clear();
      world.reset(body);
      return { status: 204 };
    case '/requests':
      return { status: 200, body: receivedRequests };
    case '/reply': {
      const kept = keptReplies.get(typeof body.id === 'string' ? body.id : '');
      return { status: 200, body: kept === undefined ? null : { status: kept.status, body: JSON.parse(kept.json) as unknown } };
    }
    case '/outbox':
      return { status: 200, body: world.outbox };
    case '/invitation/chat':
      return world.inviteToChat(typeof body.token === 'string' ? body.token : '',typeof body.chat === 'string' ? body.chat : '',typeof body.as === 'string' ? body.as : 'ada');
    case '/tree': {
      const orgId = typeof body.org === 'string' ? body.org : '';
      const nodes = Array.isArray(body.nodes) ? (body.nodes as { id: string }[]) : [];
      return { status: 200, body: { seq: world.changeTree(orgId, nodes, body.lose === true) } };
    }
    case '/deny': {
      // Takes permissions away from somebody without telling their page: what a stale page would still believe.
      const username = typeof body.username === 'string' ? body.username : '';
      const permissions = Array.isArray(body.permissions) ? body.permissions.filter((one): one is string => typeof one === 'string') : [];
      world.places.denied.set(username, new Set(permissions));
      return { status: 204 };
    }
    case '/mail':
      world.places.mailWorks = body.works === true;
      return { status: 204 };
    case '/drop':
      // Every live connection ends as it does when the real server restarts.
      for (const socket of sockets) socket.close(1012);
      return { status: 204 };
    case '/screen-gate':
      installScreenFixture(world, body.name);
      return { status: 204 };
    case '/thread/emit': {
      // Rows appear in a thread as if the system made them; `lose` keeps them and sends nothing.
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      return { status: 200, body: { seq: world.threads.emit(threadId, body.rows ?? {}, body.lose === true) } };
    }
    case '/thread/scene': {
      // A whole conversation at once, from the scenes the doubles know by name.
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      const played = sceneOf(body.name as SceneName, threadId, typeof body.count === 'number' ? body.count : undefined);
      for (const approval of played.approvals) world.threads.addApproval(approval);
      for (const [item, text] of Object.entries(played.outputs)) world.threads.wholeOutput.set(item, text);
      let seq = 0;
      for (const step of played.steps) seq = world.threads.emit(threadId, step);
      return { status: 200, body: { seq } };
    }
    case '/thread/delta': {
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      world.threads.delta(threadId, body as unknown as Parameters<typeof world.threads.delta>[1]);
      return { status: 204 };
    }
    case '/machine/presence': {
      // The machine of an environment goes away or comes back; the environment's feed is stamped, as the sweep does.
      const environment = typeof body.environment === 'string' ? body.environment : '';
      world.resources.setMachinePresence(environment, body.online === true);
      // Only the environment's feed is stamped; no thread row is written.
      await world.requestFeeds.changed();
      return { status: 200, body: {} };
    }
    case '/thread/presence': {
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      world.threads.setPresence(threadId, (body.users ?? []) as Parameters<typeof world.threads.setPresence>[1]);
      return { status: 204 };
    }
    case '/job/snapshot': {
      const job = body.job;
      if (typeof job !== 'object' || job === null || !('id' in job) || typeof job.id !== 'string') throw new Refusal(400, 'request.invalid', 'a controlled job snapshot needs its identity');
      world.resources.jobs.set(job.id, job as Job);
      await world.requestFeeds.changed();
      return { status: 204 };
    }
    case '/thread/set': {
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      world.threads.configure(threadId, body);
      return { status: 204 };
    }
    case '/thread/close': {
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      world.threads.closeFeed(threadId, body.reason === 'deleted' ? 'deleted' : 'revoked');
      return { status: 204 };
    }
    case '/thread/approval':
      world.threads.addApproval(body as unknown as Parameters<typeof world.threads.addApproval>[0]);
      return { status: 204 };
    case '/thread/output': {
      if (typeof body.item === 'string' && typeof body.text === 'string') world.threads.wholeOutput.set(body.item, body.text);
      return { status: 204 };
    }
    case '/thread/state': {
      const threadId = typeof body.thread === 'string' ? body.thread : '';
      return { status: 200, body: world.threads.snapshot(threadId) };
    }
    case '/thread/looked-at':
      return { status: 200, body: world.threads.visibility() };
    case '/model/entry': {
      // A manager of the provider writes a model's entry anew: what it offers, what it opens to threads, what a thread starts with.
      const modelName = typeof body.model_name === 'string' ? body.model_name : '';
      world.threads.setEntry(modelName, typeof body.display_name === 'string' ? body.display_name : '', body.parameters ?? {}, Array.isArray(body.groups) ? body.groups.map(String) : undefined, typeof body.provider_id === 'string' ? body.provider_id : undefined);
      return { status: 204 };
    }
    case '/model/feature': {
      // The place switches a feature of its agents on or off: access programs are one.
      if (typeof body.feature === 'string') world.threads.features[body.feature] = body.on === true;
      return { status: 204 };
    }
    case '/read-delays': {
      // Reads of the real server that take this long: `{ "delays": { "<pattern of path and query>": ms } }`.
      readDelays.length = 0;
      for (const [source, ms] of Object.entries((body.delays ?? {}) as Record<string, unknown>)) {
        if (typeof ms === 'number' && ms > 0) readDelays.push({ pattern: new RegExp(source), ms });
      }
      return { status: 204 };
    }
    case '/holds': {
      // Requests kept until released: `{ "holds": ["<pattern of METHOD and path with query>", …] }`; a pattern held already stays.
      for (const source of Array.isArray(body.holds) ? body.holds.map(String) : []) {
        if (holds.some((each) => each.source === source)) continue;
        let open!: () => void;
        const gate = new Promise<void>((resolve) => { open = resolve; });
        holds.push({ source, pattern: new RegExp(source), waiting: 0, open: gate, let: open });
      }
      return { status: 204 };
    }
    case '/held':
      // How many requests wait at each hold now.
      return { status: 200, body: Object.fromEntries(holds.map((each) => [each.source, each.waiting])) };
    case '/release':
      // Lets go the requests of one hold (`{ "hold": "<its pattern>" }`), or of every hold.
      releaseHolds(typeof body.hold === 'string' ? body.hold : undefined);
      return { status: 204 };
    case '/end-sessions':
      // Every access token stops being good at once, as it does when its quarter of an hour is over.
      for (const held of world.tokens.values()) held.endsAt = 0;
      return { status: 204 };
    default:
      // What steers a part is under its name: `/__double/chats/say` is for the chats.
      for (const { name, part } of world.parts) {
        if (!path.startsWith(`/${name}/`)) continue;
        const answer = part.control?.(path.slice(name.length + 1), body) ?? null;
        if (answer !== null) return answer;
      }
      return { status: 404, body: { detail: `no such control: ${path}` } };
  }
}

const server = createServer((request, response) => {
  const requestId = randomUUID();
  requestIds.set(request, requestId);
  const url = new URL(request.url ?? '/', `http://${HOST}`);
  if (TRACE_HTTP) {
    const trace = ++nextTrace;
    const started = performance.now();
    activeTraces += 1;
    console.warn(`[double-http] #${trace} begin ${request.method ?? 'GET'} ${url.pathname} active=${activeTraces}`);
    let ended = false;
    const finish = (state: string) => {
      if (ended) return;
      ended = true;
      activeTraces -= 1;
      console.warn(`[double-http] #${trace} ${state} status=${response.statusCode} ms=${(performance.now() - started).toFixed(1)} active=${activeTraces}`);
    };
    response.once('finish', () => finish('finish'));
    response.once('close', () => finish('closed'));
  }
  const answer = async (): Promise<Answer> => {
    if (url.pathname === '/health' || url.pathname === `${BASE}/health`) return { status: 200, body: 'ok' };
    if (url.pathname.startsWith('/__double/')) return control(request, url.pathname.slice('/__double'.length));
    if (!url.pathname.startsWith(`${BASE}/`)) return { status: 404, body: { detail: 'not the API' } };
    if (world.delayMs > 0) await new Promise((resolve) => setTimeout(resolve, world.delayMs));
    return nativeAnswer(request, url.pathname.slice(BASE.length), url.searchParams, requestId);
  };
  answer()
    .catch((error: unknown): Answer => {
      if (error instanceof Refusal) return error.answer;
      console.error(error);
      return {
        status: 500,
        body: { type: 'orch:error:internal', code: 'internal', title: 'Unexpected failure', status: 500, detail: 'see the log' },
      };
    })
    .then((result) => {
      if (result.status < 300 && ['POST', 'PUT', 'PATCH', 'DELETE'].includes(request.method ?? '')) void world.requestFeeds.changed();
      if (url.pathname === '/health' || url.pathname === `${BASE}/health`) response.writeHead(200, { 'Content-Type': 'text/plain' }).end('ok');
      else send(response, result, requestId);
    })
    .catch((error: unknown) => console.error(error));
});

// ---------------------------------------------------------------- the live connection

const sockets = new Set<WebSocket>();
const sessionReaders = new Map<WebSocket, { session: string; changed: () => void }>();
world.sessionAuthorityChanged = (id, ended) => {
  for (const [socket, held] of sessionReaders) if (held.session === id) {
    if (ended) socket.close(4401);
    else held.changed();
  }
};
const live = new WebSocketServer({
  noServer: true,
  handleProtocols: (protocols) => (protocols.has('orch.v1') ? 'orch.v1' : false),
});

/** How long a connection may wait before it says who it is. */
const AUTH_WITHIN_MS = 10_000;

/** The sockets of the shells: one for each, with a protocol of their own. */
const shells = new WebSocketServer({ noServer: true, handleProtocols: (protocols) => (protocols.has('orch.terminal.v1') ? 'orch.terminal.v1' : false) });
/** The sockets of browsers and of displays. */
const browserSockets = new WebSocketServer({ noServer: true, handleProtocols: (protocols) => (protocols.has('orch.browser.v1') ? 'orch.browser.v1' : false) });
const displaySockets = new WebSocketServer({ noServer: true, handleProtocols: (protocols) => (protocols.has('orch.display.v1') ? 'orch.display.v1' : false) });

server.on('upgrade', (request, socket, head) => {
  const address = new URL(request.url ?? '/', `http://${HOST}`);
  const shell = new RegExp(`^${BASE}/ws/terminals/([^/]+)$`).exec(address.pathname);
  if (shell?.[1] !== undefined) {
    const id = shell[1];
    shells.handleUpgrade(request, socket, head, (connection) => world.workspace.terminals.attach(connection, id, address.searchParams.get('ticket') ?? ''));
    return;
  }
  // A browser's socket and a display's: each with its own subprotocol, as the real server has them.
  const browser = new RegExp(`^${BASE}/ws/browsers/([^/]+)$`).exec(address.pathname);
  if (browser?.[1] !== undefined) {
    const id = browser[1];
    browserSockets.handleUpgrade(request, socket, head, (connection) => world.browsers.attach(connection, id, address.searchParams.get('ticket') ?? ''));
    return;
  }
  const display = new RegExp(`^${BASE}/ws/displays/([^/]+)$`).exec(address.pathname);
  if (display?.[1] !== undefined) {
    const id = display[1];
    displaySockets.handleUpgrade(request, socket, head, (connection) => world.displays.attach(connection, id, address.searchParams.get('ticket') ?? ''));
    return;
  }
  if (address.pathname !== `${BASE}/ws`) {
    socket.destroy();
    return;
  }
  live.handleUpgrade(request, socket, head, (connection) => live.emit('connection', connection));
});

live.on('connection', (socket: WebSocket) => {
  if (socket.protocol !== 'orch.v1') {
    socket.close(4409);
    return;
  }
  sockets.add(socket);
  let user: string | null = null;
  let credential: string | null = null;
  let session: string | null = null;
  const subs = new Map<number, string>();
  const joined = new Map<number, string>();
  let pendingOpening: { feed: string; id: string; nonce: string } | null = null;
  const subscriber: Subscriber = {
    send: (frame) => {
      if (typeof frame === 'object' && frame !== null && 'op' in frame && 'id' in frame && typeof frame.id === 'number') {
        if (frame.op === 'subscribed' && 'feed' in frame && typeof frame.feed === 'string') {
          if (pendingOpening !== null && pendingOpening.feed === frame.feed) {
            world.openings.live(credential === null ? undefined : `Bearer ${credential}`, pendingOpening.id, pendingOpening.nonce);
          }
          joined.set(frame.id, frame.feed);
        }
        if (frame.op === 'closed') joined.delete(frame.id);
      }
      socket.send(JSON.stringify(frame));
    },
    close: (code) => socket.close(code),
  };
  const late = setTimeout(() => socket.close(4401), AUTH_WITHIN_MS);

  socket.on('message', (data) => {
    let frame: Record<string, unknown>;
    try {
      const text = Array.isArray(data) ? Buffer.concat(data).toString('utf8') : Buffer.from(data as ArrayBuffer).toString('utf8');
      frame = JSON.parse(text) as Record<string, unknown>;
    } catch {
      socket.close(4400);
      return;
    }
    if (frame.op === 'auth' || frame.op === 'reauth') {
      const person = typeof frame.token === 'string' ? world.tokenUser(frame.token) : null;
      if (person === null) {
        socket.close(4401);
        return;
      }
      const actor = world.browserPerson(`Bearer ${String(frame.token)}`);
      const bound = world.browserSessionRefs(actor)?.find((entry) => entry.current)?.id ?? null;
      if (user !== null && (user !== person.me.username || session !== bound)) {
        socket.close(4401);
        return;
      }
      clearTimeout(late);
      user = person.me.username;
      credential = String(frame.token);
      session = bound;
      if (bound !== null) sessionReaders.set(socket, { session: bound, changed: () => {
        const former = [...joined];
        joined.clear();
        for (const { part } of world.parts) part.gone?.(subscriber);
        for (const feed of subs.values()) world.subscribers.get(feed)?.delete(subscriber);
        subs.clear();world.closeHierarchy(subscriber);
        for (const [id, feed] of former) subscriber.send({ op: 'resync', id, feed });
      } });
      if (frame.op === 'auth') {
        subscriber.send({
          op: 'ready',
          connection_id: randomUUID().slice(0, 8),
          user_id: person.me.id,
          server_time: new Date().toISOString(),
          access_expires_at: new Date(Date.now() + world.accessLifeMs).toISOString(),
          heartbeat_secs: 25,
          max_client_frame_bytes:16*1024,
          build: world.meta.build,
        });
      }
      return;
    }
    if (user === null) {
      socket.close(4401);
      return;
    }
    let person: Person;
    try { person = world.browserPerson(credential === null ? undefined : `Bearer ${credential}`); }
    catch { socket.close(4401); return; }
    // A part serves the feeds that are its own (a thread, a chat, the person's own); what none of them takes is the tree of an org.
    const taken = (): boolean => world.parts.some(({ part }) => part.frame?.(subscriber, person, frame) === true);
    switch (frame.op) {
      case 'ping':
        subscriber.send({ op: 'pong', n: frame.n });
        return;
      case 'sub': {
        const id = Number(frame.id);
        const feed = String(frame.feed);
        let opening: string;
        try { opening = frame.opening_id === undefined ? randomUUID() : world.openings.nonce(frame.opening_id, 'opening_id'); }
        catch (error) { if (!(error instanceof Refusal)) throw error; socket.close(4400); return; }
        const doc = /^doc:([0-9a-f-]+)$/i.exec(feed);
        pendingOpening = doc?.[1] === undefined ? null : { feed, id: doc[1], nonce: opening };
        try { if (taken()) return; }
        catch (error) {
          if (!(error instanceof Refusal)) throw error;
          for (const { part } of world.parts) part.gone?.(subscriber);
          socket.close(4403); return;
        }
        finally { pendingOpening = null; }
        if(world.isHierarchy(feed)){
          if(frame.window!==undefined){world.hierarchyWindow(subscriber,person,id,feed,frame.window);return;}
          subs.set(id,feed);world.openHierarchy(subscriber,id,feed);
          subscriber.send({op:'subscribed',id,feed,seq:null,mode:'ephemeral'});
          return;
        }
        const orgId = /^org:(.+)$/.exec(feed)?.[1];
        const tree = orgId === undefined ? undefined : world.trees.get(orgId);
        if (orgId === undefined || tree === undefined) {
          subscriber.send({ op: 'error', id, code: orgId === undefined ? 'bad_feed' : 'not_found', detail: feed });
          return;
        }
        if (!world.orgsOf(person).some((org) => org.id === orgId)) {
          subscriber.send({ op: 'error', id, code: 'forbidden', detail: feed });
          return;
        }
        subs.set(id, feed);
        let followers = world.subscribers.get(feed);
        if (followers === undefined) {
          followers = new Map();
          world.subscribers.set(feed, followers);
        }
        followers.set(subscriber, id);
        const since = typeof frame.since === 'number' ? frame.since : null;
        // A sequence from after what the tree holds means the tree was put back: the reader loads anew.
        const reload = since !== null && since > tree.seq;
        subscriber.send({ op: 'subscribed', id, feed, seq: tree.seq, mode: reload ? 'reload' : 'delta' });
        if (!reload && since !== null && since < tree.seq) {
          // What the reader may see of the rows that changed since: a row that is not theirs says only that it is gone.
          const rows = [...tree.nodes.values()].filter((node) => node.tree_seq > since);
          subscriber.send({ op: 'sync', id, feed, prev: since, seq: tree.seq, data: { nodes: world.places.rowsFor(person, rows, since) } });
        }
        return;
      }
      case 'unsub': {
        if (taken()) return;
        const id = Number(frame.id);
        const feed = subs.get(id);
        if (feed !== undefined) {
          subs.delete(id);
          world.closeHierarchy(subscriber,id);
          world.subscribers.get(feed)?.delete(subscriber);
          subscriber.send({ op: 'closed', id, feed, reason: 'unsubscribed' });
        }
        return;
      }
      case 'visible':
      case 'typing':
        taken();
        return;
      default:
        socket.close(4400);
    }
  });

  socket.on('close', () => {
    world.closeHierarchy(subscriber);
    clearTimeout(late);
    sockets.delete(socket);
    sessionReaders.delete(socket);
    for (const feed of subs.values()) world.subscribers.get(feed)?.delete(subscriber);
    for (const { part } of world.parts) part.gone?.(subscriber);
  });
});

server.listen(PORT, HOST, () => {
  console.warn(`fake API on http://${HOST}:${PORT} (scenario: ${world.meta.needs_setup ? 'fresh' : 'team'})`);
});

for (const signal of ['SIGINT', 'SIGTERM'] as const) {
  process.on(signal, () => {
    for (const socket of sockets) socket.terminate();
    server.close(() => process.exit(0));
  });
}

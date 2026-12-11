/** The New thread dialog's first reads are asked at the press that opens it, and the dialog drawn afterwards asks none of them a second time. */
import { act, cleanup, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type * as Client from '@/api/client';
import { client } from '@/api/client';
import { nodeKey } from '@/api/nodes';
import { queryClient } from '@/api/query';
import { startOptionsQuery, type StartOptions } from '@/api/start';
import { openNodeDialog, useDialogState } from '@/features/navigation/NodeDialogs';
import type { PlaceRef } from '@/features/navigation/places';
import { NO_PICKS } from '@/features/start/choices';
import { useStartOptions } from '@/features/start/options';
import { readStartOptionsAhead } from '@/features/start/readAhead';
import type { Node } from '@/generated/api-types';
import { options, provider } from '../unit/start-fixtures';
import { deferred } from './deferred';
import { show } from './support';
import { modelMemoryClient } from './model-memory';
import { ACME } from '../doubles/fixtures';
import { World } from '../doubles/world';

interface Request { params: { path: { id: string }; query: { environment_id?: string; environment_new: boolean; detail?: string; provider_id?: string } } }
interface Reply { data?: StartOptions; error?: unknown; response: Response }
const calls = vi.hoisted(() => ({ get: vi.fn<(_path: string, _request: Request) => Promise<Reply>>() }));
vi.mock('@/api/client', async (load) => {
  const actual = await load<typeof Client>();
  return { ...actual, api: { ...actual.api, GET: calls.get } };
});
const success = (data: StartOptions): Reply => ({ data, response: new Response(null, { status: 200 }) });
/** What each request asked for: the whole form, the choice form, or one provider in full. */
const forms = () => calls.get.mock.calls.map(([, request]) => request.params.query.detail ?? (request.params.query.provider_id === undefined ? 'whole' : `full:${request.params.query.provider_id}`)).sort();
const environments = () => calls.get.mock.calls.map(([, request]) => request.params.query.environment_id ?? null);

/** The dialog's reader: the place asked choice first, as the New thread dialog asks it. */
function Dialog({ at, environment, chosen }: { at: string; environment?: string; chosen?: string }) {
  const state = useStartOptions(at, environment === undefined ? NO_PICKS : { ...NO_PICKS, environment, provider: chosen ?? null }, { suggest: true }, true, undefined, undefined, false, true);
  return <section>
    <span data-dialog-provider>{state.resolved?.provider?.entry.provider.name ?? ''}</span>
    <span data-dialog-state>{state.loading ? 'initial' : state.resolved === null ? 'unresolved' : state.refreshing ? 'checking' : 'ready'}</span>
  </section>;
}

function topic(): Node {
  const world = new World(), person = world.people.get('ada');
  if (person === undefined) throw new Error('The topic needs its reader');
  const node = world.places.node(person, ACME.fixLogin);
  if (node.kind !== 'topic') throw new Error('The dialog needs a topic');
  return node;
}
const TOPIC = ACME.fixLogin;
/** The page has read the topic, and the person started their last thread with provider `p1`. */
function known(defaultEnvironment: string | null = 'e1', last: string | null = 'p1'): void {
  modelMemoryClient(last === null ? null : { place: 'elsewhere', picks: { ...NO_PICKS, provider: last, environment: 'e9' } }, queryClient);
  queryClient.setQueryData(nodeKey(TOPIC), { ...topic(), default_environment_id: defaultEnvironment });
}

const before = client.session.getState();
beforeEach(() => {
  queryClient.clear();
  calls.get.mockReset().mockResolvedValue(success(options()));
  client.session.setState({ ...before, userId: 'ahead-reader', readerVersion: 1, status: 'signed_in' });
});
afterEach(() => {
  cleanup(); vi.useRealTimers();
  useDialogState.setState({ current: null, open: false });
  queryClient.clear(); client.session.setState(before);
});

it('asks the choice form and the provider used last at the press, and the dialog drawn after their answers asks nothing again', async () => {
  known();
  calls.get.mockImplementation((_path, request) => Promise.resolve(success(request.params.query.detail === 'choice' ? options() : options({ providers: [provider('p1')] }))));
  readStartOptionsAhead(TOPIC);
  // Both are asked side by side, for the topic's own environment, before anything of the dialog is drawn.
  expect(forms()).toEqual(['choice', 'full:p1']);
  expect(environments()).toEqual(['e1', 'e1']);
  await waitFor(() => expect(queryClient.isFetching()).toBe(0));
  show(<Dialog at={TOPIC} />, queryClient);
  // The dialog stands ready as it is drawn, from the answers that were asked for it.
  expect(document.querySelector('[data-dialog-state]')).toHaveTextContent('ready');
  expect(document.querySelector('[data-dialog-provider]')).toHaveTextContent('Provider p1');
  await act(async () => { await Promise.resolve(); });
  expect(forms()).toEqual(['choice', 'full:p1']);
});

it('lets a dialog drawn before the answers arrive wait for the same two requests', async () => {
  known();
  const choice = deferred<StartOptions>(), full = deferred<StartOptions>();
  calls.get.mockImplementation((_path, request) => (request.params.query.detail === 'choice' ? choice : full).promise.then(success));
  readStartOptionsAhead(TOPIC);
  show(<Dialog at={TOPIC} />, queryClient);
  expect(document.querySelector('[data-dialog-state]')).toHaveTextContent('initial');
  await act(async () => { choice.resolve(options()); full.resolve(options({ providers: [provider('p1')] })); await Promise.resolve(); });
  await waitFor(() => expect(document.querySelector('[data-dialog-state]')).toHaveTextContent('ready'));
  expect(forms()).toEqual(['choice', 'full:p1']);
});

it('asks for the environment and the provider a dialog is opened with', () => {
  known();
  readStartOptionsAhead(TOPIC, 'e2', 'p2');
  expect(forms()).toEqual(['choice', 'full:p2']);
  expect(environments()).toEqual(['e2', 'e2']);
});

it('asks the choice form alone where the person has used no provider before', async () => {
  known('e1', null);
  readStartOptionsAhead(TOPIC);
  expect(forms()).toEqual(['choice']);
  await waitFor(() => expect(queryClient.isFetching()).toBe(0));
});

it('asks nothing ahead for a place the page has not read, nor where the page holds the whole form', () => {
  // The dialog reads the place first, for the topic's default environment: nothing can be named before.
  modelMemoryClient({ place: 'elsewhere', picks: { ...NO_PICKS, provider: 'p1' } }, queryClient);
  readStartOptionsAhead(TOPIC);
  expect(forms()).toEqual([]);
  // A topic's own start box has read the whole form: the dialog is drawn from it at once.
  known();
  queryClient.setQueryData(startOptionsQuery(TOPIC, 'e1').queryKey, options());
  readStartOptionsAhead(TOPIC);
  expect(forms()).toEqual([]);
});

it('asks nothing for somebody who is not signed in', () => {
  known();
  client.session.setState({ ...before, userId: null, status: 'signed_out' });
  readStartOptionsAhead(TOPIC);
  expect(forms()).toEqual([]);
});

it('reads again behind the dialog what was asked longer ago than a status read stays current', async () => {
  known();
  vi.useFakeTimers({ toFake: ['Date'] });
  readStartOptionsAhead(TOPIC);
  await waitFor(() => expect(queryClient.isFetching()).toBe(0));
  expect(forms()).toEqual(['choice', 'full:p1']);
  // Six seconds later: older than the five seconds a status read is taken as current.
  vi.setSystemTime(Date.now() + 6_000);
  show(<Dialog at={TOPIC} />, queryClient);
  await waitFor(() => expect(forms()).toEqual(['choice', 'choice', 'full:p1', 'full:p1']));
});

it('is asked by the act that opens the New thread dialog, and by no other dialog', () => {
  known();
  const parent: PlaceRef = { id: TOPIC, kind: 'topic', name: 'Fix login', parentId: null, archived: false, status: null, folder: false };
  openNodeDialog({ type: 'new-document', parent });
  expect(forms()).toEqual([]);
  openNodeDialog({ type: 'new-thread', parent });
  expect(forms()).toEqual(['choice', 'full:p1']);
  expect(useDialogState.getState()).toMatchObject({ open: true, current: { type: 'new-thread' } });
});

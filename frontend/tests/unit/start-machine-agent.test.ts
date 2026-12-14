/** A thread in an environment on the person's own machine starts with the program installed there and the sign-in kept there. */
import { expect, it } from 'vitest';
import { NO_PICKS, resolve } from '@/features/start/choices';
import type { BindingAgent, BindingProvider, MachineRef } from '@/generated/api-types';
import { agent, environment, options, provider } from './start-fixtures';

const mode = { suggest: true, respectDefaults: true };
const unset = { provider_id: null, agent_id: null, model_name: null, effort: null, locks: { provider: false, agent: false, model: false, effort: false } };
const laptop = { id: 'm-laptop', name: 'Laptop' } as unknown as MachineRef;

function onLaptop(id: string): BindingAgent {
  const base = agent(id);
  return { ...base, agent: { ...base.agent, machine: laptop } };
}
function here(id: string): ReturnType<typeof environment> {
  return { ...environment(id, { isDefault: true }), machine: laptop };
}
function keptOnLaptop(id: string, agents: BindingAgent[]): BindingProvider {
  return { ...provider(id, { agents }), origin_machine: laptop, provider: { ...provider(id).provider, kind: 'subscription' } };
}

it('suggests the profile made on the environment\'s machine before the generic fallbacks', () => {
  const resolved = resolve(options({ defaults: unset, environments: [here('e-laptop')],
    providers: [provider('p-api', { agents: [agent('plain')] }), keptOnLaptop('p-sub', [agent('plain'), onLaptop('mine')])] }), NO_PICKS, mode);
  expect(resolved.agent?.id).toBe('mine');
  expect(resolved.provider?.id).toBe('p-sub');
});

it('takes the server\'s word for an agent where the choice form leaves its arrangements out', () => {
  // What a dialog reads first: every agent comes without its arrangements, usable or not as the server judged it there.
  const trimmed = (entry: BindingAgent, reason: string | null = null): BindingAgent => ({ ...entry, arrangements: [], usable: reason === null, reason });
  const last = { ...NO_PICKS, provider: 'p-lab', agent: 'lab' };
  const providers = [
    { ...provider('p-lab', { agents: [trimmed(agent('lab')), trimmed(onLaptop('mine'), 'arrangement_not_allowed')] }), provider: { ...provider('p-lab').provider, kind: 'subscription' as const } },
    keptOnLaptop('p-here', [trimmed(agent('lab'), 'harness_mismatch'), trimmed(onLaptop('mine'))]),
  ];
  // The person picked the environment on the laptop in this dialog: its own program and sign-in lead, before the last use.
  const picked = resolve(options({ defaults: unset, environments: [environment('e-other', { isDefault: true }), { ...environment('e-laptop'), machine: laptop }], providers }),
    { ...NO_PICKS, environment: 'e-laptop' }, mode, last);
  expect(picked.provider?.id).toBe('p-here');
  expect(picked.agent?.id).toBe('mine');
  // Where they did not pick it, what they used last stands, and it can start.
  const stood = resolve(options({ defaults: unset, environments: [here('e-laptop')], providers }), NO_PICKS, mode, last);
  expect(stood.provider?.id).toBe('p-lab');
  expect(stood.agent?.id).toBe('lab');
  // An agent the server refuses is not offered for want of its arrangements.
  expect(picked.agents.find((row) => row.id === 'lab')?.startable).toBe(false);
});

it('leads with the provider that keeps its sign-in on that machine', () => {
  const resolved = resolve(options({ defaults: unset, environments: [here('e-laptop')],
    providers: [{ ...provider('p-other', { agents: [onLaptop('mine')] }), provider: { ...provider('p-other').provider, kind: 'subscription' } }, keptOnLaptop('p-here', [onLaptop('mine')])] }), NO_PICKS, mode);
  expect(resolved.agent?.id).toBe('mine');
  expect(resolved.provider?.id).toBe('p-here');
});

it('keeps the person\'s pick, a locked default and the place\'s default above it', () => {
  const providers = [provider('p-api', { agents: [agent('plain')] }), keptOnLaptop('p-sub', [agent('plain'), onLaptop('mine')])];
  const base = { environments: [here('e-laptop')], providers };
  expect(resolve(options({ ...base, defaults: unset }), { ...NO_PICKS, agent: 'plain' }, mode).agent?.id).toBe('plain');
  expect(resolve(options({ ...base, defaults: { ...unset, agent_id: 'plain' } }), NO_PICKS, mode).agent?.id).toBe('plain');
  expect(resolve(options({ ...base, defaults: { ...unset, agent_id: 'plain', locks: { ...unset.locks, agent: true } } }), NO_PICKS, mode).agent?.id).toBe('plain');
});

it('suggests a provider with which a thread can start, not the first that can be chosen', () => {
  // The first provider in the server's order runs no profile here; the second does.
  const empty = provider('p-first', { agents: [agent('cannot', { reason: 'incompatible' })] });
  const resolved = resolve(options({ defaults: unset, environments: [environment('e1', { isDefault: true })],
    providers: [empty, provider('p-works', { agents: [agent('plain')] })] }), NO_PICKS, mode);
  expect(resolved.provider?.id).toBe('p-works');
  expect(resolved.agent?.id).toBe('plain');
  expect(resolved.missing).toEqual([]);
});

it('lets the provider used last yield when nothing can start with it now, and keeps it when nothing can start anywhere', () => {
  const stale = provider('p-last', { agents: [agent('gone', { reason: 'harness_unreported' })] });
  const last = { ...NO_PICKS, provider: 'p-last', agent: 'gone' };
  const base = { defaults: unset, environments: [environment('e1', { isDefault: true })] };
  expect(resolve(options({ ...base, providers: [stale, provider('p-works', { agents: [agent('plain')] })] }), NO_PICKS, mode, last).provider?.id).toBe('p-works');
  expect(resolve(options({ ...base, providers: [provider('p-none', { agents: [] }), stale] }), NO_PICKS, mode, last).provider?.id).toBe('p-last');
});

it('suggests, among the providers a thread can start with, the one whose profile is on the environment\'s machine', () => {
  // The place names a default provider that cannot be chosen now, so no agent leads; the suggestion still follows the machine.
  const down = { ...provider('p-default', { agents: [agent('plain')] }), usable: false, reason: 'no_use' };
  const resolved = resolve(options({ defaults: { ...unset, provider_id: 'p-default' }, environments: [here('e-laptop')],
    providers: [down, provider('p-api', { agents: [agent('plain')] }), keptOnLaptop('p-sub', [onLaptop('mine')])] }), NO_PICKS, { suggest: true });
  expect(resolved.provider?.id).toBe('p-sub');
  expect(resolved.agent?.id).toBe('mine');
});

it('says why of the provider used last when nothing can start anywhere, and suggests no provider no agent can use', () => {
  // The person's subscription lost its sign-in; the only provider that can be chosen runs no profile here.
  const signedOut = { ...provider('p-last', { agents: [agent('mine')] }), provider: { ...provider('p-last').provider, status: 'needs_setup' as const } };
  const last = { ...NO_PICKS, provider: 'p-last', agent: 'mine' };
  const resolved = resolve(options({ defaults: unset, environments: [environment('e1', { isDefault: true })],
    providers: [provider('p-other', { agents: [agent('cannot', { reason: 'incompatible' })] }), signedOut] }), NO_PICKS, mode, last);
  expect(resolved.provider).toBeNull();
  expect(resolved.missing[0]).toMatchObject({ kind: 'provider', lastUsed: true, none: false });
  expect(resolved.missing[0]?.kind === 'provider' ? resolved.missing[0].unusable?.id : null).toBe('p-last');
  // With a provider a thread can start with, that one is suggested and nothing is said of the last one.
  const other = resolve(options({ defaults: unset, environments: [environment('e1', { isDefault: true })],
    providers: [provider('p-works', { agents: [agent('plain')] }), signedOut] }), NO_PICKS, mode, last);
  expect(other.provider?.id).toBe('p-works');
  expect(other.missing).toEqual([]);
});

it('keeps the person\'s provider and the place\'s default although nothing can start with them', () => {
  const empty = provider('p-empty', { agents: [] });
  const works = provider('p-works', { agents: [agent('plain')] });
  const base = { environments: [environment('e1', { isDefault: true })], providers: [empty, works] };
  expect(resolve(options({ ...base, defaults: unset }), { ...NO_PICKS, provider: 'p-empty' }, mode).provider?.id).toBe('p-empty');
  expect(resolve(options({ ...base, defaults: { ...unset, provider_id: 'p-empty' } }), NO_PICKS, mode).provider?.id).toBe('p-empty');
});

it('changes nothing for an environment that is not on a machine', () => {
  const resolved = resolve(options({ defaults: unset, environments: [environment('e1', { isDefault: true })],
    providers: [provider('p-api', { agents: [agent('plain')] }), keptOnLaptop('p-sub', [onLaptop('mine')])] }), NO_PICKS, mode);
  expect(resolved.agent?.id).toBe('plain');
});

const ME = 'u-me';
const owned = (id: string, owner: string, more: object = {}) => { const row = environment(id); return { ...row, environment: { ...row.environment, owner: { ...row.environment.owner, id: owner } }, ...more }; };

it('suggests the environment the person owns, the newest, before those of others, where nothing else decides', () => {
  const noHost = { can_create: { allowed: true, missing: [] }, hosts: [] };
  const rows = [owned('e-a', 'someone'), owned('e-b', ME), owned('e-c', ME)];
  const resolved = resolve(options({ ...noHost, environments: rows, environment_default: 'fresh' }), NO_PICKS, { ...mode, viewer: ME });
  expect(resolved.environment?.environment.id).toBe('e-c');
  expect(resolve(options({ ...noHost, environments: rows, environment_default: 'fresh' }), NO_PICKS, mode).environment?.environment.id).toBe('e-a');
});

it('keeps the place\'s default and the person\'s pick above their own environment', () => {
  const noHost = { can_create: { allowed: true, missing: [] }, hosts: [] };
  const rows = [owned('e-a', 'someone', { is_default: true }), owned('e-c', ME)];
  expect(resolve(options({ ...noHost, environments: rows }), NO_PICKS, { ...mode, viewer: ME }).environment?.environment.id).toBe('e-a');
  expect(resolve(options({ ...noHost, environments: rows }), { ...NO_PICKS, environment: 'e-a' }, { ...mode, viewer: ME }).environment?.environment.id).toBe('e-a');
});

it('suggests the program and the sign-in of the suggested own environment\'s machine, not another machine\'s', () => {
  // Nothing picked, no default of the place, nothing used before: the person's own environment is suggested, and with it the
  // profile on its machine and the provider kept there, though another machine's profile stands first in the list.
  const noHost = { can_create: { allowed: true, missing: [] }, hosts: [] };
  const elsewhere = owned('e-lab', 'someone');
  const mine = { ...owned('e-mine', ME), machine: laptop };
  const resolved = resolve(options({ ...noHost, defaults: unset, environment_default: 'fresh', environments: [elsewhere, mine],
    providers: [{ ...provider('p-lab', { agents: [agent('on-lab')] }), provider: { ...provider('p-lab').provider, kind: 'subscription' } }, keptOnLaptop('p-mine', [onLaptop('on-mine')])] }), NO_PICKS, { ...mode, viewer: ME });
  expect(resolved.environment?.environment.id).toBe('e-mine');
  expect(resolved.agent?.id).toBe('on-mine');
  expect(resolved.provider?.id).toBe('p-mine');
});

it("follows an environment the person picks onto another computer: that computer's program and sign-in, not the last used", () => {
  // Used last: the first computer's environment, program and sign-in. The person now picks the environment on the laptop.
  const first = { id: 'm-first', name: 'First' } as unknown as MachineRef;
  const onFirst = (id: string): BindingAgent => { const base = agent(id); return { ...base, agent: { ...base.agent, machine: first } }; };
  const keptOnFirst: BindingProvider = { ...provider('p-first', { agents: [onFirst('on-first')] }), origin_machine: first, provider: { ...provider('p-first').provider, kind: 'subscription' } };
  const base = options({ defaults: unset, environment_default: 'fresh', environments: [{ ...environment('e-first'), machine: first }, { ...environment('e-laptop'), machine: laptop }],
    providers: [keptOnFirst, keptOnLaptop('p-laptop', [onLaptop('on-laptop')])] });
  const last = { ...NO_PICKS, environment: 'e-first', agent: 'on-first', provider: 'p-first' };
  // Nothing picked: the last use stands whole.
  const asBefore = resolve(base, NO_PICKS, mode, last);
  expect(asBefore.agent?.id).toBe('on-first');
  // The laptop's environment picked: its own program and the sign-in kept there lead.
  const picked = resolve(base, { ...NO_PICKS, environment: 'e-laptop' }, mode, last);
  expect(picked.environment?.environment.id).toBe('e-laptop');
  expect(picked.agent?.id).toBe('on-laptop');
  expect(picked.provider?.id).toBe('p-laptop');
  // A program the person picked in the dialog stays, whatever the environment.
  expect(resolve(base, { ...NO_PICKS, environment: 'e-laptop', agent: 'on-first' }, mode, last).agent?.id).toBe('on-first');
});

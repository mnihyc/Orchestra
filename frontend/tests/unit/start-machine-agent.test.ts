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


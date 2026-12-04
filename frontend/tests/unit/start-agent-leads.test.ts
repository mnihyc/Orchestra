/** The agent leads the start dialog: the provider and the model follow it. The person's last with that agent first, then the
 * place's own default where it works with the agent, then a provider whose model the agent's program speaks natively (a
 * subscription before an API), then any that runs it; a provider the person chose by hand is kept. */
import { describe, expect, it } from 'vitest';

import { type Mode, NO_PICKS, providersForAgent, resolve } from '@/features/start/choices';
import type { Arrangement, BindingProvider } from '@/generated/api-types';

import { agent, arrangement, model, options, provider } from './start-fixtures';

const SUGGEST: Mode = { suggest: true };
const translated = (): Arrangement => {
  const open = arrangement('separated', 1);
  return { ...open, isolation: { ...open.isolation, translation: { from: 'messages', to: 'responses', title: 'Gateway', losses: { preserved: [], approximated: [], dropped: [] } } } };
};
const through = (id: string, kind: 'api' | 'subscription', agents: ReturnType<typeof agent>[], models = [model(`${id}-m1`), model(`${id}-m2`)]): BindingProvider => {
  const row = provider(id, { agents, models });
  return { ...row, provider: { ...row.provider, kind } };
};
const speaks = (id: string) => agent(id, { arrangements: [arrangement('separated', 1)] });
const via = (id: string) => agent(id, { arrangements: [translated()] });
const place = (providers: BindingProvider[], defaults: Partial<ReturnType<typeof options>['defaults']> = {}) => options({ providers,
  defaults: { provider_id: null, agent_id: null, model_name: null, effort: null, locks: { provider: false, agent: false, model: false, effort: false }, ...defaults } });

describe('the provider that follows the agent', () => {
  it('takes a provider whose model the program speaks natively before one that translates for it', () => {
    const open = place([through('p1', 'api', [via('claude')]), through('p2', 'api', [speaks('claude')])]);
    const resolved = resolve(open, { ...NO_PICKS, agent: 'claude' }, SUGGEST);
    expect([resolved.provider?.id, resolved.agent?.id, resolved.model?.model_name]).toEqual(['p2', 'claude', 'p2-m1']);
  });

  it('prefers a subscription among the native ones, and the translated one only when no native one runs it', () => {
    const open = place([through('p1', 'api', [speaks('claude')]), through('p2', 'subscription', [speaks('claude')]), through('p3', 'api', [via('other')])]);
    expect(providersForAgent(open, 'claude').map((row) => row.id)).toEqual(['p2', 'p1']);
    const only = place([through('p1', 'api', [via('claude')]), through('p2', 'subscription', [via('claude')])]);
    expect(providersForAgent(only, 'claude').map((row) => row.id)).toEqual(['p2', 'p1']);
    expect(resolve(only, { ...NO_PICKS, agent: 'claude' }, SUGGEST).provider?.id).toBe('p2');
  });

  it('keeps what the person used last with that agent where the place names no provider, and the place’s default where it runs the agent', () => {
    const open = place([through('p1', 'api', [via('claude')]), through('p2', 'subscription', [speaks('claude')]), through('p3', 'api', [via('claude')])], { agent_id: 'claude' });
    const last = { ...NO_PICKS, provider: 'p3', agent: 'claude', model: 'p3-m2' };
    const again = resolve(open, NO_PICKS, SUGGEST, last);
    expect([again.provider?.id, again.agent?.id, again.model?.model_name]).toEqual(['p3', 'claude', 'p3-m2']);
    const named = place([through('p1', 'api', [via('claude')]), through('p2', 'subscription', [speaks('claude')])], { provider_id: 'p1' });
    expect(resolve(named, { ...NO_PICKS, agent: 'claude' }, SUGGEST).provider?.id).toBe('p1');
  });

  it('never replaces a default that cannot be used behind the person’s back', () => {
    const open = place([through('p1', 'api', [speaks('claude')]), through('p2', 'subscription', [speaks('claude')])], { provider_id: 'p1', agent_id: 'claude' });
    open.providers = [{ ...open.providers[0]!, usable: false }, open.providers[1]!];
    expect(resolve(open, NO_PICKS, { suggest: true, respectDefaults: true }).provider).toBeNull();
  });

  it('never leaves the agent the person wants shut because of the provider the place preselected', () => {
    const open = place([through('p1', 'subscription', [speaks('codex')]), through('p2', 'subscription', [speaks('claude')])], { provider_id: 'p1', agent_id: 'codex' });
    const resolved = resolve(open, { ...NO_PICKS, agent: 'claude' }, SUGGEST);
    expect([resolved.provider?.id, resolved.agent?.id]).toEqual(['p2', 'claude']);
    expect(resolved.missing).toEqual([]);
  });

  it('keeps a provider the person chose by hand, and starts as before where nobody leads', () => {
    const open = place([through('p1', 'subscription', [speaks('claude')]), through('p2', 'api', [speaks('claude'), speaks('codex')])]);
    expect(resolve(open, { ...NO_PICKS, provider: 'p2', agent: 'claude' }, SUGGEST).provider?.id).toBe('p2');
    expect(resolve(open, NO_PICKS, SUGGEST).provider?.id).toBe('p1');
  });
});

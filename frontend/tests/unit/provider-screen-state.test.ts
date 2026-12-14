/** QS-009/QS-029: provider origins, setup reasons and credential requirements stay factual in both catalogues. */
import { beforeAll, describe, expect, it } from 'vitest';
import { i18n, loadSearchCatalogues } from '@/i18n';
import { knownPlaces } from '@/lib/placeLabel';
import { endpointsNeedNoKey } from '@/features/resources/providers/details';
import { providerLabels,providerPickerLabels } from '@/features/resources/providers/labels';
import { PROVIDER_NEXT, providerState, providerWhat } from '@/features/resources/providers/state';
import { formatTimeOfDay } from '@/lib/time';
import { PLAN_NOW, planProvider } from './provider-plan-fixtures';
import { MODEL_ESTIMATE } from '../doubles/fixtures';

const roots = knownPlaces([
  {id:'acme',name:'Acme',above:[]},
  {id:'beta',name:'Beta',above:[]},
]);
const keyEndpoint = {protocol:'openai-responses',base_url:'https://example.invalid/v1',options:{}};
beforeAll(async () => { await loadSearchCatalogues(); });

describe('QS-009 provider names', () => {
  it('uses the same place labels for equal names across orgs and leaves unique names alone', () => {
    const acme=planProvider({id:'first',name:'Scripted model',org_id:'acme',home:{id:'acme',kind:'org',name:'Acme',redacted:false}});
    const beta=planProvider({id:'second',name:'Scripted model',org_id:'beta',home:{id:'beta',kind:'org',name:'Beta',redacted:false}});
    const unique=planProvider({id:'third',name:'Other model'});
    const labels=providerLabels([acme,beta,unique],roots);
    expect(labels.get(acme.id)).toBe('Scripted model (Acme)');
    expect(labels.get(beta.id)).toBe('Scripted model (Beta)');
    expect(labels.get(unique.id)).toBe('Other model');
  });
  it('does not reveal a cached name when the current origin is redacted', () => {
    const hidden=planProvider({id:'hidden',name:'Same',org_id:'private',home:{id:'private',kind:'org',name:null,redacted:true}});
    const visible=planProvider({id:'visible',name:'Same',org_id:'beta',home:{id:'beta',kind:'org',name:'Beta',redacted:false}});
    const cached=knownPlaces([{id:'private',name:'Private org',above:[]},{id:'beta',name:'Beta',above:[]}]);
    const label=providerLabels([hidden,visible],cached).get(hidden.id);
    expect(label).toBe('Same (Ada Lovelace)');
    expect(label).not.toContain('Private org');
  });
  it('uses readable homes, then owners, and never a compact routing address in a picker',()=>{
    const acme=planProvider({id:'a',name:'Shared',home:{id:'acme',kind:'org',name:'Acme',redacted:false},org_id:'acme'});
    const beta=planProvider({id:'b',name:'Shared',home:{id:'beta',kind:'org',name:'Beta',redacted:false},org_id:'beta'});
    const labels=providerPickerLabels([acme,beta],[acme,beta]);
    expect(labels.get('a')).toBe('Shared (Acme)');expect(labels.get('b')).toBe('Shared (Beta)');
    const colleague=planProvider({...acme,id:'c',owner:{...acme.owner,id:'grace',display_name:'Grace'}});
    const owners=providerPickerLabels([acme,colleague],[acme,colleague]);
    expect(owners.get('a')).toBe('Shared (Ada Lovelace)');expect(owners.get('c')).toBe('Shared (Grace)');
    const compact=providerPickerLabels([{...acme,address:'acme.ada.shared'},{...beta,address:'beta.grace.shared'}]);
    expect(compact.get('a')).toBe('Shared');expect(compact.get('b')).toBe('Shared');
    expect([...compact.values()].join(' ')).not.toMatch(/acme\.ada|beta\.grace/);
  });
});

for (const language of ['en','zh-CN'] as const) describe('QS-029 setup in ' + language, () => {
  const t=i18n.getFixedT(language);
  const state=(provider:ReturnType<typeof planProvider>)=>providerState(provider,t,{locale:language,timeZone:'UTC'},PLAN_NOW);
  it('names the missing key and gives the key act', () => {
    const result=state(planProvider({kind:'api',status:'needs_setup',upstreams:[keyEndpoint]}));
    expect(result).toMatchObject({text:t('providers.phrase.needsKey'),detail:t('providers.overview.needsKeyLead'),next:'key'});
    expect(PROVIDER_NEXT[result.next ?? 'settings'].tab).toBe('key');
  });
  it('does not ask for a key that every endpoint explicitly says it needs none of', () => {
    const provider=planProvider({kind:'api',status:'needs_setup',upstreams:[{...keyEndpoint,options:{auth:'none'}}]});
    expect(endpointsNeedNoKey(provider)).toBe(true);
    expect(state(provider)).toMatchObject({text:t('providers.phrase.needsModel'),next:'models'});
    provider.facts_state.plan='unsupported';
    expect(providerWhat(provider,(kind)=>kind,t)).toBe(t('providers.what.apiOpen',{count:1}));
    provider.upstreams.push({...keyEndpoint,protocol:'anthropic-messages'});
    expect(endpointsNeedNoKey(provider)).toBe(false);
    expect(state(provider).next).toBe('key');
  });
  it('asks a signed-in subscription to enable a model rather than sign in again', () => {
    const provider=planProvider({status:'needs_setup'});
    expect(state(provider).next).toBe('models');
    provider.facts.credential=null;
    expect(state(provider).next).toBe('signIn');
  });
  it('keeps an unexplained setup state actionable and shows its actual explanation when supplied', () => {
    const provider=planProvider({kind:'api',status:'needs_setup',placement:'connected',key_set:true,upstreams:[keyEndpoint],
      models:[{ ...MODEL_ESTIMATE,id:'model',model_name:'example',display_name:'Example',parameters:{},groups:[],enabled:true,source:'manual'}]});
    expect(state(provider)).toMatchObject({next:'settings',detail:t('providers.overview.checkSetupLead')});
    provider.status_detail='The keeping machine needs its endpoint configuration reviewed.';
    expect(state(provider).detail).toBe(provider.status_detail);
  });
  it('says that a managed provider\'s container could not be made, and why, before it asks for a sign-in', () => {
    const provider=planProvider({status:'needs_setup',status_detail:'its runtime could not be made: The recorded host connector is no longer running.'});
    provider.facts.credential=null;
    expect(state(provider)).toMatchObject({text:t('providers.phrase.needsRuntime'),detail:provider.status_detail,next:'runtime'});
    expect(PROVIDER_NEXT[state(provider).next ?? 'settings'].tab).toBe('runtime');
    provider.status_detail='its runtime could not be made (starting): The host is offline.';
    expect(state(provider)).toMatchObject({detail:provider.status_detail,next:'runtime'});
    provider.status_detail='making its runtime was cancelled';
    expect(state(provider)).toMatchObject({detail:provider.status_detail,next:'runtime'});
    // A new provider that nothing has failed for still begins at its sign-in, which starts its container.
    provider.status_detail=null;
    expect(state(provider)).toMatchObject({text:t('providers.phrase.needsSignIn'),next:'signIn'});
  });
  it('points to the runtime when its key and models are ready but no managed runtime exists', () => {
    const provider=planProvider({kind:'api',status:'needs_setup',key_set:true,upstreams:[keyEndpoint],
      models:[{ ...MODEL_ESTIMATE,id:'model',model_name:'example',display_name:'Example',parameters:{},groups:[],enabled:true,source:'manual'}]});
    expect(state(provider)).toMatchObject({text:t('providers.phrase.needsRuntime'),detail:t('providers.overview.needsRuntimeLead'),next:'runtime'});
  });
});

for (const language of ['en', 'zh-CN'] as const) it(`distinguishes observed vendor quota from refused calls in ${language}`, () => {
  const t = i18n.getFixedT(language);
  const current = (status: 'exhausted' | 'disabled' | 'error') => providerState(planProvider({ status, status_detail: null }), t, { locale: language, timeZone: 'UTC' }, PLAN_NOW);
  expect(current('exhausted').text).toContain(language === 'en' ? 'Vendor limit reported' : '厂商报告已达限额');
  expect(current('exhausted').text).toContain(language === 'en' ? 'calls allowed' : '仍可请求');
  expect(current('disabled').text).not.toContain(language === 'en' ? 'calls allowed' : '仍可请求');
  expect(current('error').text).not.toContain(language === 'en' ? 'calls allowed' : '仍可请求');
});

for (const language of ['en', 'zh-CN'] as const) it(`says a provider whose plan window is full takes no turn until that window resets, in ${language}`, () => {
  const t = i18n.getFixedT(language);
  const context = { locale: language, timeZone: 'UTC' };
  const resets = '2026-10-14T16:50:00.000Z';
  const base = planProvider({ status: 'ready' });
  // A credential far from lapsing, so that nothing else colours the state.
  const facts = { ...base.facts, credential: base.facts.credential === null ? null : { ...base.facts.credential, expires_at: '2027-01-01T00:00:00.000Z' } };
  const full = (window: Partial<NonNullable<typeof facts.windows>[number]>, more: Partial<typeof facts> = {}) => planProvider({ status: 'ready',
    facts: { ...facts, ...more, windows: [{ ...facts.windows[0]!, used_percent: 100, resets_at: resets, reset_not_started: null, ...window }] } });
  const state = (provider: ReturnType<typeof planProvider>) => providerState(provider, t, context, PLAN_NOW);
  expect(state(planProvider({ status: 'ready', facts }))).toMatchObject({ tone: 'success', text: t('providers.phrase.ready') });
  // "5h 100% · Limit reached · resets in 4h 50m" on its card: the state says the same, with when it can take a turn again.
  expect(state(full({}))).toMatchObject({ tone: 'warning', text: t('providers.phrase.limitUntil', { time: formatTimeOfDay(resets, context, PLAN_NOW) }), next: null });
  // A window of one family of models leaves the others; a reading too old to trust and a window already reset say nothing.
  expect(state(full({ model_family: 'Fable' })).text).toBe(t('providers.phrase.ready'));
  expect(state(full({}, { field_times: { ...facts.field_times, windows: '2026-10-14T09:00:00.000Z' } })).text).toBe(t('providers.phrase.ready'));
  expect(state(full({ resets_at: '2026-10-14T11:00:00.000Z' })).text).toBe(t('providers.phrase.ready'));
  // Extra usage that is on and has room carries turns past the window.
  const extra = { enabled: true, limit_reached: false, disabled_reason: null, limit: '20', used: '2', used_percent: 10, unit: 'USD', decimal_places: 2 };
  expect(state(full({}, { extra_usage: extra })).text).toBe(t('providers.phrase.ready'));
  expect(state(full({}, { extra_usage: { ...extra, limit_reached: true } })).tone).toBe('warning');
});

for (const language of ['en', 'zh-CN'] as const) it(`says how long a token has left in days, hours or minutes, as it is, in ${language}`, () => {
  const t = i18n.getFixedT(language);
  const context = { locale: language, timeZone: 'UTC' };
  const base = planProvider({ status: 'ready' });
  const ends = (ms: number) => planProvider({ status: 'ready', facts: { ...base.facts, credential: base.facts.credential === null ? null : { ...base.facts.credential, expires_at: new Date(PLAN_NOW + ms).toISOString() } } });
  const words = (ms: number) => providerState(ends(ms), t, context, PLAN_NOW).text;
  const HOUR = 3_600_000;
  // The lab's token had eight hours left and the page said "1 day".
  expect(words(8 * HOUR + 600_000)).toBe(t('providers.phrase.lapsesHours', { count: 8 }));
  expect(words(3 * 86_400_000)).toBe(t('providers.phrase.lapses', { count: 3 }));
  expect(words(HOUR)).toBe(t('providers.phrase.lapsesHours', { count: 1 }));
  expect(words(40 * 60_000)).toBe(t('providers.phrase.lapsesMinutes', { count: 40 }));
  expect(words(20_000)).toBe(t('providers.phrase.lapsesMinutes', { count: 1 }));
  if (language === 'en') expect(words(8 * HOUR + 600_000)).toBe('Token lapses in 8 hours');
});

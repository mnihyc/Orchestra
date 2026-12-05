import { unplacedGrouping } from '../doubles/resource-grouping';
/** Provider policy captions name the controlling place in both languages. */
import { expect, it } from 'vitest';
import { providerWhy } from '@/features/start/words';
import type { ProviderRow } from '@/features/start/choices';
import { i18n, setLocale } from '@/i18n';
import { harnessName } from '../doubles/harness-names';

it('keeps a forbidden provider visible with the actual controlling place', async () => {
  const row:ProviderRow = { id:'provider',isDefault:false,choosable:false,why:{ kind:'reason',reason:'provider_not_allowed' },entry:{ ...unplacedGrouping(), owner:null, provider:{ id:'provider',name:'Team Pro',kind:'subscription',harness_kind:'fake', harness: harnessName('fake'),address:'acme.team.pro',status:'ready',placement:'managed' },usable:false,reason:'provider_not_allowed',policy_scope:{ id:'project',name:'Research',kind:'project',redacted:false },models:[],agents:[] } };
  expect(providerWhy(row,null,i18n.t.bind(i18n))).toBe('Not allowed by Research');
  await setLocale('zh-CN');
  expect(providerWhy(row,null,i18n.t.bind(i18n))).toBe('Research 不允许使用');
  await setLocale('en');
});

it('says what a provider that needs setting up still needs, never its state label', () => {
  const row = (setup: unknown):ProviderRow => ({ id:'provider',isDefault:true,choosable:false,why:{ kind:'status',status:'needs_setup' },entry:{ ...unplacedGrouping(), owner:null, provider:{ id:'provider',name:'Fresh key',kind:'api',harness_kind:'fake', harness: harnessName('fake'),address:'acme.fresh',status:'needs_setup',placement:'managed' },usable:false,reason:null,policy_scope:null,setup,models:[],agents:[] } } as unknown as ProviderRow);
  const say = (setup: unknown) => providerWhy(row(setup),null,i18n.t.bind(i18n));
  expect(say(null)).toBe('it needs a credential or a model before it can be used');
  expect(say({ reason:'needs_model' })).toBe('it needs a model before it can be used');
  expect(say({ reason:'needs_sign_in' })).toBe('it needs to be signed in');
  expect(say({ reason:'sign_in_lapsed' })).toBe('its sign-in has expired');
  for (const setup of [null, { reason:'needs_model' }]) expect(say(setup)).not.toMatch(/Needs|needs_setup/);
});

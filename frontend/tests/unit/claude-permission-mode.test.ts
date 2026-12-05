/** Reported native modes are human-readable without replacing the requested policy. */
import { afterEach, expect, it } from 'vitest';
import { nativeChangeValue, markerSentence } from '@/features/timeline/items/Marker';
import { i18n, setLocale } from '@/i18n';

afterEach(async()=>{await setLocale('en');});
for(const locale of ['en','zh-CN'] as const) it(`shows Claude's actual permission mode in the thread (${locale})`,async()=>{
  await setLocale(locale);
  const labels={default:'choiceCatalog.approvalMode.ask.name',acceptEdits:'choiceCatalog.approvalMode.on_request.name',auto:'choiceCatalog.approvalMode.auto.name',bypassPermissions:'choiceCatalog.approvalMode.bypass.name',plan:'harnessChanges.values.plan'} as const;
  for(const [mode,key] of Object.entries(labels)) {
    const reported={native_mode:mode};
    const shown=i18n.t('harnessChanges.ownValue',{name:i18n.t(key),own:mode});
    expect(nativeChangeValue('approval_mode',reported,i18n.t)).toBe(shown);
    expect(nativeChangeValue('approval_mode',reported,i18n.t,true)).toBe(i18n.t(key));
    const line=markerSentence({marker:'harness_changed',data:{program:'Claude Code',change:'approval_mode',subject:null,
      previous:{state:'unsupported'},value:reported,expected:{state:'told',value:{native_mode:'default'}},
      changed:false,diverged:mode!=='default',next_turn:false,turn_id:'turn',reported_at:'2026-11-07T00:00:00Z'}},i18n.t,{locale});
    expect(line).toContain('Claude Code');
    expect(line).toContain(i18n.t('harnessChanges.settings.approval_mode'));
    expect(line).toContain(shown);
  }
  expect(nativeChangeValue('approval_mode',{native_mode:'future-native-mode'},i18n.t)).toBe('future-native-mode');
  const policies:[Record<string,string>,string,string][]=[
    [{policy:'never'},'choiceCatalog.approvalMode.bypass.name','never'],
    [{policy:'untrusted'},'choiceCatalog.approvalMode.ask.name','untrusted'],
    [{policy:'on-request'},'choiceCatalog.approvalMode.on_request.name','on-request'],
    [{policy:'on-request',reviewer:'auto_review'},'choiceCatalog.approvalMode.auto.name','auto_review'],
    [{policy:'on-failure'},'harnessChanges.values.onFailure','on-failure'],
  ];
  for(const [reported,key,own] of policies) {
    expect(nativeChangeValue('approval_mode',reported,i18n.t)).toBe(i18n.t('harnessChanges.ownValue',{name:i18n.t(key),own}));
    expect(nativeChangeValue('approval_mode',reported,i18n.t,true)).toBe(i18n.t(key));
  }
  expect(nativeChangeValue('approval_mode',{native_mode:'future-native-mode'},i18n.t,true)).toBe('future-native-mode');
});

it('names a model as the model chip does, and an effort by its term, in the lines about them',()=>{
  const names=(model:string)=>model==='claude-haiku-5-5'?'Haiku 5.5':model;
  const by={id:'u',display_name:'Verify bot',avatar:null} as never;
  const changed=markerSentence({marker:'model_changed',data:{by,effort:{from:'low',to:'medium'},from:null,to:'claude-haiku-5-5'}},i18n.t,{locale:'en',modelName:names});
  expect(changed).toContain('Haiku 5.5');
  expect(changed).not.toContain('claude-haiku-5-5');
  expect(changed).toContain(i18n.t('choiceCatalog.effort.medium.name',{defaultValue:'medium'}));
  const reported=markerSentence({marker:'harness_changed',data:{program:'Claude Code',change:'model',subject:null,previous:{state:'unsupported'},value:'claude-haiku-5-5',
    expected:{state:'unsupported'},changed:true,diverged:false,next_turn:false,turn_id:null,reported_at:'2026-11-07T00:00:00Z'}},i18n.t,{locale:'en',modelName:names});
  expect(reported).toContain('Haiku 5.5');
  expect(reported).not.toContain('claude-haiku-5-5');
});

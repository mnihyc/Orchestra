/** One setting, one name: "Tool access" with the values Read only, Workspace and Full access wherever the person meets it. */
import { describe, expect, it } from 'vitest';
import { i18n, setLocale } from '@/i18n';
import { offeredChoice } from '@/i18n/choices';

const WORDS = {
  en: { setting: 'Tool access', read_only: 'Read only', workspace: 'Workspace', open: 'Full access' },
  'zh-CN': { setting: '工具权限', read_only: '只读', workspace: '工作区', open: '完全访问' },
} as const;
const OLD = ['Orch tools', 'Sandbox', 'Workspace writes', 'Open', 'Tool confinement', '开放', '开放模式', '工作区可写', '工作区写入', '工具隔离'];

describe('the names of the tool access setting', () => {
  it('names the setting and its three values the same on every screen, in both languages', async () => {
    try {
      for (const locale of ['en', 'zh-CN'] as const) {
        await setLocale(locale);
        const words = WORDS[locale];
        expect(i18n.t('settingRegistry.sandbox.mode.title'), `${locale}: the setting`).toBe(words.setting);
        expect(i18n.t('composer.confinement.title'), `${locale}: the composer`).toBe(words.setting);
        expect(i18n.t('templates.fields.sandbox.title'), `${locale}: the template field`).toBe(words.setting);
        for (const mode of ['read_only', 'workspace', 'open'] as const) {
          const name = words[mode];
          expect(offeredChoice(i18n.t, 'sandboxLevel', mode)?.name, `${locale}: ${mode} choice`).toBe(name);
          expect(i18n.t(`sandboxReadiness.modes.${mode}.name`), `${locale}: ${mode} readiness`).toBe(name);
          expect(i18n.t(`machines.policy.sandbox.${mode}`), `${locale}: ${mode} machine policy`).toBe(name);
          expect(i18n.t(`templates.choices.sandbox.default.${mode}.name`), `${locale}: ${mode} template`).toBe(name);
        }
        expect(i18n.t('harnessChanges.values.workspace')).toBe(words.workspace);
        expect(i18n.t('harnessChanges.values.open')).toBe(words.open);
        expect(i18n.t('composer.confinement.runAs', { mode: words.open })).toContain(words.open);
        for (const old of OLD) {
          expect(i18n.t('settingRegistry.sandbox.mode.title')).not.toBe(old);
          expect(offeredChoice(i18n.t, 'sandboxLevel', 'workspace')?.name).not.toBe(old);
          expect(offeredChoice(i18n.t, 'sandboxLevel', 'open')?.name).not.toBe(old);
        }
      }
    } finally { await setLocale('en'); }
  });
});

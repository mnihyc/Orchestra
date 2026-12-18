/** A turn that failed because the program is not signed in says so, in both languages, and not that a sign-in was refused. */
import { afterAll, beforeAll, expect, it } from 'vitest';

import { i18n, setLocale, startI18n } from '@/i18n';
import english from '@/i18n/en.json';
import chinese from '@/i18n/zh-CN.json';
import { errorText } from '@/ui/errorText';

beforeAll(async () => { await startI18n('en'); });
afterAll(async () => { await setLocale('en'); });

it('words a failure with the reason signed_out apart from a refused credential', async () => {
  for (const [locale, catalogue] of [['en', english], ['zh-CN', chinese]] as const) {
    await setLocale(locale);
    const t = i18n.t.bind(i18n);
    const refused = errorText({ code: 'provider_unauthorized', message: 'Not logged in', reason: null }, t, { locale });
    const signedOut = errorText({ code: 'provider_unauthorized', message: 'Not logged in', reason: 'signed_out' }, t, { locale });
    expect(refused.message).toBe(catalogue.ui.error.providerSignIn);
    expect(signedOut.message).toBe(catalogue.ui.error.providerSignedOut);
    expect(signedOut.message).not.toBe(refused.message);
    expect(signedOut.code).toBe('provider_unauthorized');
  }
});

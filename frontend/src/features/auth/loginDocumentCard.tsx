/** The sign-in card as the document carries it: this component's own render, one markup for each language.
 *
 * The build cannot run a screen, so the markup is made here (`npm run generate:login-card`) into `build/login-card.json`, which
 * the build puts into the sign-in document, and a unit test fails when that file is not what this renders now. The installation's
 * name, release and way of taking new people are not known to the build: the document's start-up script writes them from the
 * public policy the edge puts into it, into the places this marks (`data-orch-name`, `data-orch-version`, `data-orch-foot`).
 */
import { createInstance } from 'i18next';
import { LucideProvider } from 'lucide-react';
import type { ReactNode } from 'react';
import { I18nextProvider, initReactI18next } from 'react-i18next';
import { renderToStaticMarkup } from 'react-dom/server';

import type { Locale, RegistrationMode } from '@/generated/api-types';
import { AuthFramePicture } from '@/features/auth/Frame';
import { HumanCheckPicture } from '@/features/auth/HumanCheck';
import { forgotLinkClasses, LoginCardPicture, LoginFoot } from '@/features/auth/LoginCardPicture';
import { LOCALES } from '@/i18n/locales';
import { Banner } from '@/ui/Banner';
import { Button } from '@/ui/Button';
import { ICON_SIZE, ICON_STROKE } from '@/ui/iconDefaults';
import { TooltipProvider } from '@/ui/Tooltip';
import { linkClasses } from '@/ui/link';

/** What stands where the installation's own words go, until the start-up script writes them. */
export const VERSION_TOKEN = '@@version@@';
export const MODES = ['open', 'invite', 'closed'] as const satisfies readonly RegistrationMode[];

export const BANDS = ['info', 'warning', 'address'] as const;
export const CHECKS = ['box', 'unseen'] as const;
export interface DocumentCards {
  title: string;
  card: string;
  foot: Record<(typeof MODES)[number], string>;
  /** The notice of the system's administrators (its text is written by the start-up script) and the changed-address notice. */
  band: Record<(typeof BANDS)[number], string>;
  /** The place of the human check where the installation asks one, empty: a box a widget is drawn into, or none. */
  check: Record<(typeof CHECKS)[number], string>;
}

async function words(locale: Locale, catalogue: unknown) {
  const i18n = createInstance();
  await i18n.use(initReactI18next).init({ lng: locale, resources: { [locale]: { translation: catalogue as Record<string, unknown> } },
    interpolation: { escapeValue: false }, initAsync: false, returnNull: false });
  return i18n;
}

/** The card of one language from that language's whole catalogue. */
export async function renderDocumentCards(locale: Locale, catalogue: unknown): Promise<DocumentCards> {
  const i18n = await words(locale, catalogue);
  const draw = (element: ReactNode) => renderToStaticMarkup(<LucideProvider size={ICON_SIZE} strokeWidth={ICON_STROKE}><I18nextProvider i18n={i18n}><TooltipProvider overflow={false}>{element}</TooltipProvider></I18nextProvider></LucideProvider>);
  const field = { value: '', onChange: () => undefined, name: '' };
  const register = <a href="/register" className={linkClasses}>{i18n.t('auth.links.register')}</a>;
  const card = draw(
    <AuthFramePicture name="Orch" version={VERSION_TOKEN} locale={locale} theme={null} locales={LOCALES}>
      <LoginCardPicture
        document
        login={{ ...field, name: 'login' }}
        password={{ ...field, name: 'password' }}
        forgot={<a href="/recover" className={forgotLinkClasses}>{i18n.t('auth.links.forgot')}</a>}
        foot={<p />}
      />
    </AuthFramePicture>,
  );
  const foot = Object.fromEntries(MODES.map((mode) => [mode, draw(<LoginFoot mode={mode} register={register} />)])) as DocumentCards['foot'];
  const band = {
    info: draw(<Banner tone="info">{''}</Banner>),
    warning: draw(<Banner tone="warning">{''}</Banner>),
    address: draw(<Banner onDismiss={() => undefined} action={<Button size="sm" asChild><a href="/">{i18n.t('common.open')}</a></Button>}>{i18n.t('publicAddress.changed')}</Banner>),
  } satisfies DocumentCards['band'];
  const check = { box: draw(<HumanCheckPicture boxed />), unseen: draw(<HumanCheckPicture boxed={false} />) } satisfies DocumentCards['check'];
  return { title: i18n.t('auth.login.title'), card, foot, band, check };
}

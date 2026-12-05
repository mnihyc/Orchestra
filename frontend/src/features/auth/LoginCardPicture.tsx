/** The picture of the sign-in card: the name and password fields, the link to a forgotten password and the Sign in button.
 *
 * Nothing in it reads a store, a query or a route: what it says and what the fields hold are its props. The sign-in screen
 * draws it with its state; the build draws it once for each language into the sign-in document (`build/login-card.ts`),
 * so that a new browser sees the fields with the document, and the screen takes the card over when its code has loaded.
 */
import type { ReactNode, SyntheticEvent } from 'react';
import { useTranslation } from 'react-i18next';

import type { RegistrationMode } from '@/generated/api-types';
import { AuthCardPicture } from '@/features/auth/Frame';
import { Button } from '@/ui/Button';
import { Input, type InputProps, PasswordInput } from '@/ui/Input';
import { linkClasses } from '@/ui/link';

/** What a field of the card is given: the attributes of its input, and what is wrong with it. */
export type LoginFieldProps = Omit<InputProps, 'label'>;

export interface LoginFirstStepProps {
  login: LoginFieldProps;
  password: LoginFieldProps;
  /** Above the form: what an identity provider's refusal says. */
  above?: ReactNode;
  /** In the form above the fields: the note that only an administrator signs in here. */
  before?: ReactNode;
  /** The link to a forgotten password: the screen's own router link, in the document an address. */
  forgot: ReactNode;
  /** Between the link and the button: what a refusal says, the human check. */
  between?: ReactNode;
  /** Under the button: what the check says. */
  after?: ReactNode;
  /** Under the form: the other ways in. */
  below?: ReactNode;
  pending?: boolean;
  /** The button cannot be pressed, and why. */
  off?: { reason: string } | undefined;
  onSubmit?: (event: SyntheticEvent<HTMLFormElement>) => void;
  /** Set on the document's copy, whose fields the screen reads when it takes the card over. */
  document?: boolean;
}

/** The first step of signing in: what stands in the card between its top and its foot. */
export function LoginFirstStep({ login, password, above, before, forgot, between, after, below, pending = false, off, onSubmit, document }: LoginFirstStepProps) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-4">
      {above}
      {/* A form that is sent before the screen has taken it over is a POST, never an address with a password in it. */}
      <form method="post" noValidate className="flex flex-col gap-4" onSubmit={onSubmit} data-orch-login-form={document === true ? '' : undefined}>
        {before}
        <Input
          label={t('auth.fields.login')}
          autoComplete="username"
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          autoFocus
          {...login}
        />
        <PasswordInput
          label={t('auth.fields.password')}
          autoComplete="current-password"
          {...password}
        />
        {forgot}
        {between}
        <Button type="submit" variant="primary" block pending={pending} disabled={off !== undefined} reason={off?.reason}>
          {t('auth.login.submit')}
        </Button>
        {after}
      </form>
      {below}
    </div>
  );
}

/** The whole card of the first step, as the document carries it: the card with the step and its foot. */
export function LoginCardPicture({ foot, notice, ...step }: LoginFirstStepProps & { foot: ReactNode; notice?: ReactNode }) {
  return (
    <AuthCardPicture foot={foot}>
      {notice}
      <LoginFirstStep {...step} />
    </AuthCardPicture>
  );
}

/** The line under the card: whether and how somebody new may come in. `null` is the mode the installation has not said. */
export function LoginFoot({ mode, register }: { mode: RegistrationMode; register: ReactNode }) {
  const { t } = useTranslation();
  if (mode === 'closed') return <p>{t('auth.login.closed')}</p>;
  if (mode === 'invite') return <p>{t('auth.login.byInvitation')}</p>;
  return <p>{t('auth.login.noAccount')}{' '}{register}</p>;
}

/** The link to a forgotten password, as an address. */
export const forgotLinkClasses = `${linkClasses} self-end text-sm`;

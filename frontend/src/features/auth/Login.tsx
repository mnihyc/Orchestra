/** Sign-in: identity providers, a password, a code sent by mail where somebody may use one, the second step as the answer names it, and a refusal that says which proof is closed and until when.
 *
 * A sign-in takes one proof, or two different ones from somebody who has a second step. The server
 * keeps nothing between two requests: each one carries every proof given so far. So this screen
 * remembers, for as long as it is open and nowhere else, the proof that was right, and asks for the
 * one the answer says is missing.
 */
import { useMutation, useQuery } from '@tanstack/react-query';
import { Link, useRouter } from '@tanstack/react-router';
import { type ReactNode, type SyntheticEvent, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { askEmailCode, metaQuery, resendConfirmation, signIn } from '@/api/auth';
import { ApiError, type SignInProof } from '@/api/client';
import { signInReady } from '@/api/htmlReads';
import { EmailCode } from '@/features/auth/EmailCode';
import { type HumanCheck, HumanCheckNotice, HumanCheckWidget, useHumanCheck } from '@/features/auth/HumanCheck';
import { IdentityProviders } from '@/features/auth/IdentityProviders';
import { AuthCard } from '@/features/auth/Frame';
import { forgotLinkClasses, LoginFirstStep, LoginFoot } from '@/features/auth/LoginCardPicture';
import { IdentityCallback } from '@/features/auth/IdentityCallback';
import { SessionEndedNotice } from '@/features/auth/SessionEnded';
import { recoveryCodeUsed } from '@/features/auth/recoveryCode';
import type { AuthEmailCodeSendBody, AuthLoginBody, HumanCheckAct, Meta } from '@/generated/api-types';
import { useAppearance } from '@/lib/appearance';
import { useForm } from '@/lib/forms';
import { formatTimeOfDay } from '@/lib/time';
import { loadShellFrame } from '@/shell/shellFrame';
import { adoptStaticCard, peekStaticCard } from '@/shell/staticCard';
import { Button } from '@/ui/Button';
import { ErrorAlert } from '@/ui/ErrorState';
import { InlineAlert } from '@/ui/InlineAlert';
import { Input, PasswordInput } from '@/ui/Input';
import { linkButtonClasses, linkClasses } from '@/ui/link';
import { Tooltip } from '@/ui/Tooltip';

/** What this screen asks the human check for: signing in, a code by mail, and the confirmation link again. */
const CHECKED: readonly HumanCheckAct[] = ['sign_in', 'email_code', 'resend'];

/** The proofs that were right so far, kept in this screen's memory alone. */
interface Proofs {
  login: string;
  password?: string;
  email_code?: string;
  totp?: string;
  recovery_code?: string;
}

type Stage =
  /** A name and a password. */
  | { at: 'first' }
  /** A code that was mailed as the first proof. */
  | { at: 'code'; login: string; sentAt: number }
  /** One proof more, of the ones the answer named. */
  | { at: 'second'; proofs: Proofs; methods: SignInProof[]; using: SignInProof; sentAt: number | null };

export interface LoginProps {
  /** Where to go on to once signed in: a path inside the application. */
  onward: string | null;
  /** The code a sign-in through an identity provider came back with, when it was refused. */
  callbackError: string | null;
}

/** Which of the proofs that would complete a sign-in is asked for first: the one that needs no mail. */
function firstOf(methods: SignInProof[]): SignInProof | null {
  return (['totp', 'recovery_code', 'email_code', 'password'] as const).find((method) => methods.includes(method)) ?? null;
}

export function Login({ onward, callbackError }: LoginProps) {
  const { t } = useTranslation();
  const router = useRouter();
  const meta = useQuery(metaQuery).data;
  const [stage, setStage] = useState<Stage>({ at: 'first' });
  /** What the last attempt was refused with, when the refusal belongs to the stage in view. */
  const [refused, setRefused] = useState<unknown>(null);
  /** How many attempts were refused: each one puts the reader back into the field to mend. */
  const [failures, setFailures] = useState(0);
  const [adminForm, setAdminForm] = useState(false);

  const check = useHumanCheck(CHECKED);
  /** A token for the try is being asked for: the widget runs unseen. */
  const [taking, setTaking] = useState(false);
  const enter = useMutation({ mutationFn: ({ body, token }: { body: AuthLoginBody; token: string | null }) => (token === null ? signIn(body) : signIn(body, token)) });
  const code = useMutation({ mutationFn: ({ body, token }: { body: AuthEmailCodeSendBody; token: string | null }) => (token === null ? askEmailCode(body) : askEmailCode(body, token)) });

  /** Asks for a code by mail with a token of its own: the check is asked for each request. */
  const sendCode = (body: AuthEmailCodeSendBody, onSuccess: () => void) => {
    void (async () => {
      let token: string | null;
      setTaking(true);
      try {
        token = await check.take('email_code');
      } catch {
        // The box is not ticked, or the service cannot be reached: the screen says so, and sends nothing.
        return;
      } finally {
        setTaking(false);
      }
      code.mutate({ body, token }, {
        onSuccess: () => {
          check.spend(false);
          onSuccess();
        },
        onError: () => check.spend(true),
      });
    })();
  };

  const done = () => {
    if (onward === null) void router.navigate({ to: '/', replace: true });
    else router.history.replace(onward);
  };

  /** Tries to sign in with what is at hand, and moves to the second step when the answer asks for one. */
  const attempt = (proofs: Proofs, more: Partial<Record<SignInProof, string>> = {}, onRefused?: () => void) => {
    if (enter.isPending || code.isPending || taking) return;
    setRefused(null);
    code.reset();
    void (async () => {
      let token: string | null;
      setTaking(true);
      try {
        // Every try asks for it, the second step's too: a token serves one request.
        token = await check.take('sign_in');
      } catch {
        return;
      } finally {
        setTaking(false);
      }
      // Only the public frame code is needed before the sign-in answer names the reader.
      void loadShellFrame().catch(() => undefined);
      enter.mutate(
        { body: { ...proofs, ...more }, token },
        {
          onSuccess: () => {
            check.spend(false);
            done();
            if (more.recovery_code !== undefined || proofs.recovery_code !== undefined) recoveryCodeUsed();
          },
          onError: (error) => {
            check.spend(true);
            const methods = error instanceof ApiError ? error.extra('auth.second_step_required')?.methods.filter((method) => method !== 'email_code' || meta?.mail === true) : undefined;
            const using = methods === undefined ? null : firstOf(methods);
            if (methods === undefined || using === null) {
              setRefused(error);
              setFailures((count) => count + 1);
              onRefused?.();
              return;
            }
            const right: Proofs = { ...proofs, ...more };
            setStage({ at: 'second', proofs: right, methods, using, sentAt: null });
            // Keep the verified proof while the separate request for a code is in flight. Where the check is a box
            // that the first try used up, the code is asked for at the button, after the box is ticked again.
            if (using === 'email_code' && right.password !== undefined) {
              sendCode({ login: right.login, password: right.password }, () => setStage((current) => current.at === 'second' && current.proofs === right && current.using === 'email_code'
                ? { ...current, sentAt: Date.now() } : current));
            }
          },
        },
      );
    })();
  };

  const restart = () => {
    setRefused(null);
    enter.reset();
    code.reset();
    setStage({ at: 'first' });
  };

  if (meta === undefined) return null;

  const title =
    stage.at === 'second' ? t('auth.second.title') : stage.at === 'code' ? t('auth.code.title') : t('auth.login.title');

  return (
    <AuthCard
      title={title}
      foot={
        stage.at === 'first' ? (
          <FirstFoot meta={meta} />
        ) : (
          <button type="button" className={linkButtonClasses} onClick={restart}>
            {t('auth.login.startOver')}
          </button>
        )
      }
    >
      <SessionEndedNotice />
      {stage.at === 'first' && (
        <FirstStep
          meta={meta}
          onward={onward}
          callbackError={callbackError}
          adminForm={adminForm}
          onAdminForm={() => setAdminForm(true)}
          pending={enter.isPending || taking}
          asking={code.isPending}
          refused={refused}
          codeError={code.error}
          check={check}
          onSubmit={(login, password, onRefused) => attempt({ login, password }, {}, onRefused)}
          onMailCode={(login) => {
            setRefused(null);
            sendCode({ login }, () => setStage({ at: 'code', login, sentAt: Date.now() }));
          }}
        />
      )}

      {stage.at === 'code' && (
        <EmailCode
          sentence={t('auth.code.sent')}
          sentAt={stage.sentAt}
          pending={enter.isPending || taking}
          resending={code.isPending}
          canResend={meta.mail}
          failures={failures}
          fieldError={isWrongProof(refused) ? t('auth.code.wrong') : undefined}
          refusal={<Refusal error={isWrongProof(refused) ? null : refused} meta={meta} way="email_code" check={check} />}
          sendError={code.error}
          check={check}
          onSubmit={(typed) => attempt({ login: stage.login }, { email_code: typed })}
          onResend={() => {
            setRefused(null);
            sendCode({ login: stage.login }, () => setStage((current) => current.at === 'code' && current.login === stage.login
              ? { ...current, sentAt: Date.now() } : current));
          }}
        >
          <button type="button" className={linkButtonClasses} onClick={restart}>
            {t('auth.code.usePassword')}
          </button>
        </EmailCode>
      )}

      {stage.at === 'second' && (
        <SecondStep
          stage={stage}
          meta={meta}
          pending={enter.isPending || taking}
          asking={code.isPending}
          refused={refused}
          codeError={code.error}
          failures={failures}
          check={check}
          onSubmit={(value) => attempt(stage.proofs, { [stage.using]: value })}
          onUse={(using) => {
            setRefused(null);
            if (using === 'email_code' && stage.proofs.password !== undefined) {
              setStage({ ...stage, using });
              sendCode({ login: stage.proofs.login, password: stage.proofs.password }, () => setStage((current) => current.at === 'second' && current.proofs === stage.proofs && current.using === 'email_code'
                ? { ...current, sentAt: Date.now() } : current));
            } else {
              code.reset();
              setStage({ ...stage, using });
            }
          }}
        />
      )}
    </AuthCard>
  );
}

/** Whether the refusal says that the proof just given was wrong, which is said at its field. */
function isWrongProof(error: unknown): boolean {
  return error instanceof ApiError && (error.is('auth.invalid_credentials') || error.is('auth.second_step_invalid'));
}

// ---------------------------------------------------------------- the first step

interface FirstStepProps {
  meta: Meta;
  onward: string | null;
  callbackError: string | null;
  adminForm: boolean;
  onAdminForm: () => void;
  pending: boolean;
  asking: boolean;
  refused: unknown;
  codeError: unknown;
  /** The human check of this screen's tries. */
  check: HumanCheck;
  /** Signs in. `onRefused` is called when the attempt was refused, to empty the password for a new one. */
  onSubmit: (login: string, password: string, onRefused: () => void) => void;
  onMailCode: (login: string) => void;
}

function FirstStep({
  meta,
  onward,
  callbackError,
  adminForm,
  onAdminForm,
  pending,
  asking,
  refused,
  codeError,
  check,
  onSubmit,
  onMailCode,
}: FirstStepProps) {
  const { t } = useTranslation();
  // What the document's card holds when this screen is first drawn is what is typed in it.
  const [start] = useState(peekStaticCard);
  const form = useForm(
    { login: start?.login ?? '', password: start?.password ?? '' },
    {
      login: (value) => (value.trim() === '' ? t('auth.rules.loginMissing') : null),
      password: (value) => (value === '' ? t('auth.rules.passwordMissing') : null),
    },
  );
  const [nameAsked, setNameAsked] = useState(false);
  const wrong = isWrongProof(refused);

  const providers = meta.identity_providers;
  const showForm = meta.local_login || adminForm;
  const login = form.field('login');
  const password = form.field('password');
  const submit = form.submit((values) => {
    if (pending || asking) return;
    // A password that was refused is typed again; the name stays.
    onSubmit(values.login.trim(), values.password, () => {
      form.set('password', '');
      form.focus('password');
    });
  });
  const loginError = login.error ?? (nameAsked && form.values.login.trim() === '' ? t('auth.rules.loginFirst') : undefined);
  // A password that was refused was emptied to be typed again: that it was wrong is what there is to say.
  const passwordError = wrong && password.value === '' ? t('auth.login.wrong') : (password.error ?? (wrong ? t('auth.login.wrong') : undefined));
  const waiting = asking || check.waiting('sign_in');
  const offReason = asking ? t('auth.code.sending') : pending ? t('ui.unavailable.signingIn') : check.waiting('sign_in') ? t('auth.humanCheck.waiting') : undefined;

  const below = (
    <>
      {providers.length > 0 && showForm && (
        <div className="flex items-center gap-3 text-sm text-text-subtle" role="separator">
          <span className="h-px flex-1 bg-border" />
          {t('auth.login.or')}
          <span className="h-px flex-1 bg-border" />
        </div>
      )}

      <IdentityProviders providers={providers} redirect={onward} />

      {showForm && meta.mail && meta.email_code_login && (
        <>
        {codeError !== null && <ErrorAlert error={codeError} />}
        <Tooltip content={asking ? t('auth.code.sending') : pending ? t('ui.unavailable.signingIn') : check.waiting('email_code') ? t('auth.humanCheck.waiting') : undefined}><span className="inline-flex self-start" tabIndex={asking || pending || check.waiting('email_code') ? 0 : undefined}><button
          type="button"
          className={`${linkButtonClasses} self-start text-sm`}
          disabled={asking || pending || check.waiting('email_code')}
          onClick={() => {
            const name = form.values.login.trim();
            if (name === '') {
              setNameAsked(true);
              form.focus('login');
              return;
            }
            onMailCode(name);
          }}
        >
          {asking ? t('auth.code.sending') : t('auth.login.mailCode')}
        </button></span></Tooltip>
        </>
      )}

      {!showForm && (
        <div className="flex flex-col items-start gap-2">
          {providers.length === 0 && <InlineAlert tone="info">{t('auth.login.noWay')}</InlineAlert>}
          <button type="button" className={`${linkButtonClasses} text-sm`} onClick={onAdminForm}>
            {t('auth.login.adminSignIn')}
          </button>
        </div>
      )}
    </>
  );

  return (
    <>
      <TakeOverCard form={form} />
      {showForm ? (
        <LoginFirstStep
          above={callbackError !== null ? <IdentityCallback code={callbackError} /> : undefined}
          before={!meta.local_login ? <InlineAlert tone="info">{t('auth.login.adminOnly')}</InlineAlert> : undefined}
          login={{ ...login, error: loginError }}
          password={{ ...password, error: passwordError }}
          forgot={<Link to="/recover" className={forgotLinkClasses}>{t('auth.links.forgot')}</Link>}
          between={<>
            <Refusal error={wrong ? null : refused} meta={meta} way="password" login={form.values.login.trim()} check={check} />
            <HumanCheckWidget check={check} act="sign_in" />
          </>}
          after={<HumanCheckNotice check={check} act="sign_in" />}
          below={below}
          pending={pending}
          off={waiting ? { reason: offReason ?? '' } : undefined}
          onSubmit={submit}
        />
      ) : (
        <div className="flex flex-col gap-4">
          {callbackError !== null && <IdentityCallback code={callbackError} />}
          {below}
        </div>
      )}
    </>
  );
}

/** Takes over the card the document carries: what was typed into its fields, where the caret stood, which field had the focus,
 * and a sign-in that was asked for before this screen was here. It is drawn in the same place, and the document's card goes in
 * the commit that draws this one. */
function TakeOverCard({ form }: { form: ReturnType<typeof useForm<{ login: string; password: string }>> }) {
  const taken = useRef(false);
  useLayoutEffect(() => {
    if (taken.current) return;
    taken.current = true;
    const card = adoptStaticCard();
    signInReady();
    if (card === null) return;
    // What was typed between the first draw and this commit.
    if (card.login !== form.values.login) form.set('login', card.login);
    if (card.password !== form.values.password) form.set('password', card.password);
    queueMicrotask(card.restore);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- once, when the card is first drawn
  }, []);
  return null;
}

function FirstFoot({ meta }: { meta: Meta }) {
  const { t } = useTranslation();
  return <LoginFoot mode={meta.registration_mode} register={<Link to="/register" className={linkClasses}>{t('auth.links.register')}</Link>} />;
}

// ---------------------------------------------------------------- the second step

interface SecondStepProps {
  stage: Extract<Stage, { at: 'second' }>;
  meta: Meta;
  pending: boolean;
  asking: boolean;
  refused: unknown;
  codeError: unknown;
  failures: number;
  check: HumanCheck;
  onSubmit: (value: string) => void;
  onUse: (method: SignInProof) => void;
}

function SecondStep({ stage, meta, pending, asking, refused, codeError, failures, check, onSubmit, onUse }: SecondStepProps) {
  const { t } = useTranslation();
  const wrong = isWrongProof(refused);
  const refusal = <Refusal error={wrong ? null : refused} meta={meta} way={stage.using} check={check} />;
  const others = stage.methods.filter((method) => method !== stage.using && (method !== 'email_code' || meta.mail));
  const account = <p className="text-sm wrap-anywhere text-text-muted">{t('auth.second.account', { account: stage.proofs.login })}</p>;

  const switches = others.map((method) => (
    <Tooltip key={method} content={asking ? t('auth.code.sending') : pending ? t('ui.unavailable.signingIn') : method === 'email_code' && check.waiting('email_code') ? t('auth.humanCheck.waiting') : undefined}><span className="inline-flex" tabIndex={asking || pending ? 0 : undefined}><button type="button" className={linkButtonClasses} disabled={asking || pending || (method === 'email_code' && check.waiting('email_code'))} onClick={() => onUse(method)}>
      {t(`auth.second.use.${method}`)}
    </button></span></Tooltip>
  ));

  if (stage.using === 'email_code') {
    return (
      <>{account}<EmailCode
        sentence={stage.sentAt === null ? null : t('auth.second.codeSent')}
        sentAt={stage.sentAt}
        pending={pending}
        resending={asking}
        canResend={meta.mail}
        failures={failures}
        fieldError={wrong ? t('auth.code.wrong') : undefined}
        refusal={refusal}
        sendError={codeError}
        check={check}
        onSubmit={onSubmit}
        onResend={() => onUse('email_code')}
      >
        {switches}
      </EmailCode></>
    );
  }

  return (
    <>{account}<SecretStep
      key={stage.using}
      kind={stage.using}
      pending={pending}
      wrong={wrong}
      failures={failures}
      refusal={refusal}
      check={check}
      onSubmit={onSubmit}
    >
      {switches}
    </SecretStep></>
  );
}

interface SecretStepProps {
  kind: 'totp' | 'password' | 'recovery_code';
  pending: boolean;
  wrong: boolean;
  /** How many attempts were refused so far; each one selects what was typed, to be typed again. */
  failures: number;
  refusal: ReactNode;
  check: HumanCheck;
  onSubmit: (value: string) => void;
  children?: ReactNode;
}

/** The second step that is typed from something the person has or knows: the authenticator's code, or the password. */
function SecretStep({ kind, pending, wrong, failures, refusal, check, onSubmit, children }: SecretStepProps) {
  const { t } = useTranslation();
  const [value, setValue] = useState('');
  const [missing, setMissing] = useState(false);
  const field = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (failures > 0) field.current?.select();
  }, [failures]);

  const submit = (event: SyntheticEvent) => {
    event.preventDefault();
    if (pending) return;
    const typed = kind === 'totp' ? value.replace(/\s+/g, '') : kind === 'recovery_code' ? value.trim() : value;
    if (typed === '') {
      setMissing(true);
      field.current?.focus();
      return;
    }
    onSubmit(typed);
  };

  const empty = kind === 'password' ? value === '' : value.trim() === '';
  const error = missing && empty ? t(`auth.second.missing.${kind}`) : wrong ? t(`auth.second.wrong.${kind}`) : undefined;
  const change = (text: string) => {
    setValue(text);
    setMissing(false);
  };
  const instructions = kind === 'recovery_code' ? t('auth.second.lead.recovery_code') : null;

  return (
    <form noValidate className="flex flex-col gap-4" onSubmit={submit}>
      {instructions !== null && <p className="text-base text-text-muted">{instructions}</p>}
      {kind !== 'password' ? (
        <Input
          ref={field}
          label={kind === 'totp' ? t('auth.second.totpLabel') : t('auth.second.recoveryLabel')}
          mono
          autoFocus
          inputMode={kind === 'totp' ? 'numeric' : 'text'}
          autoComplete="one-time-code"
          value={value}
          error={error}
          onChange={(event) => change(event.target.value)}
        />
      ) : (
        <PasswordInput
          ref={field}
          label={t('auth.fields.password')}
          autoFocus
          autoComplete="current-password"
          value={value}
          error={error}
          onChange={(event) => change(event.target.value)}
        />
      )}
      {refusal}
      <HumanCheckWidget check={check} act="sign_in" />
      <Button type="submit" variant="primary" block pending={pending} disabled={check.waiting('sign_in')} reason={check.waiting('sign_in') ? t('auth.humanCheck.waiting') : undefined}>
        {t('auth.login.submit')}
      </Button>
      <HumanCheckNotice check={check} act="sign_in" />
      {children !== undefined && <div className="flex flex-col items-start gap-2 text-sm">{children}</div>}
    </form>
  );
}

// ---------------------------------------------------------------- refusals

interface RefusalProps {
  error: unknown;
  meta: Meta;
  /** The proof that was being given. */
  way: SignInProof;
  /** The name as typed, for what a refusal offers to do about it. */
  login?: string;
  /** The human check, which the confirmation link asked for again needs. */
  check: HumanCheck;
}

/** What a sign-in was refused with, where that is more than "wrong": which proof is closed and until when, and what else works. */
function Refusal({ error, meta, way, login, check }: RefusalProps) {
  const { t } = useTranslation();
  const locale = useAppearance((state) => state.locale);
  const timeZone = useAppearance((state) => state.timeZone);
  const again = useMutation({ mutationFn: async (name: string) => {
    const token = await check.take('resend');
    try {
      await (token === null ? resendConfirmation(name) : resendConfirmation(name, token));
    } finally {
      check.spend(false);
    }
  } });

  if (error === null || error === undefined) return null;
  if (!(error instanceof ApiError)) return <ErrorAlert error={error} />;

  if (error.is('auth.locked')) {
    const closed = error.extra('auth.locked')?.way ?? way;
    const message =
      error.retryAt === null
        ? t('auth.locked.noTime')
        : closed === 'password' && !meta.mail
          ? t('auth.locked.passwordNoMail', { time: formatTimeOfDay(error.retryAt, { locale, timeZone }) })
          : t(`auth.locked.${closed}`, { time: formatTimeOfDay(error.retryAt, { locale, timeZone }) });
    return (
      <ErrorAlert
        error={error}
        message={message}
        action={
          closed === 'password' && meta.mail ? (
            <Link to="/recover" className={linkClasses}>
              {t('auth.links.reset')}
            </Link>
          ) : undefined
        }
      />
    );
  }

  if (error.is('auth.email_unverified') && login !== undefined && login !== '') {
    return (
      <ErrorAlert
        error={error}
        message={!meta.mail ? t('auth.verify.noMail') : again.isSuccess ? t('auth.verify.resent') : undefined}
        action={
          !meta.mail || again.isSuccess ? undefined : (
            <Tooltip content={again.isPending ? t('ui.unavailable.sendingEmail') : undefined}><span className="inline-flex" tabIndex={again.isPending ? 0 : undefined}><button
              type="button"
              className={linkButtonClasses}
              disabled={again.isPending || check.waiting('resend')}
              onClick={() => again.mutate(login)}
            >
              {t('auth.verify.resend')}
            </button></span></Tooltip>
          )
        }
      />
    );
  }

  return <ErrorAlert error={error} />;
}

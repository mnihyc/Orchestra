/** The sign-in screen takes over the card the document carries: what was typed, where the caret stood, which field had the focus,
 * and a Sign in pressed before the screen was there; and the picture of the frame is never drawn on a screen outside it. */
import type * as routerApi from '@tanstack/react-router';
import type { AnchorHTMLAttributes } from 'react';
import { act, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type * as authApi from '@/api/auth';
import { Login } from '@/features/auth/Login';
import { setLocale } from '@/i18n';
import { FirstShell } from '@/shell/FirstShell';
import { adoptStaticCard, peekStaticCard, releaseStaticCard } from '@/shell/staticCard';

import { me, meta } from '../doubles/fixtures';
import { show } from './support';

const calls = vi.hoisted(() => ({
  signIn: vi.fn<typeof authApi.signIn>(),
  signInReady: vi.fn<() => void>(),
}));

vi.mock('@/api/auth', async (original) => ({
  ...(await original<typeof authApi>()),
  metaQuery: { queryKey: ['takeover-meta'], queryFn: () => Promise.resolve(meta({ identity_providers: [], email_code_login: false })) },
  signIn: calls.signIn,
}));
vi.mock('@/api/htmlReads', () => ({ pageHtmlReads: () => ({ plain: false }), signInReady: calls.signInReady }));
vi.mock('@tanstack/react-router', async (original) => ({
  ...(await original<typeof routerApi>()),
  useRouter: () => ({ navigate: vi.fn(() => Promise.resolve()), history: { replace: vi.fn() } }),
  Link: ({ to, children, className }: Pick<AnchorHTMLAttributes<HTMLAnchorElement>, 'children' | 'className'> & { to: string }) => <a href={to} className={className}>{children}</a>,
}));

/** The document's card, as `startup.inline.js` leaves it: two fields in a form that is held over the page. */
function documentCard(): { login: HTMLInputElement; password: HTMLInputElement; card: HTMLElement } {
  const card = document.createElement('div');
  card.setAttribute('data-orch-static-card', '');
  card.innerHTML = '<form method="post"><input autocomplete="username"><input autocomplete="current-password" type="password"><button type="submit">Sign in</button></form>';
  document.body.append(card);
  return { card, login: card.querySelector<HTMLInputElement>('input[autocomplete=username]')!, password: card.querySelector<HTMLInputElement>('input[autocomplete=current-password]')! };
}

beforeEach(async () => {
  vi.clearAllMocks();
  await setLocale('en');
  calls.signIn.mockResolvedValue({ access_token: 'access-from-the-takeover-test', access_expires_at: '2026-10-15T12:00:00.000Z', user: me(1, 'ada', 'Ada') });
});
afterEach(() => { releaseStaticCard(); });

it('reads what the document\'s card holds without taking it', () => {
  const { login, password } = documentCard();
  login.value = 'ada'; password.value = 'secret';
  expect(peekStaticCard()).toEqual({ login: 'ada', password: 'secret' });
  expect(document.querySelector('[data-orch-static-card]')).not.toBeNull();
  releaseStaticCard();
  expect(peekStaticCard()).toBeNull();
});

it('takes the values, the focus, the caret and a waiting submit, and removes the document\'s card in the commit that draws its own', async () => {
  const { login, password, card } = documentCard();
  login.value = 'ada'; password.value = 'correct horse'; card.setAttribute('data-orch-submit', '');
  password.focus(); password.setSelectionRange(3, 7);
  show(<Login onward={null} callbackError={null} />);
  const username = await screen.findByLabelText('Username or email address');
  // The same commit: the document's card is gone and the screen's own fields hold what was typed.
  expect(document.querySelector('[data-orch-static-card]')).toBeNull();
  expect(username).toHaveValue('ada');
  const secret = screen.getByLabelText<HTMLInputElement>('Password', { exact: true });
  expect(secret).toHaveValue('correct horse');
  await waitFor(() => expect(secret).toHaveFocus());
  expect([secret.selectionStart, secret.selectionEnd]).toEqual([3, 7]);
  // Sign in pressed before the screen was here is sent now, with the values, once.
  await waitFor(() => expect(calls.signIn).toHaveBeenCalledExactlyOnceWith({ login: 'ada', password: 'correct horse' }));
  expect(calls.signInReady).toHaveBeenCalled();
});

it('keeps the name field focused and sends nothing when the document\'s card was only typed in', async () => {
  const { login } = documentCard();
  login.value = 'grace'; login.focus(); login.setSelectionRange(1, 1);
  show(<Login onward={null} callbackError={null} />);
  const username = await screen.findByLabelText<HTMLInputElement>('Username or email address');
  await waitFor(() => expect(username).toHaveFocus());
  expect(username).toHaveValue('grace');
  expect([username.selectionStart, username.selectionEnd]).toEqual([1, 1]);
  expect(calls.signIn).not.toHaveBeenCalled();
});

it('has nothing to take where the document carries no card', async () => {
  expect(adoptStaticCard()).toBeNull();
  show(<Login onward={null} callbackError={null} />);
  expect(await screen.findByLabelText('Username or email address')).toHaveValue('');
  expect(calls.signIn).not.toHaveBeenCalled();
});

it('draws no picture of the workbench\'s frame on a screen outside it, and the frame\'s picture on one inside it', async () => {
  const load = vi.fn(() => new Promise<unknown>(() => undefined));
  const plain = render(<FirstShell locale="en" load={load} plain />);
  await act(async () => { await new Promise((done) => setTimeout(done, 0)); });
  expect(plain.container.querySelector('[data-kept-shell]')).toBeNull();
  plain.unmount();
  const framed = render(<FirstShell locale="en" load={load} />);
  expect(framed.container.querySelector('[data-kept-shell]')).not.toBeNull();
});

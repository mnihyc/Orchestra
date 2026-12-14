/** The sign-in card that the document carries (`build/login-card.ts`, drawn by the start-up script before any file arrives), and
 * the one step in which the sign-in screen takes it over.
 *
 * The document's card stands over the page, in the place the screen's own card is drawn. Whatever was done to it before the
 * screen was here is read in one synchronous step as the screen draws its card, and the document's card goes in that same
 * commit: what was typed, which field has the focus and where its caret stands, and whether Sign in was pressed.
 */
const CARD = '[data-orch-static-card]';

export interface DocumentCard {
  login: string;
  password: string;
}

/** What the document's card holds now, without taking it over. */
export function peekStaticCard(): DocumentCard | null {
  const card = document.querySelector(CARD);
  if (card === null) return null;
  return { login: field(card, 'username')?.value ?? '', password: field(card, 'current-password')?.value ?? '' };
}

export interface TakenCard extends DocumentCard {
  /** Puts the focus and the caret where they were, and sends a sign-in that was asked for: after the screen's card has its values. */
  restore: () => void;
}

/** Takes the document's card over and removes it. `null` when the document carries none. */
export function adoptStaticCard(): TakenCard | null {
  const card = document.querySelector(CARD);
  if (card === null) return null;
  const login = field(card, 'username'), password = field(card, 'current-password');
  const focused = document.activeElement === password ? 'current-password' : document.activeElement === login ? 'username' : null;
  const target = focused === null ? null : focused === 'username' ? login : password;
  const selection = target === null ? null
    : { start: target.selectionStart, end: target.selectionEnd, direction: target.selectionDirection ?? 'none' } as const;
  const submitting = card.hasAttribute('data-orch-submit');
  const taken = { login: login?.value ?? '', password: password?.value ?? '' };
  card.remove();
  return {
    ...taken,
    restore: () => {
      const fields = document.querySelectorAll<HTMLInputElement>('input[autocomplete="username"], input[autocomplete="current-password"]');
      const now = [...fields].find((input) => input.autocomplete === focused);
      if (now !== undefined && focused !== null) {
        now.focus({ preventScroll: true });
        const { start, end } = selection ?? { start: null, end: null };
        if (selection !== null && start !== null && end !== null) {
          try { now.setSelectionRange(start, end, selection.direction); } catch { /* A field of another type has no caret. */ }
        }
      }
      if (submitting) fields[0]?.form?.requestSubmit();
    },
  };
}

/** Removes the document's card, when the screen that follows is not the sign-in card. */
export function releaseStaticCard(): void {
  document.querySelector(CARD)?.remove();
}

function field(card: Element, autocomplete: string): HTMLInputElement | null {
  return card.querySelector<HTMLInputElement>(`input[autocomplete="${autocomplete}"]`);
}

/** What the notice says when an Undo could not be done. */
import type { TFunction } from 'i18next';
import { ApiError } from '@/api/client';
import type { ErrorText } from '@/ui/errorText';
import type { ToastOptions } from '@/ui/Toast';

/**
 * Only an Undo that the places it would change have outgrown (a newer revision, a review that ran out) says so. Any other
 * refusal says what refused it, in the words of the error, with the Undo again where `again` is given: the thread was
 * busy for a moment, and the act is still the person's to take back.
 */
export function undoFailure(error: unknown, t: TFunction, describe: (error: unknown) => ErrorText, again?: { label: string; run: () => void }): ToastOptions {
  if (error instanceof ApiError && (error.is('conflict.stale_revision') || error.is('preflight.expired'))) return { tone: 'danger', title: t('placeReview.undoChanged') };
  return { tone: 'danger', title: t('placeReview.undoRefused'), description: describe(error).message, ...(again === undefined ? {} : { action: again }) };
}

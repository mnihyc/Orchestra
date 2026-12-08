/** Why the recorded files of a directory that is too big to index cannot be recorded either: the machine walks them itself, and
 * says `recorded_over:<limit>` (more entries than a walk may count) or `recorded_slow:<seconds>` (a walk took longer than it may). */
import type { TFunction } from 'i18next';

const OVER = /^recorded_over:(\d+)$/u;
const SLOW = /^recorded_slow:(\d+)$/u;

export function isRecordedLimit(reason: unknown): reason is string {
  return typeof reason === 'string' && (OVER.test(reason) || SLOW.test(reason));
}

/** The reason in the reader's words, with its number; null where `reason` is not one of the two. */
export function recordedLimitWords(t: TFunction, reason: string | null | undefined): string | null {
  if (typeof reason !== 'string') return null;
  const over = OVER.exec(reason);
  if (over !== null) return t('largeTree.reasons.recordedOver', { count: Number(over[1]) });
  const slow = SLOW.exec(reason);
  return slow === null ? null : t('largeTree.reasons.recordedSlow', { count: Number(slow[1]) });
}

/** The setting a person changes to move the limit the reason names. */
export function recordedLimitSetting(reason: string): 'workspace.index_entries' | 'workspace.index_scan_secs' {
  return OVER.test(reason) ? 'workspace.index_entries' : 'workspace.index_scan_secs';
}

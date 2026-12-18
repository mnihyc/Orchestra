/** A feature arrives with its own words; a failed transfer can be tried again by its local boundary. */
import i18next from 'i18next';
import { moduleParts, readWords } from 'virtual:orch-vocabulary';

let releaseReady: () => void = () => undefined;
let ready = new Promise<void>((resolve) => { releaseReady = resolve; });
let started = false, epoch = 0;
const held = new Map<string, Promise<void>>();
const full = new Map<string, unknown>();

export function beginWords(): void {
  if (started) ready = new Promise<void>((resolve) => { releaseReady = resolve; });
  started = true; epoch += 1; held.clear(); full.clear();
}
export function wordsReady(): void { releaseReady(); }
export function fullWordsAdded(locale: string): void { full.set(locale, i18next.getResourceBundle(locale, 'translation')); }
export function hasFullWords(locale: string): boolean { return full.has(locale) && full.get(locale) === i18next.getResourceBundle(locale, 'translation'); }

export async function prepareWords(part: string, language?: string): Promise<void> {
  await ready;
  const locale = (language ?? i18next.language) === 'zh-CN' ? 'zh-CN' : 'en';
  if (hasFullWords(locale)) return;
  const key = `${locale}/${part}`;
  let waiting = held.get(key);
  if (waiting === undefined) {
    const version = epoch;
    waiting = readWords(locale, part).then((words) => {
      if (version !== epoch) return;
      // The first part of a language is the whole bundle (nothing to merge into), and a part read from its file is the store's own: i18next
      // would otherwise copy it through JSON before it stores it. A part imported as a module (the development server) is shared, so it is copied.
      const first = !i18next.hasResourceBundle(locale, 'translation');
      i18next.addResourceBundle(locale, 'translation', words, !first, true, { skipCopy: import.meta.env.PROD });
    })
      .catch((error: unknown) => { held.delete(key); throw error; });
    held.set(key, waiting);
  }
  await waiting;
}

export async function prepareModuleWords(module: string): Promise<void> {
  const part = moduleParts[module];
  if (part !== undefined) await prepareWords(part);
}

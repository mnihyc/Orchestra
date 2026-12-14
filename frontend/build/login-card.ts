/** The sign-in document's own card: its markup (made from the screen's picture, `build/login-card.json`) and the styles it needs.
 *
 * The page's stylesheet is a file, which a document waits for before it draws anything. The card needs a small part of it: the
 * rules whose classes the card's markup names, the page's tokens and its base. That part is cut out of the built stylesheet here
 * and goes into the document, so that the card is drawn with the document; the stylesheet itself is added by the start-up
 * script, which does not hold the first draw back.
 */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

export interface CssBlock { head: string; body: string | null }

/** The top-level blocks of a stylesheet, as written: `a{...}` is a head and a body, `@layer a,b;` a head alone. */
export function cssBlocks(css: string): CssBlock[] {
  const blocks: CssBlock[] = [];
  let depth = 0, start = 0, head = 0, quote = '';
  for (let at = 0; at < css.length; at += 1) {
    const char = css[at];
    if (quote !== '') { if (char === '\\') at += 1; else if (char === quote) quote = ''; continue; }
    if (char === '\\') { at += 1; continue; }
    if (char === '"' || char === "'") { quote = char; continue; }
    if (char === '/' && css[at + 1] === '*') { const end = css.indexOf('*/', at + 2); at = end < 0 ? css.length : end + 1; if (depth === 0 && head === start) { head = at + 1; start = at + 1; } continue; }
    if (char === '{') { if (depth === 0) head = at; depth += 1; }
    else if (char === '}') {
      depth -= 1;
      if (depth === 0) { blocks.push({ head: css.slice(start, head).trim(), body: css.slice(head + 1, at) }); start = at + 1; }
    } else if (char === ';' && depth === 0) { blocks.push({ head: css.slice(start, at).trim(), body: null }); start = at + 1; }
  }
  return blocks;
}

const serialize = (block: CssBlock): string => block.body === null ? `${block.head};` : `${block.head}{${block.body}}`;

/** The classes a selector names, as they are written in the markup (the escapes of the stylesheet taken off). */
export function selectorClasses(selector: string): string[] {
  const names: string[] = [];
  for (const match of selector.matchAll(/\.((?:\\[0-9a-fA-F]{1,6} ?|\\.|[\w-])+)/g)) {
    names.push((match[1] ?? '').replace(/\\([0-9a-fA-F]{1,6}) ?/g, (_, code: string) => String.fromCodePoint(Number.parseInt(code, 16))).replace(/\\(.)/g, '$1'));
  }
  return names;
}

/** Whether a selector list names only classes that are `used`. A list is kept whole or not at all. */
function selectorUsed(selector: string, used: ReadonlySet<string>): boolean {
  return selectorClasses(selector).every((name) => used.has(name));
}

/** Keeps of `css` what a document that uses only the classes `used` needs: every rule that names no class or only used ones, the
 * registered properties and animations that those rules name, and none of the font faces (the stylesheet brings them). */
export function cutStyles(css: string, used: ReadonlySet<string>): string {
  const defined: CssBlock[] = [];
  const keep = (blocks: readonly CssBlock[]): string => blocks.flatMap((block): string[] => {
    if (block.body === null) return [serialize(block)];
    if (/^@(?:property|keyframes)\b/.test(block.head)) { defined.push(block); return []; }
    if (/^@font-face\b/.test(block.head)) return [];
    if (/^@layer\s+properties\b/.test(block.head)) return [serialize(block)];
    if (/^@(?:layer|media|supports|container)\b/.test(block.head)) {
      const inner = keep(cssBlocks(block.body));
      return inner === '' ? [] : [`${block.head}{${inner}}`];
    }
    return selectorUsed(block.head, used) ? [serialize(block)] : [];
  }).join('');
  const rules = keep(cssBlocks(css));
  const named = (block: CssBlock): boolean => {
    const name = /^@(?:property|keyframes)\s+([^\s{]+)/.exec(block.head)?.[1];
    return name !== undefined && new RegExp(`${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?![\\w-])`).test(rules);
  };
  return rules + defined.filter(named).map(serialize).join('');
}

/** The classes the markup names. */
export function markupClasses(markup: string): Set<string> {
  const classes = new Set<string>();
  for (const match of markup.matchAll(/\bclass="([^"]*)"/g)) for (const name of (match[1] ?? '').split(/\s+/)) if (name !== '') classes.add(name);
  return classes;
}

export interface DocumentCards {
  title: string;
  card: string;
  foot: Record<'open' | 'invite' | 'closed', string>;
  band: Record<'info' | 'warning' | 'address', string>;
  check: Record<'box' | 'unseen', string>;
}

/** The markup of the card of each language, as `npm run generate:login-card` wrote it. */
export function readDocumentCards(root: string): Record<string, DocumentCards> {
  return JSON.parse(readFileSync(resolve(root, 'build/login-card.json'), 'utf8')) as Record<string, DocumentCards>;
}

/** What the sign-in document gets besides the starter: the styles, and the card of each language as inert templates. The
 * start-up script chooses the language and fills in what the installation says (`startup.inline.js`, `paintCard`). */
export function loginCardParts(cards: Record<string, DocumentCards>, stylesheets: readonly string[]): { head: string; body: string } {
  const markup = Object.values(cards).flatMap((card) => [card.card, ...Object.values(card.foot), ...Object.values(card.band), ...Object.values(card.check)]).join('');
  // The wrapper that holds the card over the page names its own classes.
  const used = markupClasses(markup + '<div class="bg-bg-inset">');
  const style = cutStyles(stylesheets.join('\n'), used);
  const holder = '[data-orch-static-card]{position:fixed;inset:0;z-index:50;overflow:auto}'
    + '[data-orch-static-card] button[aria-busy=true]{cursor:progress;opacity:.7}';
  const templates = Object.entries(cards).map(([locale, card]) => [
    `<template data-orch-card="${locale}" data-title="${card.title.replace(/"/g, '&quot;')}">${card.card}</template>`,
    ...Object.entries(card.foot).map(([mode, foot]) => `<template data-orch-foot="${locale}:${mode}">${foot}</template>`),
    ...Object.entries(card.band).map(([kind, band]) => `<template data-orch-band="${locale}:${kind}">${band}</template>`),
    ...Object.entries(card.check).map(([kind, check]) => `<template data-orch-check="${locale}:${kind}">${check}</template>`),
  ].join('')).join('');
  return { head: `<style data-orch-card-style>${style}${holder}</style>`, body: templates };
}

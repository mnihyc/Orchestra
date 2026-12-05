/** Builds each first-use vocabulary from the same local import graph as its code. */
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { isAbsolute, join, relative } from 'node:path';
import ts from 'typescript';
import type { Plugin } from 'vite';
import { entryGraph, isRouteFile, resolveImport, routeSplitter, staticSpecifiers } from './module-graph';

type Words = Record<string, unknown>;
type Locale = 'en' | 'zh-CN';
interface Part { keys: Set<string>; words: Record<Locale, Words> }
export interface VocabularyPlan { parts: Map<string, Part>; moduleParts: Map<string, string> }
const MANIFEST = 'virtual:orch-vocabulary';
const PIECE = 'virtual:orch-words/';
/** A part's name: the first 16 hex digits of its words' SHA-256 (64 bits, unique among a few hundred parts), short because
 * the document names each screen's part in its first-screen plan and every byte of it comes before anything else. */
const hash = (value: string): string => createHash('sha256').update(value).digest('hex').slice(0, 16);
const object = (value: unknown): value is Words => typeof value === 'object' && value !== null && !Array.isArray(value);

function leaves(words: Words, prefix = '', result = new Map<string, unknown>()): Map<string, unknown> {
  for (const [name, value] of Object.entries(words)) {
    const key = prefix + name;
    if (object(value)) leaves(value, `${key}.`, result); else result.set(key, value);
  }
  return result;
}

function subset(all: ReadonlyMap<string, unknown>, keys: ReadonlySet<string>): Words {
  const result: Words = {};
  for (const key of [...keys].sort()) {
    const path = key.split('.');
    const leaf = path.pop();
    if (leaf === undefined) continue;
    let at = result;
    for (const name of path) { const next = at[name]; if (!object(next)) at[name] = {}; at = at[name] as Words; }
    at[leaf] = all.get(key);
  }
  return result;
}

function imports(file: string, code: string): { start: number; end: number; specifier: string }[] {
  const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true, file.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const found: { start: number; end: number; specifier: string }[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
      const arg = node.arguments[0];
      if (arg !== undefined && ts.isStringLiteral(arg)) found.push({ start: node.getStart(source), end: node.end, specifier: arg.text });
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
}

export async function vocabularyPlan(root: string): Promise<VocabularyPlan> {
  const src = join(root, 'src');
  const all: Record<Locale, Map<string, unknown>> = {
    en: leaves(JSON.parse(readFileSync(join(src, 'i18n/en.json'), 'utf8')) as Words),
    'zh-CN': leaves(JSON.parse(readFileSync(join(src, 'i18n/zh-CN.json'), 'utf8')) as Words),
  };
  const prefixes = new Map<string, Set<string>>();
  const plurals = new Map<string, Set<string>>();
  for (const key of all.en.keys()) {
    const path = key.split('.');
    path.pop();
    while (path.length > 0) {
      const prefix = path.join('.') + '.';
      const group = prefixes.get(prefix) ?? new Set<string>(); group.add(key); prefixes.set(prefix, group); path.pop();
    }
    const base = key.replace(/_(?:ordinal_)?(?:zero|one|two|few|many|other)$/, '');
    if (base !== key) { const group = plurals.get(base) ?? new Set<string>(); group.add(key); plurals.set(base, group); }
  }
  const files = readdirSync(src, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile() && /\.tsx?$/.test(entry.name) && !entry.name.endsWith('.d.ts'))
    .map((entry) => join(entry.parentPath, entry.name));
  const codes = new Map(files.map((file) => [file, readFileSync(file, 'utf8')]));
  const keys = new Map<string, Set<string>>();
  const deps = new Map<string, string[]>();
  // A route file reached from another module is what the build keeps of it there: its address's own part, while its screen
  // is a chunk loaded when that route is shown, with that route's own words. Followed whole, every link to a screen (the
  // frame names them all) carried every screen's words.
  const routeKeys = new Map<string, Set<string>>();
  const routeDeps = new Map<string, string[]>();
  const splitRoute = await routeSplitter(root);
  const targets = new Set<string>();
  const local = (from: string, specifier: string) => {
    const path = specifier.split('?')[0] ?? specifier;
    if (path.startsWith('/src/')) return { file: join(root, path.slice(1)) };
    if (isAbsolute(path) && path.startsWith(src + '/')) return { file: path };
    return resolveImport(src, from, path);
  };
  const literalKeys = (file: string, code: string) => {
    const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true, file.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
    const used = new Set<string>();
    const include = (text: string, dynamic = false) => {
      if (all.en.has(text)) used.add(text);
      for (const key of plurals.get(text) ?? []) used.add(key);
      if (dynamic || text.includes('.')) for (const key of prefixes.get(text.endsWith('.') ? text : `${text}.`) ?? []) used.add(key);
      // A built key whose fixed head ends inside a name (`page.audience_${value}`) takes every sibling that begins with it.
      if (dynamic && !text.endsWith('.')) {
        const parent = text.slice(0, text.lastIndexOf('.') + 1);
        for (const key of prefixes.get(parent) ?? []) if (key.startsWith(text)) used.add(key);
      }
    };
    const visit = (node: ts.Node): void => {
      if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) include(node.text);
      else if (ts.isTemplateExpression(node) && node.head.text.includes('.')) include(node.head.text, true);
      // The same key built by joining: `'page.audience_' + value`.
      if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.PlusToken && ts.isStringLiteral(node.left) && node.left.text.includes('.')) include(node.left.text, true);
      ts.forEachChild(node, visit);
    };
    visit(source);
    // A table of keys kept as data (the names a failure goes by, each with its sentence's key) is looked up by value
    // at run time: every key it holds belongs to the words of the code that reads the table.
    for (const specifier of staticSpecifiers(file, code)) {
      if (!specifier.endsWith('.json')) continue;
      const table = resolveImport(src, file, specifier);
      if (table === null || !('file' in table) || /[\\/]i18n[\\/](?:en|zh-CN)\.json$/.test(table.file)) continue;
      const hold = (value: unknown): void => {
        if (typeof value === 'string') include(value);
        else if (Array.isArray(value)) value.forEach(hold);
        else if (object(value)) Object.values(value).forEach(hold);
      };
      hold(JSON.parse(readFileSync(table.file, 'utf8')));
    }
    return used;
  };
  const staticDeps = (file: string, code: string) => staticSpecifiers(file, code).flatMap((specifier) => {
    const target = resolveImport(src, file, specifier); return target !== null && 'file' in target ? [target.file] : [];
  });
  for (const [file, code] of codes) {
    const route = isRouteFile(src, file, code);
    if (route) targets.add(file);
    keys.set(file, literalKeys(file, code));
    deps.set(file, staticDeps(file, code));
    if (route) {
      const kept = splitRoute(code, file);
      routeKeys.set(file, literalKeys(file, kept));
      routeDeps.set(file, staticDeps(file, kept));
    }
    for (const item of imports(file, code)) {
      const target = local(file, item.specifier);
      if (target !== null && 'file' in target && /\.tsx?$/.test(target.file)) targets.add(target.file);
    }
  }
  const initial = new Set<string>();
  const complete = (held: Set<string>) => {
    for (const key of held) for (const locale of ['en', 'zh-CN'] as const) {
      const value = all[locale].get(key);
      const texts = typeof value === 'string' ? [value] : Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];
      for (const text of texts) for (const match of text.matchAll(/\$t\(\s*([^,)\s]+)/g)) {
        const target = match[1];
        if (target === undefined) continue;
        if (all.en.has(target)) held.add(target);
        for (const member of prefixes.get(`${target}.`) ?? []) held.add(member);
        for (const member of plurals.get(target) ?? []) held.add(member);
      }
    }
  };
  for (const entry of ['src/application.tsx', 'src/shell/Shell.tsx']) {
    const graph = await entryGraph(entry, root);
    for (const name of graph.modules.keys()) for (const key of keys.get(join(src, name)) ?? []) initial.add(key);
  }
  const parts = new Map<string, Part>();
  const put = (held: Set<string>, name?: string) => {
    const words = { en: subset(all.en, held), 'zh-CN': subset(all['zh-CN'], held) };
    const id = name ?? hash(JSON.stringify(words));
    if (!parts.has(id)) parts.set(id, { keys: held, words });
    return id;
  };
  complete(initial); put(initial, 'initial');
  const moduleParts = new Map<string, string>();
  for (const target of targets) {
    const held = new Set<string>(), seen = new Set<string>(), queue = [target];
    for (let file = queue.pop(); file !== undefined; file = queue.pop()) {
      if (seen.has(file)) continue;
      seen.add(file);
      const own = file === target;
      for (const key of (own ? undefined : routeKeys.get(file)) ?? keys.get(file) ?? []) if (!initial.has(key)) held.add(key);
      queue.push(...((own ? undefined : routeDeps.get(file)) ?? deps.get(file) ?? []));
    }
    complete(held);
    for (const key of initial) held.delete(key);
    // The application initializes its own language after restoring the reader. Its import belongs
    // after the first shell paint and must not pull the catalogue runtime into the small entry.
    if (held.size === 0 || target === join(src, 'shell/pageFirstReads.ts') || target === join(src, 'application.tsx')) continue;
    const id = put(held);
    moduleParts.set(relative(src, target).replaceAll('\\', '/'), id);
  }
  return { parts, moduleParts };
}

export function vocabularyPlugin() {
  let root: string, building = false, plan: Promise<VocabularyPlan>;
  let initialAsset = '', initialPart = '';
  let loginPart: string | undefined;
  let routeParts = new Map<string, string>();
  let moduleParts = new Map<string, string>();
  return {
    api: {
      loginWordParts: () => loginPart === undefined ? [initialPart] : [initialPart, loginPart],
      /** The words part of each route's screen beyond the first vocabulary, by its file below `src` (`routes/x/index.tsx`). */
      routeWordParts: (): ReadonlyMap<string, string> => routeParts,
      /** The words part of every module that is imported on demand, by its file below `src` (`shell/FrameServices.tsx`). */
      moduleWordParts: (): ReadonlyMap<string, string> => moduleParts,
    },
    name: 'first-use-vocabulary', enforce: 'post',
    configResolved(config) { root = config.root; building = config.command === 'build'; plan = vocabularyPlan(root); },
    async buildStart() {
      if (!building) return;
      const planned = await plan;
      const { parts } = planned;
      moduleParts = planned.moduleParts;
      loginPart = moduleParts.get('routes/login/index.tsx');
      routeParts = new Map([...moduleParts].filter(([name]) => name.startsWith('routes/')));
      for (const [part, value] of parts) for (const locale of ['en', 'zh-CN'] as const) {
        const source = JSON.stringify(value.words[locale]);
        const address = part === 'initial' ? hash(JSON.stringify(value.words)) : part;
        const file = this.emitFile({ type: 'asset', fileName: `assets/words/${locale}-${address}.json`, source });
        if (part === 'initial' && locale === 'en') { initialAsset = file; initialPart = address; }
      }
    },
    resolveId(id) { if (id === MANIFEST || id.startsWith(PIECE)) return `\0${id}`; },
    async load(id) {
      if (id === `\0${MANIFEST}`) {
        const value = await plan;
        // The workbench selects a route by name. Every other lazy import already knows its part.
        const routes = [...value.moduleParts].filter(([name]) => name.startsWith('routes/'));
        const manifest = `export const moduleParts=${JSON.stringify(Object.fromEntries(routes))};`;
        if (building) {
          return manifest + `const base=new URL(import.meta.ROLLUP_FILE_URL_${initialAsset},import.meta.url);
            export async function readWords(locale,part) {
              const name=locale+'-'+(part==='initial'?${JSON.stringify(initialPart)}:part)+'.json';
              const response=await fetch(new URL(name,base));
              if(!response.ok) throw new Error('Vocabulary unavailable');
              return response.json();
            }`;
        }
        const loaders: string[] = [];
        for (const part of value.parts.keys()) for (const locale of ['en', 'zh-CN'] as const) {
          const key = `${locale}/${part}`;
          loaders.push(`${JSON.stringify(key)}:()=>import(${JSON.stringify(PIECE + key)}).then(m=>m.default)`);
        }
        return manifest + `const loaders={${loaders.join(',')}};export function readWords(locale,part){return loaders[locale+'/'+part]()}`;
      }
      if (id.startsWith(`\0${PIECE}`)) {
        const [locale, part] = id.slice(PIECE.length + 1).split('/');
        const words = (await plan).parts.get(part ?? '')?.words[locale as Locale];
        return `export default ${JSON.stringify(words ?? {})};`;
      }
    },
    async transform(code, id) {
      if (!id.startsWith(join(root, 'src') + '/') || id.includes('?') || !/\.tsx?$/.test(id) || id.includes('/i18n/')) return;
      const value = await plan;
      let result = code, changed = false;
      for (const item of imports(id, code).reverse()) {
        const path = item.specifier.split('?')[0] ?? item.specifier;
        const target = path.startsWith('/src/') ? { file: join(root, path.slice(1)) }
          : isAbsolute(path) && path.startsWith(join(root, 'src') + '/') ? { file: path } : resolveImport(join(root, 'src'), id, path);
        if (target === null || !('file' in target)) continue;
        const name = relative(join(root, 'src'), target.file).replaceAll('\\', '/');
        const part = value.moduleParts.get(name);
        if (part === undefined) continue;
        result = result.slice(0, item.start) + `Promise.all([${code.slice(item.start, item.end)},__orchWords(${JSON.stringify(part)})]).then(([module])=>module)` + result.slice(item.end);
        changed = true;
      }
      if (changed) return { code: `import {prepareWords as __orchWords} from '@/i18n/wordRuntime';\n${result}`, map: null };
    },
  } satisfies Plugin;
}

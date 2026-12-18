/** Preloads the frame while the verified reader selects the first vocabulary. */
import { readdirSync, readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { Buffer } from 'node:buffer';
import { posix, resolve } from 'node:path';
import { gzipSync } from 'node:zlib';
import ts from 'typescript';
import type { Plugin } from 'vite';
import { loginCardParts, readDocumentCards } from './login-card.ts';
import { resolveImport } from './module-graph.ts';

/** The members of a built chunk that this reads. */
export interface BuiltChunk {
  type: string;
  fileName: string;
  name?: string;
  facadeModuleId?: string | null;
  moduleIds?: readonly string[];
  modules?: Readonly<Record<string, { renderedLength: number }>>;
  imports?: readonly string[];
  isEntry?: boolean;
  isDynamicEntry?: boolean;
  code?: string;
  source?: string | Uint8Array;
  viteMetadata?: { importedCss?: ReadonlySet<string> };
  /** The source file of a built asset, relative to the project (`node_modules/uplot/dist/uPlot.min.css`). */
  originalFileNames?: readonly string[];
}

// Code needed before the first shell fits a few cold TCP windows over the long-line profile.
// This build default counts gzip level 1, the stock edge's conservative compression level.
const FIRST_SHELL_GZIP_BYTES = 150 * 1024;
// On the 200 ms HTTP/1.1 profile, share the first two data flights with the addressed JSON.
const THREAD_GZIP_TARGET = 192 * 1024;
const FIRST_WORDS = 'virtual:orch-first-shell-words';

/** The files of the first wave that the entry imports dynamically, by built file name: the application, the frame, the
 * workbench's pages and the reads a page's address starts (every signed-in page but a thread's asks it at the session). */
export function firstWaveFiles(bundle: Readonly<Record<string, BuiltChunk>>): string[] {
  return dependencyFiles(bundle, Object.values(bundle).filter((item) => {
    if (item.type !== 'chunk') return false;
    if (item.isEntry === true) return true;
    const modules = item.facadeModuleId === null || item.facadeModuleId === undefined ? item.moduleIds ?? [] : [item.facadeModuleId];
    return modules.some((id) => /\/src\/(?:application\.tsx|shell\/(?:Shell|frameEntry|pageFirstReads)\.tsx?|features\/workbench\/pages\.ts)(?:\?|$)/.test(id.replaceAll('\\', '/')));
  }).map((item) => item.fileName));
}

/** A whole static dependency wave, with a shared or cyclic dependency named once. */
function dependencyFiles(bundle: Readonly<Record<string, BuiltChunk>>, roots: readonly string[]): string[] {
  const chunks = new Map(Object.values(bundle).filter((item) => item.type === 'chunk').map((item) => [item.fileName, item]));
  const files = new Set<string>();
  const visit = (file: string) => {
    const item = chunks.get(file);
    if (item === undefined || files.has(file)) return;
    files.add(file);
    for (const dependency of item.imports ?? []) visit(dependency);
  };
  for (const root of roots) visit(root);
  return [...files].sort();
}

/** What a build knows of the code that a first screen loads when it mounts. */
export interface FirstScreenParts {
  /** The modules marked `import(/* first-screen *\/ '...')`, by their file below `src`. */
  modules: readonly string[];
  /** The words part of each module imported on demand, by its file below `src`. */
  moduleWords: ReadonlyMap<string, string>;
  /** Where a marked module mounts as its screen first draws, by its file below `src`: the addresses its mark names
   * (`import(/* first-screen: /thread/:id *\/ '...')`: `:id` is one segment of any value, `all` is every screen of the workbench).
   * A module whose mark names none is only fetched ahead of signing in. */
  screens?: ReadonlyMap<string, readonly string[]>;
}

/** The addresses of the pages a person lands on after signing in, in the order of use: the conversation the account was last in, Home,
 * a topic. The plan holds the code and words of the screen each one names. */
const LANDING_ADDRESSES = ['/thread/01000000-0000-7000-8000-000000000001', '/', '/org/home', '/topic/01000000-0000-7000-8000-000000000001'];

/** What the frame's facade does, said for the chunk that holds the frame's code: its file, the exports to call in their order, and
 * the exports the facade re-exports by the name the application uses (`Shell`) and the name each has in that chunk. */
export interface FrameEntry { file: string; initializers: string[]; exports: Record<string, string> }

export interface FirstScreenPlan {
  entry: string[]; entryStyles: string[]; entryGzipBytes: number; common: string[];
  application?: { file: string; styles: string[]; initializers: string[] };
  /** The chunk that holds the frame's code (`shell/Shell.tsx` and the reads an address starts), the initializers its small facade
   * (`shell/frameEntry.ts`) calls in their order, and the names its exports have in that chunk: the application imports the chunk and
   * calls the initializers itself, so the facade's file is never asked for. */
  frame?: FrameEntry;
  /** What the frame mounts as it first draws, on every screen of the workbench (the left bar, its services): the code and words of the
   * modules marked `first-screen: all`. A document asks for them with its first wave; found only once the shell had drawn, they are
   * three round trips behind the session's answer on a 200 ms line. */
  first?: { files: string[]; words: string[] };
  /** Each screen's address, its code, and the part of its words beyond the frame's (`assets/words/<locale>-<part>.json`); `first`: what
   * that screen itself mounts as it first draws beyond the frame's (the right bar's outline of a thread, the sections of Management). */
  pages: { pattern: string; files: string[]; words?: string[]; first?: { files: string[]; words: string[] } }[];
  /** The part of the frame's words (`assets/words/<locale>-<part>.json`): the first the application draws with. */
  words?: string;
  /** The addresses whose screen stands in no frame of the workbench (sign-in, registration, recovery, an invitation): the first shell
   * draws no picture of the frame there. */
  plain: string[];
  /** What the sign-in page fetches while its person types, in the order of use, for the page that signing in lands on: the
   * router's entry, the parts of the frame that a first screen mounts, the conversation, then Home and a topic. `words` are
   * the parts of those, beyond the frame's (`assets/words/<locale>-<part>.json`). Never a file that the page already has. */
  landing: { files: string[]; words: string[] };
}

/** Recognize only imports, module markers and direct imported initializer calls, preserving call order. */
function entryCalls(source: ts.SourceFile, file: string): { file: string; name: string }[] | undefined {
  const bindings = new Map<string, { file: string; name: string }>();
  const calls: string[] = [];
  const call = (expression: ts.Expression): boolean => {
    if (ts.isParenthesizedExpression(expression)) return call(expression.expression);
    if (ts.isBinaryExpression(expression) && expression.operatorToken.kind === ts.SyntaxKind.CommaToken) return call(expression.left) && call(expression.right);
    if (!ts.isCallExpression(expression) || expression.questionDotToken !== undefined || expression.arguments.length !== 0 || !ts.isIdentifier(expression.expression)) return false;
    calls.push(expression.expression.text); return true;
  };
  for (const statement of source.statements) {
    if (ts.isImportDeclaration(statement) && ts.isStringLiteral(statement.moduleSpecifier)) {
      const specifier = statement.moduleSpecifier.text;
      const imported = specifier.startsWith('.') ? posix.normalize(posix.join(posix.dirname(file), specifier)) : specifier;
      const clause = statement.importClause;
      if (clause?.name !== undefined) bindings.set(clause.name.text, { file: imported, name: 'default' });
      if (clause?.namedBindings !== undefined) {
        if (!ts.isNamedImports(clause.namedBindings)) return undefined;
        for (const binding of clause.namedBindings.elements) bindings.set(binding.name.text, { file: imported, name: binding.propertyName?.text ?? binding.name.text });
      }
    } else if (ts.isEmptyStatement(statement)) continue;
    else if (ts.isExportDeclaration(statement) && statement.moduleSpecifier === undefined && statement.exportClause !== undefined
      && ts.isNamedExports(statement.exportClause) && statement.exportClause.elements.length === 0) continue;
    else if (ts.isExpressionStatement(statement)) {
      if (ts.isStringLiteral(statement.expression) && statement.expression.text === 'use strict') continue;
      if (!call(statement.expression)) return undefined;
    } else return undefined;
  }
  const resolved: { file: string; name: string }[] = [];
  for (const name of calls) {
    const binding = bindings.get(name);
    if (binding === undefined) return undefined;
    resolved.push(binding);
  }
  return resolved;
}

/** A facade needs no transfer when its implementation supplies its imports and initializer calls. */
function applicationEntry(bundle: Readonly<Record<string, BuiltChunk>>, entry: readonly string[]) {
  const chunks = Object.values(bundle).filter((item) => item.type === 'chunk');
  const isApplication = (id: string) => /\/src\/application\.tsx(?:\?|$)/.test(id.replaceAll('\\', '/'));
  const facade = chunks.find((item) => isApplication(item.facadeModuleId ?? ''))
    ?? chunks.find((item) => item.moduleIds?.some(isApplication));
  if (facade === undefined) return undefined;
  let selected = facade;
  let initializers: string[] = [];
  const source = ts.createSourceFile(facade.fileName, facade.code ?? '', ts.ScriptTarget.Latest, true, ts.ScriptKind.JS);
  const calls = entryCalls(source, facade.fileName);
  if (source.statements.length > 0 && calls !== undefined) {
    const candidates = (facade.imports ?? []).filter((file) => !entry.includes(file)).filter((file) => {
      const closure = new Set(dependencyFiles(bundle, [file]));
      return (facade.imports ?? []).every((dependency) => closure.has(dependency)) && calls.every((item) => item.file === file);
    });
    if (candidates.length === 1) {
      selected = chunks.find((item) => item.fileName === candidates[0]) ?? facade;
      if (selected !== facade) initializers = calls.map((item) => item.name);
    }
  }
  // Include the facade's styles too: a Vite stylesheet is an effect even without a JS statement.
  return { file: selected.fileName, initializers, styles: entryTransfer(bundle, dependencyFiles(bundle, [facade.fileName])).entryStyles,
    source: facade.fileName, syntax: source.statements.map((statement) => ts.SyntaxKind[statement.kind]),
    redundant: selected === facade ? undefined : facade.fileName };
}

/** The page's own entry file only runs the initializer of the chunk that holds its code (`import{t as e}from"./initial-X.js";e();`): the
 * document imports that chunk and calls the initializer itself, so the page never fetches the file of the facade (a request of its own
 * in the first wave, on one of the six HTTP/1.1 connections). An entry that does anything else is kept as it is. */
export function entryFacade(bundle: Readonly<Record<string, BuiltChunk>>, file: string): { file: string; initializers: string[] } | undefined {
  const named = (name: string) => Object.values(bundle).find((item) => item.fileName === name);
  const facade = named(file);
  if (facade?.type !== 'chunk' || facade.isEntry !== true || facade.code === undefined) return undefined;
  const calls = entryCalls(ts.createSourceFile(facade.fileName, facade.code, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS), facade.fileName);
  const target = calls?.[0]?.file;
  if (calls === undefined || target === undefined || !calls.every((call) => call.file === target)) return undefined;
  if (named(target)?.type !== 'chunk' || !(facade.imports ?? []).every((import_) => import_ === target)) return undefined;
  return { file: target, initializers: calls.map((call) => call.name) };
}

/** The frame's facade (`shell/frameEntry.ts`) as the bundler emits it: the code of its two modules is in the frame's chunk, wrapped
 * in lazy initializers, and the facade runs them in order and re-exports what the application imports from it. It is small, but it is a
 * file of the first wave on one of the six HTTP/1.1 connections, and the frame's code cannot be evaluated before it arrives:
 * `import{n as e}from"./runtime.js";import{i as t,n,r,t as i}from"./frame.js";function a(){return(a=e((()=>{t(),i()})))()}a();export{r as Shell,n as startAddressedPageReads};`.
 * Anything else than that shape is kept as it is (the facade is asked for). */
export function frameEntry(bundle: Readonly<Record<string, BuiltChunk>>): (FrameEntry & { facade: string }) | undefined {
  const chunks = Object.values(bundle).filter((item) => item.type === 'chunk');
  const facade = chunks.find((item) => /\/src\/shell\/frameEntry\.tsx?(?:\?|$)/.test((item.facadeModuleId ?? '').replaceAll('\\', '/')));
  if (facade?.code === undefined) return undefined;
  const source = ts.createSourceFile(facade.fileName, facade.code, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS);
  const bindings = new Map<string, { file: string; name: string }>();
  const exported = new Map<string, string>();
  let wrapper: string | undefined, started = false;
  for (const statement of source.statements) {
    if (ts.isImportDeclaration(statement) && ts.isStringLiteral(statement.moduleSpecifier)) {
      const specifier = statement.moduleSpecifier.text;
      const file = specifier.startsWith('.') ? posix.normalize(posix.join(posix.dirname(facade.fileName), specifier)) : specifier;
      const clause = statement.importClause;
      if (clause?.name !== undefined) bindings.set(clause.name.text, { file, name: 'default' });
      if (clause?.namedBindings !== undefined) {
        if (!ts.isNamedImports(clause.namedBindings)) return undefined;
        for (const binding of clause.namedBindings.elements) bindings.set(binding.name.text, { file, name: binding.propertyName?.text ?? binding.name.text });
      }
    } else if (ts.isFunctionDeclaration(statement) && statement.name !== undefined && wrapper === undefined && statement.body !== undefined) {
      wrapper = statement.name.text;
    } else if (ts.isExpressionStatement(statement) && ts.isCallExpression(statement.expression) && ts.isIdentifier(statement.expression.expression)
      && statement.expression.expression.text === wrapper && statement.expression.arguments.length === 0 && !started) {
      started = true;
    } else if (ts.isExportDeclaration(statement) && statement.moduleSpecifier === undefined && statement.exportClause !== undefined && ts.isNamedExports(statement.exportClause)) {
      for (const element of statement.exportClause.elements) exported.set(element.name.text, (element.propertyName ?? element.name).text);
    } else if (!ts.isEmptyStatement(statement)) return undefined;
  }
  const body = source.statements.find((statement): statement is ts.FunctionDeclaration => ts.isFunctionDeclaration(statement) && statement.name?.text === wrapper)?.body;
  if (wrapper === undefined || !started || body === undefined || exported.size === 0) return undefined;
  // The wrapper only starts the lazy initializers of the modules in the frame's chunk, through the bundler's own helper.
  const calls: string[] = [];
  let helper: string | undefined;
  const refused: string[] = [];
  const visit = (node: ts.Node): void => {
    if (refused.length > 0) return;
    if (ts.isCallExpression(node)) {
      const callee = node.expression;
      if (ts.isIdentifier(callee) && node.arguments.length === 0) { calls.push(callee.text); return; }
      let lazy: ts.Expression | undefined = node.arguments[0];
      while (lazy !== undefined && ts.isParenthesizedExpression(lazy)) lazy = lazy.expression;
      if (ts.isIdentifier(callee) && node.arguments.length === 1 && lazy !== undefined && ts.isArrowFunction(lazy) && helper === undefined) {
        helper = callee.text; visit(lazy.body); return;
      }
      if (!ts.isParenthesizedExpression(callee) || node.arguments.length !== 0) { refused.push(node.getText()); return; }
    } else if (!(ts.isBlock(node) || ts.isReturnStatement(node) || ts.isExpressionStatement(node) || ts.isParenthesizedExpression(node) || ts.isArrowFunction(node)
      || ts.isIdentifier(node) || node.kind === ts.SyntaxKind.EqualsToken || node.kind === ts.SyntaxKind.CommaToken || (ts.isBinaryExpression(node) && (node.operatorToken.kind === ts.SyntaxKind.CommaToken || node.operatorToken.kind === ts.SyntaxKind.EqualsToken)))) {
      refused.push(node.getText()); return;
    }
    ts.forEachChild(node, visit);
  };
  ts.forEachChild(body, visit);
  const target = calls.length > 0 ? bindings.get(calls[0] ?? '')?.file : undefined;
  const helperFile = helper === undefined ? undefined : bindings.get(helper)?.file;
  if (refused.length > 0 || target === undefined || helper === undefined || helperFile === undefined || helperFile === target) return undefined;
  const initializers = calls.map((name) => bindings.get(name));
  if (initializers.some((binding) => binding?.file !== target)) return undefined;
  const exports: Record<string, string> = {};
  for (const [name, local] of exported) {
    const binding = bindings.get(local);
    if (binding?.file !== target) return undefined;
    exports[name] = binding.name;
  }
  // Nothing else may be imported by the facade: whatever it imported besides the two would have run at its evaluation.
  if (!(facade.imports ?? []).every((file) => file === target || file === helperFile) || !chunks.some((item) => item.fileName === target)) return undefined;
  return { facade: facade.fileName, file: target, initializers: initializers.map((binding) => binding?.name ?? ''), exports };
}

function entryTransfer(bundle: Readonly<Record<string, BuiltChunk>>, entry: readonly string[], blockingStyles: readonly string[] = []): { entryStyles: string[]; entryGzipBytes: number } {
  const files = new Map(Object.values(bundle).map((item) => [item.fileName, item]));
  const styles = new Set(blockingStyles);
  for (const file of entry) for (const css of files.get(file)?.viteMetadata?.importedCss ?? []) styles.add(css);
  let bytes = 0;
  for (const file of new Set([...entry, ...styles])) {
    const item = files.get(file);
    const source = item?.type === 'chunk' ? item.code : item?.source;
    if (source !== undefined) bytes += gzipSync(source, { level: 1 }).byteLength;
  }
  return { entryStyles: [...styles].sort(), entryGzipBytes: bytes };
}

/** The routes that only send their address on to one fixed other (`beforeLoad: () => { throw redirect({ to: '/x' }) }`), by
 * their file below `src` (`routes/settings/index.tsx`): a first visit to one asks the screen it goes on to. */
export function staticRedirects(root: string): Map<string, string> {
  const src = resolve(root, 'src');
  const found = new Map<string, string>();
  for (const entry of readdirSync(resolve(src, 'routes'), { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || !/\.tsx?$/.test(entry.name)) continue;
    const file = resolve(entry.parentPath, entry.name);
    const target = /beforeLoad:\s*\(\)\s*=>\s*\{\s*throw redirect\(\{\s*to:\s*'(\/[^'$]*)'\s*(?:,\s*replace:\s*true\s*)?\}\);?\s*\}/.exec(readFileSync(file, 'utf8'))?.[1];
    if (target !== undefined) found.set(posix.relative(src.replaceAll('\\', '/'), file.replaceAll('\\', '/')), target);
  }
  return found;
}

/** The modules that a first screen loads as it mounts, by their file below `src` (`package:uplot` for a package), with where each mounts: each is marked where it is
 * imported, as `import(/* first-screen *\/ '@/features/finder/Finder')` (fetched by the sign-in page, with its words, while its person
 * types) or `import(/* first-screen: /thread/:id *\/ '...')` (also asked with the first wave of a document at those addresses;
 * `all` names every screen of the workbench, `:id` one segment of any value). */
export function firstScreenMarks(root: string): { file: string; screens: string[] }[] {
  const src = resolve(root, 'src');
  const found = new Map<string, Set<string>>();
  for (const entry of readdirSync(src, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || !/\.tsx?$/.test(entry.name) || entry.name.endsWith('.d.ts')) continue;
    const file = resolve(entry.parentPath, entry.name);
    const code = readFileSync(file, 'utf8');
    if (!code.includes('first-screen')) continue;
    const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true, file.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
    const visit = (node: ts.Node): void => {
      if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
        const argument = node.arguments[0];
        const marks = argument !== undefined && ts.isStringLiteral(argument)
          ? [...(ts.getLeadingCommentRanges(code, argument.getFullStart()) ?? []), ...(ts.getTrailingCommentRanges(code, argument.getFullStart()) ?? [])]
            .map((range) => /\bfirst-screen\b(?::([^*]*))?/.exec(code.slice(range.pos, range.end))).filter((mark): mark is RegExpExecArray => mark !== null) : [];
        const target = marks.length > 0 && argument !== undefined && ts.isStringLiteral(argument) ? resolveImport(src, file, argument.text) : null;
        if (target !== null && argument !== undefined && ts.isStringLiteral(argument)) {
          const module = 'file' in target ? posix.relative(src.replaceAll('\\', '/'), target.file.replaceAll('\\', '/')) : `package:${argument.text}`;
          const screens = found.get(module) ?? new Set<string>();
          for (const mark of marks) for (const address of (mark[1] ?? '').split(/\s+/)) if (address !== '') screens.add(address);
          found.set(module, screens);
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }
  return [...found].map(([file, screens]) => ({ file, screens: [...screens].sort() })).sort((one, other) => one.file.localeCompare(other.file));
}

/** The modules that a first screen loads as it mounts, by their file below `src` (`firstScreenMarks` says where each mounts). */
export function firstScreenModules(root: string): string[] {
  return firstScreenMarks(root).map((mark) => mark.file);
}

/** The routes that stand in no frame of the workbench (`staticData: { ..., frame: 'plain' }`), by their file below `src`. */
export function plainRoutes(root: string): Set<string> {
  const src = resolve(root, 'src');
  const found = new Set<string>();
  for (const entry of readdirSync(resolve(src, 'routes'), { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || !/\.tsx?$/.test(entry.name)) continue;
    const file = resolve(entry.parentPath, entry.name);
    if (/staticData:\s*\{[^}]*\bframe:\s*'plain'/.test(readFileSync(file, 'utf8'))) found.add(posix.relative(src.replaceAll('\\', '/'), file.replaceAll('\\', '/')));
  }
  return found;
}

/** Route component chunks and their dependencies are known before the entry runs; with `routeWords` (the vocabulary's part of
 * each route file), so are their words; a route that only goes on to a fixed address (`redirects`) takes that screen's. */
export function firstScreenPlan(bundle: Readonly<Record<string, BuiltChunk>>, routeWords: ReadonlyMap<string, string> = new Map(),
  redirects: ReadonlyMap<string, string> = new Map(), plainFiles: ReadonlySet<string> = new Set(), firstScreen: FirstScreenParts = { modules: [], moduleWords: new Map() }): FirstScreenPlan {
  const roots = new Map<string, Set<string>>();
  const plain = new Set<string>();
  const words = new Map<string, Set<string>>();
  const onward = new Map<string, string>();
  for (const item of Object.values(bundle)) {
    if (item.type !== 'chunk') continue;
    // A copied shared factory can appear in several consumers; its facade identifies the actual entry.
    for (const id of item.facadeModuleId === null || item.facadeModuleId === undefined ? item.moduleIds ?? [] : [item.facadeModuleId]) {
      const match = /\/src\/(routes\/([^?]+?)\.[jt]sx?)(?:\?|$)/.exec(id.replaceAll('\\', '/'));
      if (match?.[1] === undefined || match[2] === undefined) continue;
      const parts = match[2].split('/').filter((part) => part !== 'index');
      if (parts.some((part) => part.startsWith('_'))) continue;
      const path = parts.map((part) => part.startsWith('$') ? '[^/]+' : part.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('/');
      const pattern = `^/${path}${path === '' ? '' : '/?'}$`;
      const files = roots.get(pattern) ?? new Set<string>();
      files.add(item.fileName); roots.set(pattern, files);
      if (plainFiles.has(match[1])) plain.add(pattern);
      const part = routeWords.get(match[1]);
      if (part !== undefined) words.set(pattern, (words.get(pattern) ?? new Set<string>()).add(part));
      const target = redirects.get(match[1]);
      if (target !== undefined) onward.set(pattern, target);
    }
  }
  for (const [pattern, target] of onward) {
    const screen = [...roots.keys()].find((other) => other !== pattern && new RegExp(other).test(target));
    if (screen === undefined) continue;
    for (const file of roots.get(screen) ?? []) roots.get(pattern)?.add(file);
    for (const part of words.get(screen) ?? []) words.set(pattern, (words.get(pattern) ?? new Set<string>()).add(part));
  }
  const entry = dependencyFiles(bundle, Object.values(bundle).filter((item) => item.type === 'chunk' && item.isEntry === true).map((item) => item.fileName));
  const application = applicationEntry(bundle, entry);
  const frame = frameEntry(bundle);
  const pages: FirstScreenPlan['pages'] = [...roots].sort(([one], [other]) => other.length - one.length || one.localeCompare(other))
    .map(([pattern, files]) => ({ pattern, files: dependencyFiles(bundle, [...files]), ...(words.has(pattern) ? { words: [...words.get(pattern) ?? []].sort() } : {}) }));
  const common = firstWaveFiles(bundle).filter((file) => file !== application?.redundant && file !== frame?.facade);
  const held = new Set([...entry, ...common, ...(application === undefined ? [] : [application.file])]);
  const first = mountedPlan(bundle, pages, firstScreen, held);
  return { entry, plain: [...plain].sort(), ...entryTransfer(bundle, entry),
    landing: landingPlan(bundle, pages, firstScreen, held),
    ...(first === undefined ? {} : { first }),
    ...(application === undefined ? {} : { application: { file: application.file, styles: application.styles, initializers: application.initializers } }),
    ...(frame === undefined ? {} : { frame: { file: frame.file, initializers: frame.initializers, exports: frame.exports } }),
    common, pages };
}

/** The scripts and styles that a module imported on demand brings with it: its own chunk, what that imports, and the stylesheets of both
 * (asked beside the scripts: the code that needs them waits for them). Nothing for a module the bundler folded into another chunk. */
function moduleFiles(bundle: Readonly<Record<string, BuiltChunk>>, module: string): string[] {
  const specifier = module.startsWith('package:') ? module.slice('package:'.length) : null;
  // A stylesheet imported on demand from a package is an asset with no chunk of its own: it is found by the file it was made from.
  if (specifier?.endsWith('.css') === true) {
    return Object.values(bundle).filter((item) => item.type === 'asset' && (item.originalFileNames ?? []).some((name) => name.replaceAll('\\', '/').endsWith(`node_modules/${specifier}`))).map((item) => item.fileName);
  }
  const pkg = specifier === null ? null : specifier.startsWith('@') ? specifier.split('/').slice(0, 2).join('/') : specifier.split('/')[0];
  const inside = (id: string) => pkg !== null ? id.includes(`/node_modules/${pkg}/`) : id.endsWith(`/src/${module}`);
  const chunk = Object.values(bundle).find((item) => item.type === 'chunk' && item.isDynamicEntry === true
    && (item.facadeModuleId === null || item.facadeModuleId === undefined ? item.moduleIds ?? [] : [item.facadeModuleId])
      .some((id) => inside(id.replaceAll('\\', '/'))));
  if (chunk === undefined) return [];
  const scripts = dependencyFiles(bundle, [chunk.fileName]);
  const named = new Map(Object.values(bundle).map((item) => [item.fileName, item]));
  return [...scripts, ...scripts.flatMap((file) => [...(named.get(file)?.viteMetadata?.importedCss ?? [])])];
}

/** The address a mark names, as the pattern of the screen that stands there (`/thread/:id`: `^/thread/[^/]+/?$`). */
const markedPattern = (address: string) => `^${address.split('/').filter((part) => part !== '').map((part) => part === ':id' ? '[^/]+' : part.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('/').replace(/^/, '/')}/?$`;
/** An address of the screen that stands there, for finding it among the screens' patterns. */
const markedSample = (address: string) => address.replaceAll(':id', '01000000-0000-7000-8000-000000000001');

/** What each screen mounts as it first draws, from the marks at the imports (`firstScreenMarks`): the frame's, on every screen, and each
 * screen's own, beyond the files that the first wave already asks. A mark that names an address narrower than its route's (one section of
 * Management) gets a screen of its own in front of the route's, with the route's code and words. */
function mountedPlan(bundle: Readonly<Record<string, BuiltChunk>>, pages: FirstScreenPlan['pages'], firstScreen: FirstScreenParts, held: ReadonlySet<string>): FirstScreenPlan['first'] {
  const frame = { files: new Set<string>(), words: new Set<string>() };
  const own = new Map<string, { files: Set<string>; words: Set<string> }>();
  // The first wave carries the stylesheets of the code it asks (in the document or beside it): a module's own are what is left.
  const named = new Map(Object.values(bundle).map((item) => [item.fileName, item]));
  const stylesOf = (list: Iterable<string>) => [...list].flatMap((file) => [...(named.get(file)?.viteMetadata?.importedCss ?? [])]);
  const asked = new Set([...held, ...stylesOf(held)]);
  for (const module of firstScreen.modules) {
    const addresses = firstScreen.screens?.get(module) ?? [];
    if (addresses.length === 0) continue;
    const files = moduleFiles(bundle, module), part = firstScreen.moduleWords.get(module);
    const place = (into: { files: Set<string>; words: Set<string> }) => { for (const file of files) into.files.add(file); if (part !== undefined) into.words.add(part); };
    for (const address of addresses) {
      if (address === 'all') { place(frame); continue; }
      const pattern = markedPattern(address);
      let page = pages.find((candidate) => candidate.pattern === pattern);
      if (page === undefined) {
        const route = pages.find((candidate) => new RegExp(candidate.pattern).test(markedSample(address)));
        if (route === undefined) continue;
        page = { ...route, pattern, files: [...route.files], ...(route.words === undefined ? {} : { words: [...route.words] }) };
        delete page.first;
        pages.push(page);
        pages.sort((one, other) => other.pattern.length - one.pattern.length || one.pattern.localeCompare(other.pattern));
      }
      const into = own.get(page.pattern) ?? { files: new Set<string>(), words: new Set<string>() };
      own.set(page.pattern, into);
      place(into);
    }
  }
  for (const page of pages) {
    const mounted = own.get(page.pattern);
    if (mounted === undefined) continue;
    const onPage = new Set([...page.files, ...stylesOf(page.files)]);
    const files = [...mounted.files].filter((file) => !asked.has(file) && !frame.files.has(file) && !onPage.has(file)).sort();
    const words = [...mounted.words].filter((part) => !frame.words.has(part) && !(page.words ?? []).includes(part)).sort();
    if (files.length > 0 || words.length > 0) page.first = { files, words };
  }
  const files = [...frame.files].filter((file) => !asked.has(file)).sort(), words = [...frame.words].sort();
  return files.length > 0 || words.length > 0 ? { files, words } : undefined;
}

/** The files and words a person who has signed in is about to need, as the plan names them. */
function landingPlan(bundle: Readonly<Record<string, BuiltChunk>>, pages: FirstScreenPlan['pages'], firstScreen: FirstScreenParts, held: ReadonlySet<string>): FirstScreenPlan['landing'] {
  const files = new Set<string>(), words = new Set<string>();
  const at = (address: string) => pages.find((page) => new RegExp(page.pattern).test(address));
  const named = new Map(Object.values(bundle).map((item) => [item.fileName, item]));
  const sheets = (list: readonly string[]) => list.flatMap((file) => [...(named.get(file)?.viteMetadata?.importedCss ?? [])]);
  // A part's stylesheets are asked beside its scripts (the code that needs them waits for them).
  const take = (list: readonly string[]) => { for (const file of [...list, ...sheets(list)]) if (!held.has(file)) files.add(file); };
  const page = (address: string) => { const found = at(address); take(found?.files ?? []); for (const part of found?.words ?? []) words.add(part); };
  // The router's entry is the page of `/`: the address that goes on to the place the person was last in.
  page('/');
  // What the frame mounts at its first draw: each module marked where it is imported, with the code it brings along.
  for (const module of firstScreen.modules) {
    // A module that a mark places at addresses none of which a person lands on (a section of Management) is not fetched ahead of signing in.
    const where = firstScreen.screens?.get(module) ?? [];
    if (where.length > 0 && !where.some((address) => address === 'all' || LANDING_ADDRESSES.some((landing) => new RegExp(markedPattern(address)).test(landing)))) continue;
    for (const file of moduleFiles(bundle, module)) if (!held.has(file)) files.add(file);
    const part = firstScreen.moduleWords.get(module);
    if (part !== undefined) words.add(part);
  }
  for (const address of LANDING_ADDRESSES) page(address);
  return { files: [...files], words: [...words] };
}

/** `wordParts` names the frame's words part first (the vocabulary plugin's `loginWordParts`); `routeWords` each route's own
 * part (its `routeWordParts`). */
export function firstWavePlugin(wordParts?: () => readonly string[], routeWords?: () => ReadonlyMap<string, string>, moduleWords?: () => ReadonlyMap<string, string>): Plugin {
  let root = process.cwd();
  return {
    name: 'first-wave',
    configResolved(config) { root = config.root; },
    resolveId(id) { if (id === FIRST_WORDS) return `\0${id}`; },
    load(id) {
      if (id !== `\0${FIRST_WORDS}`) return;
      const words = Object.fromEntries(['en', 'zh-CN'].map((locale) => {
        const catalogue = JSON.parse(readFileSync(resolve(root, `src/i18n/${locale}.json`), 'utf8')) as { common: { tryAgain: string }; ui: { error: { partFailed: string } } };
        return [locale, { failed: catalogue.ui.error.partFailed, retry: catalogue.common.tryAgain }];
      }));
      return `export const words=${JSON.stringify(words)};`;
    },
    generateBundle(_options, output) {
      const bundle = output as unknown as Record<string, BuiltChunk>;
      const plan = firstScreenPlan(bundle);
      if (plan.entryGzipBytes > FIRST_SHELL_GZIP_BYTES) this.error(`The compressed first shell wave is ${plan.entryGzipBytes} bytes; keep entry and blocking styles within ${FIRST_SHELL_GZIP_BYTES} bytes (150 KiB).`);
      this.warn(`First shell compressed transfer: ${plan.entryGzipBytes} bytes, including ${plan.entryStyles.length} stylesheets; budget ${FIRST_SHELL_GZIP_BYTES} bytes.`);
      const application = applicationEntry(bundle, plan.entry);
      if (application !== undefined) this.warn(`Application entry: ${JSON.stringify({ source: application.source, selected: application.file,
        initializers: application.initializers, syntax: application.syntax })}`);
      const thread = plan.pages.find((page) => new RegExp(page.pattern).test('/thread/01000000-0000-7000-8000-000000000001'));
      const files = new Set([...plan.entry, ...plan.common, ...(thread?.files ?? [])]);
      const measured = entryTransfer(bundle, [...files], plan.application?.styles);
      this.warn(`Addressed thread compressed transfer: ${measured.entryGzipBytes} bytes (scripts: ${files.size}, stylesheets: ${measured.entryStyles.length}); two-flight target ${THREAD_GZIP_TARGET} bytes.`);
      // Keep the real emitted graph in the build log, including any facade or style that still needs a file.
      this.warn(`Initial thread script graph: ${JSON.stringify(Object.values(bundle).filter((item) => files.has(item.fileName)).map((item) => ({
        file: item.fileName, facade: item.facadeModuleId?.replaceAll('\\', '/').split('/src/')[1] ?? null,
        dynamic: item.isDynamicEntry === true, bytes: Buffer.byteLength(item.code ?? '', 'utf8'), imports: item.imports ?? [],
        // Keep this one-line report readable while identifying the largest remaining imports.
        largestModules: Object.entries(item.modules ?? {}).sort(([, a], [, b]) => b.renderedLength - a.renderedLength).slice(0, 5)
          .map(([id, module]) => ({ id: id.replaceAll('\\', '/').replace(root.replaceAll('\\', '/') + '/', ''), renderedLength: module.renderedLength })),
        styles: item.moduleIds?.some((id) => /\.(css|scss|sass|less|styl|stylus|pcss|postcss|sss)(\?|$)/.test(id)) ?? false,
      })))}`);
    },
    transformIndexHtml: {
      order: 'post',
      handler(html, context) {
        const bundle = context.bundle as unknown as Record<string, BuiltChunk> | undefined;
        if (bundle === undefined) return html;
        const marks = firstScreenMarks(root);
        const plan = firstScreenPlan(bundle, routeWords?.(), staticRedirects(root), plainRoutes(root), { modules: marks.map((mark) => mark.file), moduleWords: moduleWords?.() ?? new Map(),
          screens: new Map(marks.map((mark) => [mark.file, mark.screens])) });
        if (plan.entryGzipBytes > FIRST_SHELL_GZIP_BYTES) throw new Error(`The compressed first shell wave exceeds ${FIRST_SHELL_GZIP_BYTES} bytes (150 KiB).`);
        const program = readFileSync(resolve(root, 'src/shell/startup.inline.js'), 'utf8');
        // Keep the preload scanner from filling HTTP/1.1 connections before the inline fetch runs.
        // The module still has its normal deferred execution and stylesheet ordering.
        html = html.replace(/<link\b(?=[^>]*\brel\s*=\s*["']modulepreload["'])[^>]*>/gi, '');
        const facades = new Set<string>();
        html = html.replace(/<script\b(?=[^>]*\btype\s*=\s*["']module["'])([^>]*)>[\s\S]*?<\/script>/gi, (tag, attrs: string) => {
          const src = /\bsrc\s*=\s*(["'])(.*?)\1/i.exec(attrs)?.[2];
          if (src === undefined) return tag;
          if (src.startsWith('/') && !plan.entry.includes(src.slice(1))) plan.entry.push(src.slice(1));
          const facade = src.startsWith('/') ? entryFacade(bundle, src.slice(1)) : undefined;
          if (facade === undefined) return `<script type="module" nonce="__ORCH_CSP_NONCE__" data-orch-entry>await import(${JSON.stringify(src)});</script>`;
          facades.add(src.slice(1));
          return `<script type="module" nonce="__ORCH_CSP_NONCE__" data-orch-entry>const entry=await import(${JSON.stringify('/' + facade.file)});${facade.initializers.map((name) => `entry[${JSON.stringify(name)}]();`).join('')}</script>`;
        });
        plan.entry = dependencyFiles(bundle, plan.entry).filter((file) => !facades.has(file));
        plan.common = plan.common.filter((file) => !facades.has(file));
        // The application's own stylesheets that the document does not link are carried in the document: asked for once the shell
        // had painted, they cost a round trip (and a wait for a free connection) before the application could start.
        const linked = new Set([...html.matchAll(/<link\b(?=[^>]*\brel\s*=\s*["']stylesheet["'])[^>]*\bhref\s*=\s*["']([^"']+)["']/gi)].map((link) => link[1]));
        const carried = (plan.application?.styles ?? []).filter((file) => !linked.has('/' + file)).flatMap((file) => {
          const item = Object.values(bundle).find((candidate) => candidate.fileName === file);
          return item?.type === 'asset' && item.source !== undefined ? [{ file, text: typeof item.source === 'string' ? item.source : Buffer.from(item.source).toString('utf8') }] : [];
        });
        if (carried.length > 0) html = html.replace(/<\/head>/i, () => `${carried.map(({ file, text }) => `<style data-orch-sheet="/${file}">${text}</style>`).join('\n')}\n</head>`);
        const words = wordParts?.()[0];
        if (words !== undefined && words !== '') plan.words = words;
        const starter = `<script nonce="__ORCH_CSP_NONCE__" data-orch-startup>${program}(window,${JSON.stringify(plan)});</script>`;
        const fonts = Object.values(bundle).filter((item) => item.type === 'asset'
          && /^fonts\/(?:inter|jetbrains-mono)-latin-wght-normal-[^/]+\.woff2$/.test(item.fileName))
          .sort((one, other) => one.fileName.localeCompare(other.fileName))
          .map((item) => `<link rel="preload" as="font" type="font/woff2" href="/${item.fileName}" crossorigin="anonymous" fetchpriority="low" media="not all" data-orch-font>`).join('\n');
        const charset = /<meta\b[^>]*charset[^>]*>/i;
        return { html: charset.test(html) ? html.replace(charset, (tag) => `${tag}\n${starter}\n${fonts}`) : html.replace(/<head\b[^>]*>/i, (tag) => `${tag}\n${starter}\n${fonts}`), tags: [] };
      },
    },
  };
}

/** The screens a returning visit opens from the worker's copy of the document: every route but sign-in, whose document
 * (`login.html`) carries the installation's sign-in policy, as the edge's SSI puts it in. */
export function shellScreens(bundle: Readonly<Record<string, BuiltChunk>>): string[] {
  return firstScreenPlan(bundle).pages.map((page) => page.pattern).filter((pattern) => !new RegExp(pattern).test('/login'));
}

/** The sign-in document: the finished document with the card the sign-in screen draws, which it paints at once (`startup.inline.js`).
 * Its blocking stylesheets are added by that script instead, so that nothing holds the first draw back; the rules the card needs are
 * in the document. */
export function loginDocument(html: string, bundle: Readonly<Record<string, BuiltChunk>>, cards: ReturnType<typeof readDocumentCards>): string {
  const links = [...html.matchAll(/<link\b(?=[^>]*\brel="stylesheet")[^>]*\bhref="([^"]+)"[^>]*>/g)];
  const hrefs = links.map((link) => link[1] ?? '').filter((href) => href.startsWith('/'));
  const sheets = hrefs.map((href) => bundle[href.slice(1)]).map((item) => item?.type === 'asset' ? typeof item.source === 'string' ? item.source : Buffer.from(item.source ?? '').toString('utf8') : '');
  const parts = loginCardParts(cards, sheets);
  // The card's styles take the place of the first sheet they were cut from: the order of the cascade layers is the order in which they
  // first appear in the document, and a sheet the document carries before it (the application's, which names `utilities`) would put
  // that layer under the base rules.
  for (const [at, link] of links.entries()) html = html.replace(link[0], () => at === 0 ? parts.head : '');
  // The sign-in document runs the starter for its own address alone: the other screens' files are not named in it.
  html = html.replace(/\(window,(\{.*?\})\);<\/script>/s, (_call: string, json: string) => {
    const plan = JSON.parse(json) as FirstScreenPlan;
    plan.pages = plan.pages.filter((page) => new RegExp(page.pattern).test('/login'));
    delete plan.first;
    return `(window,${JSON.stringify(plan)});</script>`;
  });
  // The templates and the script that paints them stand together, after the page's root, in the order they are used.
  const script = `<script nonce="__ORCH_CSP_NONCE__" data-orch-card data-sheets="${hrefs.join(' ')}">window.__orchCard&&window.__orchCard(document.currentScript)</script>`;
  if (links.length === 0) html = html.replace(/<\/head>/i, () => `${parts.head}\n</head>`);
  return html.replace(/<div id="root"><\/div>/, (root) => `${root}${parts.body}${script}`);
}

/** The stylesheets that the document links are carried in it instead (`<style data-orch-sheet="/assets/x.css">`): a first visit asks for the
 * file only after the document had been read, on one of the six HTTP/1.1 connections the code needs, and the entry waits for it. The
 * application knows which sheets the document carries (`shell/applicationCode.ts`). A sheet that holds the end of a style element stays a link. */
export function carrySheets(html: string, bundle: Readonly<Record<string, { type: string; source?: string | Uint8Array }>>): string {
  return html.replace(/<link\b(?=[^>]*\brel\s*=\s*["']stylesheet["'])[^>]*\bhref\s*=\s*["'](\/[^"']+)["'][^>]*>/gi, (tag: string, href: string) => {
    const item = bundle[href.slice(1)];
    if (item?.type !== 'asset' || item.source === undefined) return tag;
    const text = typeof item.source === 'string' ? item.source : Buffer.from(item.source).toString('utf8');
    return /<\/style/i.test(text) ? tag : `<style data-orch-sheet="${href}">${text}</style>`;
  });
}

/** Pin a public copy of the finished document to this release of the browser worker, with the screens it opens. */
export function shellWorkerPlugin(loginWordParts: () => readonly string[]): Plugin {
  let root = process.cwd();
  return {
    name: 'cached-document',
    apply: 'build',
    enforce: 'post',
    configResolved(config) { root = config.root; },
    generateBundle: {
      order: 'post',
      handler(_options, bundle) {
        const document = bundle['index.html'];
        if (document?.type !== 'asset') this.error('The finished application document is missing.');
        const linked = typeof document.source === 'string' ? document.source : Buffer.from(document.source).toString('utf8');
        // The sign-in document is made from the document with its stylesheets linked (it adds them by script itself); the others carry them.
        const html = carrySheets(linked, bundle);
        if (html !== linked) document.source = html;
        // Only the sign-in document asks the edge for the public installation policy.
        const policy = '<template data-orch-login-meta><!--# include virtual="/internal/login-meta" set="login_meta" --><!--# echo var="login_meta" encoding="entity" --></template>';
        const starter = /<script\b[^>]*\bdata-orch-startup\b[^>]*>/;
        const words = `<meta name="orch-login-words" content="${loginWordParts().join(' ')}">`;
        this.emitFile({ type: 'asset', fileName: 'login.html', source: loginDocument(linked.replace(starter, (tag) => words + policy + tag), bundle, readDocumentCards(root)) });
        const source = JSON.stringify(html);
        const digest = createHash('sha256').update(source).digest();
        const fileName = `assets/shell-${digest.toString('hex')}.json`;
        this.emitFile({ type: 'asset', fileName, source });
        const worker = readFileSync(resolve(root, 'public/sw.js'), 'utf8');
        const asset = JSON.stringify({ url: '/' + fileName, integrity: 'sha256-' + digest.toString('base64'),
          screens: shellScreens(bundle) });
        this.emitFile({ type: 'asset', fileName: 'sw.js', source: worker.replace('const shell = null;', () => `const shell = ${asset};`) });
      },
    },
  };
}

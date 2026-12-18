/** The page names the files its entry would only find once it had run, so that they are fetched with it. */
import { expect, it, vi } from 'vitest';
import { readdirSync, readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { resolve } from 'node:path';
import { ESLint } from 'eslint';
import type { ChunkingContext, ModuleInfo } from 'rolldown';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';

import { type BuiltChunk, firstScreenMarks, firstScreenModules, firstScreenPlan, firstWaveFiles, firstWavePlugin, loginDocument, plainRoutes, shellScreens, shellWorkerPlugin, staticRedirects } from '../../build/first-wave';
import { staticChunkGroup } from '../../build/frame-chunks';
import { vocabularyPlan } from '../../build/vocabulary';
import type { HtmlReads } from '@/api/htmlReads';
import { assetFileName, inlineAsset } from '../../build/fonts';
import { applicationInitialization } from '@/shell/applicationInitialization';

const chunk = (fileName: string, rest: Partial<BuiltChunk> = {}): BuiltChunk => ({ type: 'chunk', fileName, ...rest });
// Loading the TypeScript lint configuration is fixture setup, outside the program's lint case.
const starterLinter = new ESLint({ cwd: process.cwd() });
await starterLinter.calculateConfigForFile('src/shell/startup.inline.js');

it('packs every static frame widget once while leaving optional viewers for their own opening', () => {
  const module = (id: string, importedIds: string[], dynamicallyImportedIds: string[] = []): ModuleInfo => ({
    id, importedIds, dynamicallyImportedIds, importers: [], dynamicImporters: [], exports: [],
    isEntry: false, inputFormat: 'es', ast: null, code: '', meta: {}, moduleSideEffects: true,
  });
  const modules = [module('frame', ['widget', 'controls'], ['editor']), module('widget', ['controls']),
    module('controls', ['widget']), module('other-page', [], ['widget']), module('editor', ['editor-state']), module('editor-state', [])];
  const graph = new Map(modules.map((item) => [item.id, item]));
  const getModuleInfo = vi.fn((id: string) => graph.get(id) ?? null);
  const context: ChunkingContext = { getModuleInfo };
  const group = staticChunkGroup('frame', 'frame', 1);
  const name = group.name;
  if (typeof name !== 'function') throw new Error('The frame group must match the actual module graph.');
  expect(modules.map(({ id }) => [id, name(id, context)])).toEqual([
    ['frame', 'frame'], ['widget', 'frame'], ['controls', 'frame'], ['other-page', null], ['editor', null], ['editor-state', null],
  ]);
  expect(getModuleInfo).toHaveBeenCalledTimes(3);
  expect(group.includeDependenciesRecursively).toBe(false);
});

it('checks the verbatim HTML request starter with the shipped JavaScript lint rules', async () => {
  const results = await starterLinter.lintFiles(['src/shell/startup.inline.js']);
  expect(results.flatMap((result) => result.messages.filter((message) => message.severity === 2))).toEqual([]);
});

it('refuses an entry whose compressed shell wave would take the long line to draw', async () => {
  const plugin = firstWavePlugin(), generate = plugin.generateBundle;
  if (typeof generate !== 'function') throw new Error('The actual build must check the emitted shell wave.');
  const code = `export const values=${JSON.stringify(Array.from({ length: 12_000 }, (_, index) => createHash('sha256').update(String(index)).digest('hex')))};`;
  const bundle = { initial: chunk('assets/initial.js', { isEntry: true, code }) };
  const context = { warn: vi.fn(), error: (message: string): never => { throw new Error(message); } } as unknown as ThisParameterType<typeof generate>;
  await expect(Promise.resolve().then(() => generate.call(context, {} as Parameters<typeof generate>[0],
    bundle as unknown as Parameters<typeof generate>[1], false))).rejects.toThrow(/compressed|KiB|first.*wave/i);
});

it('counts blocking style bytes as well as JavaScript in the first-shell transfer budget', async () => {
  const plugin = firstWavePlugin(), generate = plugin.generateBundle;
  if (typeof generate !== 'function') throw new Error('The actual build must check the emitted shell wave.');
  const source = Array.from({ length: 12_000 }, (_, index) => `--colour-${index}:#${createHash('sha256').update(String(index)).digest('hex')};`).join('');
  const bundle = { initial: chunk('assets/initial.js', { isEntry: true, code: '', viteMetadata: { importedCss: new Set(['assets/initial.css']) } }),
    css: { type: 'asset', fileName: 'assets/initial.css', source } };
  const context = { warn: vi.fn(), error: (message: string): never => { throw new Error(message); } } as unknown as ThisParameterType<typeof generate>;
  await expect(Promise.resolve().then(() => generate.call(context, {} as Parameters<typeof generate>[0],
    bundle as unknown as Parameters<typeof generate>[1], false))).rejects.toThrow(/compressed|KiB|first.*wave/i);
});

it('counts the distinct code and blocking styles for the addressed conversation against its two-flight target', async () => {
  const generate = firstWavePlugin().generateBundle;
  if (typeof generate !== 'function') throw new Error('The production build must measure the addressed conversation.');
  const style = 'p{color:green}';
  const wrapperStyle = 'article{display:grid}';
  const codes = ['entry()', 'frame()', 'thread()', 'application()'] as const;
  const css = { importedCss: new Set(['style.css']) };
  const bundle = {
    entry: chunk('entry.js', { isEntry: true, code: codes[0], viteMetadata: css }),
    wrapper: chunk('wrapper.js', { facadeModuleId: '/src/application.tsx', imports: ['entry.js', 'application.js'],
      code: 'import "./entry.js";import "./application.js";', viteMetadata: { importedCss: new Set(['wrapper.css']) } }),
    application: chunk('application.js', { code: codes[3], imports: ['entry.js'] }),
    wrapperStyle: { type: 'asset', fileName: 'wrapper.css', source: wrapperStyle },
    frame: chunk('frame.js', { facadeModuleId: '/src/shell/Shell.tsx', imports: ['entry.js'], code: codes[1], viteMetadata: css }),
    thread: chunk('thread.js', { facadeModuleId: '/src/routes/thread/$threadId/index.tsx', imports: ['frame.js'], code: codes[2], viteMetadata: css }),
    help: chunk('help.js', { facadeModuleId: '/src/routes/help/index.tsx', code: 'help()' }),
    style: { type: 'asset', fileName: 'style.css', source: style },
  };
  const warn = vi.fn();
  await generate.call({ warn } as unknown as ThisParameterType<typeof generate>, {} as Parameters<typeof generate>[0],
    bundle as unknown as Parameters<typeof generate>[1], false);
  const bytes = [...codes, style, wrapperStyle].reduce((total, code) => total + gzipSync(code, { level: 1 }).byteLength, 0);
  expect(warn).toHaveBeenCalledWith(expect.stringContaining(`Addressed thread compressed transfer: ${bytes} bytes (scripts: 4, stylesheets: 2); two-flight target 196608 bytes`));
});

it('preloads both normal text fonts from their own origin under the unchanged font policy', async () => {
  const plugin = firstWavePlugin(), hook = plugin.transformIndexHtml;
  if (typeof hook !== 'object' || !('handler' in hook)) throw new Error('The production HTML transform is required.');
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true }),
    inter: { type: 'asset', fileName: 'fonts/inter-latin-wght-normal-hash.woff2' },
    mono: { type: 'asset', fileName: 'fonts/jetbrains-mono-latin-wght-normal-hash.woff2' },
    italic: { type: 'asset', fileName: 'fonts/inter-latin-wght-italic-hash.woff2' },
  };
  const html = '<html><head><meta charset="utf-8"></head><body></body></html>';
  const result = await hook.handler.call({} as ThisParameterType<typeof hook.handler>, html,
    { path: '/', filename: 'index.html', bundle } as unknown as Parameters<typeof hook.handler>[1]);
  const built = typeof result === 'object' && 'html' in result ? result.html : html;
  const document = new DOMParser().parseFromString(built, 'text/html');
  expect([...document.querySelectorAll('link[rel="preload"][as="font"]')].map((link) => [link.getAttribute('href'), link.getAttribute('crossorigin')])).toEqual([
    ['/fonts/inter-latin-wght-normal-hash.woff2', 'anonymous'], ['/fonts/jetbrains-mono-latin-wght-normal-hash.woff2', 'anonymous'],
  ]);
  expect([...document.querySelectorAll('link[as="font"]')].every((link) => link.getAttribute('media') === 'not all')).toBe(true);
  const policy = readFileSync(resolve(process.cwd(), '../deploy/nginx.conf'), 'utf8');
  expect(policy).toContain("font-src 'self';");
  expect(policy).not.toContain("font-src 'self' data:");
});

const entryHtml = '<!doctype html><html><head><meta charset="utf-8"><script type="module" src="/assets/index.js"></script><link rel="stylesheet" href="/assets/initial.css"></head><body></body></html>';
async function builtHtml(bundle: Record<string, unknown>) {
  const plugin = firstWavePlugin(), hook = plugin.transformIndexHtml;
  if (typeof hook !== 'object' || !('handler' in hook)) throw new Error('The production HTML transform is required.');
  const transformed = await hook.handler.call({} as ThisParameterType<typeof hook.handler>, entryHtml, { path: '/', filename: 'index.html', bundle } as unknown as Parameters<typeof hook.handler>[1]);
  const built = typeof transformed === 'object' && 'html' in transformed ? transformed.html : entryHtml;
  const document = new DOMParser().parseFromString(built, 'text/html');
  const starter = document.querySelector('script[data-orch-startup]')?.textContent ?? '';
  const plan = JSON.parse(/\(window,(\{.*\})\);$/s.exec(starter)?.[1] ?? 'null') as { entry: string[]; common: string[] };
  return { document, plan };
}

it('imports the chunk that holds the entry\'s code from the document, so that the entry\'s own file is never asked for', async () => {
  const { document, plan } = await builtHtml({
    entry: chunk('assets/index.js', { isEntry: true, imports: ['assets/initial.js'], code: 'import{t as e}from"./initial.js";e();' }),
    initial: chunk('assets/initial.js', { imports: ['assets/runtime.js'], code: 'export{init as t}' }),
    runtime: chunk('assets/runtime.js'),
    css: { type: 'asset', fileName: 'assets/initial.css', source: 'body{}' },
  });
  expect(document.querySelector('script[data-orch-entry]')?.textContent).toBe('const entry=await import("/assets/initial.js");entry["t"]();');
  expect(plan.entry).toEqual(['assets/initial.js', 'assets/runtime.js']);
  expect(plan.common).not.toContain('assets/index.js');
});

it('keeps an entry file that does more than run an initializer', async () => {
  const { document, plan } = await builtHtml({
    entry: chunk('assets/index.js', { isEntry: true, imports: ['assets/initial.js'], code: 'import{t as e}from"./initial.js";e();document.title="x";' }),
    initial: chunk('assets/initial.js', { code: 'export{init as t}' }),
    css: { type: 'asset', fileName: 'assets/initial.css', source: 'body{}' },
  });
  expect(document.querySelector('script[data-orch-entry]')?.textContent).toBe('await import("/assets/index.js");');
  expect(plan.entry).toEqual(['assets/index.js', 'assets/initial.js']);
});

it('carries the application\'s own small stylesheet in the document and links no sheet twice', async () => {
  const { document } = await builtHtml({
    entry: chunk('assets/index.js', { isEntry: true, imports: ['assets/initial.js'], code: 'import{t as e}from"./initial.js";e();', viteMetadata: { importedCss: new Set(['assets/initial.css']) } }),
    initial: chunk('assets/initial.js', { code: 'export{init as t}', viteMetadata: { importedCss: new Set(['assets/initial.css']) } }),
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx', code: 'import "./initial.js";import "./application.js";',
      imports: ['assets/initial.js', 'assets/application.js'] }),
    application: chunk('assets/application.js', { code: 'startApplication();', imports: ['assets/initial.js'], viteMetadata: { importedCss: new Set(['assets/application.css']) } }),
    css: { type: 'asset', fileName: 'assets/initial.css', source: 'body{}' },
    appCss: { type: 'asset', fileName: 'assets/application.css', source: '.copy{color:red}' },
  });
  expect([...document.querySelectorAll('style[data-orch-sheet]')].map((sheet) => [sheet.getAttribute('data-orch-sheet'), sheet.textContent])).toEqual([['/assets/application.css', '.copy{color:red}']]);
  expect(document.querySelectorAll('link[rel="stylesheet"]')).toHaveLength(1);
});

it('starts the compiled application directly when its wrapper only repeats the implementation imports', () => {
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true }),
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx',
      code: 'import "./initial.js";import "./application.js";', imports: ['assets/initial.js', 'assets/application.js'] }),
    application: chunk('assets/application.js', { code: 'startApplication();', imports: ['assets/initial.js'], viteMetadata: { importedCss: new Set(['assets/application.css']) } }),
    css: { type: 'asset', fileName: 'assets/application.css', source: 'body{color:black}' },
  };
  const plan = firstScreenPlan(bundle);
  expect(plan).toMatchObject({ application: { file: 'assets/application.js', styles: ['assets/application.css'] } });
  expect(plan.common).toEqual(['assets/application.js', 'assets/initial.js']);
});

it('gives an address that only goes on to one fixed screen that screen\'s code and words', () => {
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true }),
    application: chunk('assets/application.js', { moduleIds: ['/work/frontend/src/application.tsx', '/work/frontend/src/routes/settings/index.tsx'], imports: ['assets/initial.js'] }),
    profile: chunk('assets/profile.js', { isDynamicEntry: true, facadeModuleId: '/work/frontend/src/routes/settings/profile/index.tsx?tsr-split=component', imports: ['assets/application.js'] }),
  };
  const plan = firstScreenPlan(bundle, new Map([['routes/settings/profile/index.tsx', 'profile-words']]), new Map([['routes/settings/index.tsx', '/settings/profile']]));
  const page = (path: string) => plan.pages.find((entry) => new RegExp(entry.pattern).test(path));
  for (const path of ['/settings', '/settings/profile']) {
    expect(page(path)?.files).toContain('assets/profile.js');
    expect(page(path)?.words).toEqual(['profile-words']);
  }
  expect([...staticRedirects(process.cwd())]).toEqual(expect.arrayContaining([['routes/settings/index.tsx', '/settings/profile']]));
});

it('lists what signing in lands on in the order of use, with the frame\'s marked parts and their words, and nothing the sign-in page already has', () => {
  const route = (name: string, file: string, imports: string[] = []) => chunk(`assets/${name}.js`, { isDynamicEntry: true, facadeModuleId: `/work/frontend/src/routes/${file}?tsr-split=component`, imports });
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true }),
    application: chunk('assets/application.js', { moduleIds: ['/work/frontend/src/application.tsx'], imports: ['assets/initial.js'] }),
    home: route('routes-home', 'index.tsx', ['assets/application.js']),
    thread: route('thread', 'thread/$threadId/index.tsx', ['assets/application.js', 'assets/row.js']),
    org: route('org', 'org/$slug/index.tsx', ['assets/application.js']),
    topic: route('topic', 'topic/$topicId/index.tsx', ['assets/application.js']),
    row: chunk('assets/row.js', { imports: ['assets/application.js'] }),
    services: chunk('assets/FrameServices.js', { isDynamicEntry: true, facadeModuleId: '/work/frontend/src/shell/FrameServices.tsx', imports: ['assets/application.js', 'assets/tree.js'] }),
    tree: chunk('assets/tree.js', { imports: ['assets/application.js'] }),
    bar: chunk('assets/Sidebar.js', { isDynamicEntry: true, facadeModuleId: '/work/frontend/src/features/navigation/Sidebar.tsx', imports: ['assets/tree.js'], viteMetadata: { importedCss: new Set(['assets/Sidebar.css']) } }),
  };
  const words = new Map([['routes/index.tsx', 'w-home'], ['routes/thread/$threadId/index.tsx', 'w-thread'], ['routes/org/$slug/index.tsx', 'w-org'], ['routes/topic/$topicId/index.tsx', 'w-topic']]);
  const plan = firstScreenPlan(bundle, words, new Map(), new Set(), { modules: ['shell/FrameServices.tsx', 'features/navigation/Sidebar.tsx'],
    moduleWords: new Map([['shell/FrameServices.tsx', 'w-services'], ['features/navigation/Sidebar.tsx', 'w-bar']]) });
  // The entry and the application are on the sign-in page already; the router's entry comes first, then the frame's parts, then the pages.
  expect(plan.landing).toEqual({ files: ['assets/routes-home.js', 'assets/FrameServices.js', 'assets/tree.js', 'assets/Sidebar.js', 'assets/Sidebar.css', 'assets/row.js', 'assets/thread.js', 'assets/org.js', 'assets/topic.js'],
    words: ['w-home', 'w-services', 'w-bar', 'w-thread', 'w-org', 'w-topic'] });
});

it('asks with the first wave what the frame mounts as it first draws and what each screen mounts beyond it, and fetches nothing ahead of signing in for a section nobody lands on', () => {
  const route = (name: string, file: string, imports: string[] = []) => chunk(`assets/${name}.js`, { isDynamicEntry: true, facadeModuleId: `/work/frontend/src/routes/${file}?tsr-split=component`, imports });
  const part = (name: string, id: string, imports: string[] = [], css: string[] = []) => chunk(`assets/${name}.js`, { isDynamicEntry: true, facadeModuleId: id, imports,
    ...(css.length === 0 ? {} : { viteMetadata: { importedCss: new Set(css) } }) });
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true, viteMetadata: { importedCss: new Set(['assets/initial.css']) } }),
    application: chunk('assets/application.js', { moduleIds: ['/work/frontend/src/application.tsx'], imports: ['assets/initial.js'] }),
    thread: route('thread', 'thread/$threadId/index.tsx', ['assets/application.js']),
    section: route('section', 'admin/$section/index.tsx', ['assets/application.js']),
    topic: route('topic', 'topic/$topicId/index.tsx', ['assets/application.js']),
    services: part('FrameServices', '/work/frontend/src/shell/FrameServices.tsx', ['assets/initial.js', 'assets/tree.js']),
    tree: chunk('assets/tree.js', { imports: ['assets/initial.js'] }),
    bar: part('Sidebar', '/work/frontend/src/features/navigation/Sidebar.tsx', ['assets/tree.js'], ['assets/Sidebar.css', 'assets/initial.css']),
    outline: part('Outline', '/work/frontend/src/features/inspector/Outline.tsx', ['assets/tree.js']),
    overview: part('Overview', '/work/frontend/src/features/admin/Overview.tsx', ['assets/Editor.js']),
    editor: chunk('assets/Editor.js', { imports: ['assets/initial.js'], viteMetadata: { importedCss: new Set(['assets/Editor.css']) } }),
    chart: part('uPlot', '/work/frontend/node_modules/uplot/dist/uPlot.esm.js', ['assets/initial.js']),
    chartCss: { type: 'asset', fileName: 'assets/uPlot.css', originalFileNames: ['node_modules/uplot/dist/uPlot.min.css'] },
    finder: part('Finder', '/work/frontend/src/features/finder/Finder.tsx'),
  };
  const modules = ['shell/FrameServices.tsx', 'features/navigation/Sidebar.tsx', 'features/inspector/Outline.tsx', 'features/admin/Overview.tsx', 'package:uplot', 'package:uplot/dist/uPlot.min.css', 'features/finder/Finder.tsx'];
  const screens = new Map([['shell/FrameServices.tsx', ['all']], ['features/navigation/Sidebar.tsx', ['all']], ['features/inspector/Outline.tsx', ['/thread/:id']],
    ['features/admin/Overview.tsx', ['/admin/overview']], ['package:uplot', ['/admin/overview']], ['package:uplot/dist/uPlot.min.css', ['/admin/overview']]]);
  const words = new Map([['routes/thread/$threadId/index.tsx', 'w-thread'], ['routes/admin/$section/index.tsx', 'w-admin']]);
  const plan = firstScreenPlan(bundle, words, new Map(), new Set(), { modules, screens,
    moduleWords: new Map([['shell/FrameServices.tsx', 'w-services'], ['features/navigation/Sidebar.tsx', 'w-bar'], ['features/inspector/Outline.tsx', 'w-outline'], ['features/admin/Overview.tsx', 'w-overview']]) });
  // On every screen: the left bar and the frame's services, their stylesheet beside them, nothing the first wave has (the entry's stylesheet is in the document).
  expect(plan.first).toEqual({ files: ['assets/FrameServices.js', 'assets/Sidebar.css', 'assets/Sidebar.js', 'assets/tree.js'], words: ['w-bar', 'w-services'] });
  const page = (path: string) => plan.pages.find((entry) => new RegExp(entry.pattern).test(path));
  expect(page('/thread/a')?.first).toEqual({ files: ['assets/Outline.js'], words: ['w-outline'] });
  expect(page('/topic/a')?.first).toBeUndefined();
  // A mark that names one section of a screen that serves many gets a screen of its own, in front of the route's, with the route's code and words.
  expect(page('/admin/overview')).toMatchObject({ pattern: '^/admin/overview/?$', files: page('/admin/people')?.files, words: ['w-admin'],
    first: { files: ['assets/Editor.css', 'assets/Editor.js', 'assets/Overview.js', 'assets/uPlot.css', 'assets/uPlot.js'], words: ['w-overview'] } });
  expect(page('/admin/people')?.first).toBeUndefined();
  // Signing in lands on a conversation, a topic or Home: the outline is fetched ahead of it, the section of Management is not.
  expect(plan.landing.files).toEqual(expect.arrayContaining(['assets/Outline.js', 'assets/Finder.js', 'assets/FrameServices.js']));
  expect(plan.landing.files).not.toEqual(expect.arrayContaining(['assets/Overview.js']));
  expect(plan.landing.files).not.toContain('assets/uPlot.js');
});

it('names, for each mark of the source, a screen that stands at its address, so that a mistyped address is found here and not on a long line', () => {
  const routes = readdirSync(resolve(process.cwd(), 'src/routes'), { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith('.tsx') && readFileSync(resolve(entry.parentPath, entry.name), 'utf8').includes('createFileRoute('))
    .map((entry) => resolve(entry.parentPath, entry.name).slice(resolve(process.cwd(), 'src').length + 1));
  const marks = firstScreenMarks(process.cwd());
  const bundle: Record<string, BuiltChunk> = { initial: chunk('assets/initial.js', { isEntry: true }) };
  for (const file of routes) bundle[file] = chunk(`assets/${file}.js`, { isDynamicEntry: true, facadeModuleId: `/work/frontend/src/${file}?tsr-split=component`, imports: ['assets/initial.js'] });
  // What each mark names is built as a chunk of its own, or (a stylesheet of a package) as an asset made from the package's file.
  const built = (file: string) => file.endsWith('.css') ? `assets/${file.replaceAll('/', '-')}` : `assets/${file}.js`;
  for (const { file } of marks) bundle[file] = file.endsWith('.css') ? { type: 'asset', fileName: built(file), originalFileNames: [`node_modules/${file.slice('package:'.length)}`] }
    : chunk(built(file), { isDynamicEntry: true,
      facadeModuleId: file.startsWith('package:') ? `/work/frontend/node_modules/${file.slice('package:'.length)}/index.js` : `/work/frontend/src/${file}`, imports: ['assets/initial.js'] });
  const plan = firstScreenPlan(bundle, new Map(), new Map(), new Set(), { modules: marks.map((mark) => mark.file), moduleWords: new Map(), screens: new Map(marks.map((mark) => [mark.file, mark.screens])) });
  for (const { file, screens } of marks) {
    for (const address of screens) {
      const mounted = address === 'all' ? plan.first?.files : plan.pages.find((page) => page.first?.files.includes(built(file)))?.first?.files;
      expect(mounted, `${file} at ${address}`).toContain(built(file));
    }
  }
  expect(marks.filter((mark) => mark.screens.length > 0).map((mark) => mark.file)).toEqual(expect.arrayContaining(['shell/FrameServices.tsx', 'features/navigation/Sidebar.tsx', 'features/admin/Overview.tsx']));
});

it('names the addresses that stand in no frame of the workbench from the routes\' own static data', () => {
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true }),
    login: chunk('assets/login.js', { isDynamicEntry: true, facadeModuleId: '/work/frontend/src/routes/login/index.tsx?tsr-split=component' }),
    thread: chunk('assets/thread.js', { isDynamicEntry: true, facadeModuleId: '/work/frontend/src/routes/thread/$threadId/index.tsx?tsr-split=component' }),
  };
  const plan = firstScreenPlan(bundle, new Map(), new Map(), plainRoutes(process.cwd()));
  expect(plan.plain).toEqual(['^/login/?$']);
  const plain = plainRoutes(process.cwd());
  for (const route of ['routes/login/index.tsx', 'routes/register/index.tsx', 'routes/recover/index.tsx', 'routes/invite/$token/index.tsx', 'routes/reset/$token/index.tsx']) expect(plain.has(route), route).toBe(true);
  expect(plain.has('routes/thread/$threadId/index.tsx')).toBe(false);
});

it('finds each module a first screen mounts where it is imported with the first-screen mark', () => {
  // The shell's first read is part of the application's own script (eefcbf7d73): no first-screen import of its own.
  expect(firstScreenModules(process.cwd())).toEqual(expect.arrayContaining(['shell/FrameServices.tsx', 'features/navigation/Sidebar.tsx', 'features/chat/ChatPanel.tsx']));
});

it('puts the card, its styles and the page\'s stylesheets (added by script) into the sign-in document only', () => {
  const html = loginDocument('<html><head><meta charset="utf-8"><link rel="stylesheet" crossorigin href="/assets/initial-x.css"></head><body><div id="root"></div></body></html>',
    { 'assets/initial-x.css': { type: 'asset', fileName: 'assets/initial-x.css', source: '@layer base{*{margin:0}}@layer utilities{.flex{display:flex}.unused{color:red}}' } },
    { en: { title: 'Sign in', card: '<div class="flex">card</div>', foot: { open: '<p>a</p>', invite: '<p>b</p>', closed: '<p>c</p>' },
      band: { info: '<div>i</div>', warning: '<div>w</div>', address: '<div>a</div>' }, check: { box: '<div>b</div>', unseen: '<div>u</div>' } } });
  expect(html).not.toContain('<link rel="stylesheet"');
  expect(html).toContain('<style data-orch-card-style>@layer base{*{margin:0}}@layer utilities{.flex{display:flex}}');
  expect(html).not.toContain('.unused');
  expect(html).toContain('<template data-orch-card="en" data-title="Sign in"><div class="flex">card</div></template>');
  expect(html).toContain('<template data-orch-foot="en:closed"><p>c</p></template>');
  expect(html).toContain('<template data-orch-band="en:address"><div>a</div></template>');
  expect(html).toContain('<template data-orch-check="en:box"><div>b</div></template>');
  expect(html.indexOf('<div id="root"></div><template')).toBeGreaterThan(0);
  expect(html).toContain('<script nonce="__ORCH_CSP_NONCE__" data-orch-card data-sheets="/assets/initial-x.css">');
});

/** The cascade layers of the styles in a document, in the order they first appear: the order the browser ranks them in. */
const layerOrder = (html: string): string[] => [...new Set([...html.matchAll(/@layer\s+([\w-]+(?:\s*,\s*[\w-]+)*)\s*[;{]/g)].flatMap((match) => (match[1] ?? '').split(/\s*,\s*/)))];

it('ranks the cascade layers in the sign-in document as the page\'s stylesheet does, whichever sheet the document carries before it', () => {
  const sheet = '@layer properties{.x{--a:0}}@layer theme,base,components,utilities;@layer base{*{border:0 solid}}@layer utilities{.border{border-width:1px}}';
  // The application's own sheet names `utilities` alone and is carried after the page's stylesheet in the finished document.
  const document = `<html><head><meta charset="utf-8"><link rel="stylesheet" crossorigin href="/assets/initial-x.css"><style data-orch-sheet="/assets/application-x.css">@layer utilities{.copy{align-items:baseline}}</style></head><body><div id="root"></div></body></html>`;
  const cards = { en: { title: 'Sign in', card: '<div class="border">card</div>', foot: { open: '<p>a</p>', invite: '<p>b</p>', closed: '<p>c</p>' },
    band: { info: '<div>i</div>', warning: '<div>w</div>', address: '<div>a</div>' }, check: { box: '<div>b</div>', unseen: '<div>u</div>' } } };
  const html = loginDocument(document, { 'assets/initial-x.css': { type: 'asset', fileName: 'assets/initial-x.css', source: sheet } }, cards);
  expect(layerOrder(html)).toEqual(['properties', 'theme', 'base', 'components', 'utilities']);
  expect(html.indexOf('<style data-orch-card-style>')).toBeLessThan(html.indexOf('<style data-orch-sheet="/assets/application-x.css">'));
  expect(html.match(/<style data-orch-card-style>/g)).toHaveLength(1);
});

it('adds the page\'s stylesheets to the sign-in document where the full document has them: after the card\'s cut of them, before the sheets it carries', () => {
  const { window, document } = cardDocument({});
  document.head.insertAdjacentHTML('beforeend', '<style data-orch-card-style>@layer base{*{margin:0}}</style><style data-orch-sheet="/assets/application-x.css">.copy{}</style>');
  const script = document.createElement('script');
  script.setAttribute('data-sheets', '/assets/initial-x.css /assets/second-x.css');
  window.__orchCard?.(script);
  const stylesheets = [...document.head.children].filter((node) => node.matches('style, link[rel=stylesheet]')).map((node) => node.getAttribute('href') ?? node.getAttribute('data-orch-sheet') ?? 'card');
  expect(stylesheets).toEqual(['card', '/assets/initial-x.css', '/assets/second-x.css', '/assets/application-x.css']);
});

it('keeps an imported application initializer and its order when the wrapper only starts the compiled factories', () => {
  const bundle = {
    initial: chunk('assets/initial.js', { isEntry: true }),
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx',
      code: 'import "./initial.js";import { a as first, b as second } from "./application.js";first();second();', imports: ['assets/initial.js', 'assets/application.js'] }),
    application: chunk('assets/application.js', { imports: ['assets/initial.js'] }),
  };
  const plan = firstScreenPlan(bundle);
  expect(plan).toMatchObject({ application: { file: 'assets/application.js', initializers: ['a', 'b'] } });
  expect(plan.common).not.toContain('assets/application-entry.js');
});

/** The frame's facade as the bundler emits it, with the frame's chunk and the runtime it imports. */
const frameBundle = (facadeCode: string, imports = ['assets/rolldown-runtime.js', 'assets/frame.js']) => ({
  initial: chunk('assets/initial.js', { isEntry: true }),
  runtime: chunk('assets/rolldown-runtime.js', { name: 'rolldown-runtime' }),
  frame: chunk('assets/frame.js', { facadeModuleId: null, moduleIds: ['/work/frontend/src/shell/Shell.tsx', '/work/frontend/src/shell/pageFirstReads.ts'], imports: ['assets/rolldown-runtime.js'] }),
  facade: chunk('assets/frameEntry.js', { isDynamicEntry: true, facadeModuleId: '/work/frontend/src/shell/frameEntry.ts', code: facadeCode, imports }),
  other: chunk('assets/other.js'),
});
const FRAME_FACADE = 'import{n as e}from"./rolldown-runtime.js";import{i as t,n,r,t as i}from"./frame.js";function a(){return(a=e((()=>{t(),i()})))()}a();export{r as Shell,n as startAddressedPageReads};';

it('asks for the frame\'s chunk and runs its initializers itself, so that the facade that only starts and re-exports it is no file of the first wave', () => {
  const plan = firstScreenPlan(frameBundle(FRAME_FACADE));
  expect(plan.frame).toEqual({ file: 'assets/frame.js', initializers: ['i', 't'], exports: { Shell: 'r', startAddressedPageReads: 'n' } });
  expect(plan.common).toContain('assets/frame.js');
  expect(plan.common).not.toContain('assets/frameEntry.js');
});

it.each([
  ['a call of its own beside the initializers', FRAME_FACADE.replace('t(),i()', 't(),i(),register()')],
  ['an initializer with an argument', FRAME_FACADE.replace('t(),i()', 't(1),i()')],
  ['a statement of its own', FRAME_FACADE.replace('a();export', 'a();window.started=1;export')],
  ['an export that is no import of the frame', FRAME_FACADE.replace('export{r as Shell', 'export{e as Shell')],
  ['an import of another file', `import"./other.js";${FRAME_FACADE}`],
])('keeps the frame\'s facade as a file of the first wave when it does more than start and re-export (%s)', (_name, code) => {
  const plan = firstScreenPlan(frameBundle(code, ['assets/rolldown-runtime.js', 'assets/frame.js', 'assets/other.js']));
  expect(plan.frame).toBeUndefined();
  expect(plan.common).toContain('assets/frameEntry.js');
});

it('starts the admitted application once and in order when concurrent readers join its module', async () => {
  let finish!: (module: unknown) => void;
  const load = vi.fn<(href: string) => Promise<unknown>>(() => new Promise((resolve) => { finish = resolve; }));
  const start = applicationInitialization(load);
  const order: string[] = [];
  const module = { a: vi.fn(() => { order.push('a'); }), b: vi.fn(() => { order.push('b'); }) };
  const first = start('/assets/app.js', ['a', 'b']), joined = start('/assets/app.js', ['a', 'b']);
  expect(joined).toBe(first); expect(order).toEqual([]);
  finish(module); await first;
  expect(order).toEqual(['a', 'b']);
  expect(await start('/assets/app.js', ['a', 'b'])).toBe(module);
  expect(load).toHaveBeenCalledOnce(); expect(module.a).toHaveBeenCalledOnce(); expect(module.b).toHaveBeenCalledOnce();
});

it('retries a failed application transfer without repeating a completed initializer', async () => {
  const initialize = vi.fn();
  const load = vi.fn<(href: string) => Promise<unknown>>().mockRejectedValueOnce(new Error('Synthetic transfer failure')).mockResolvedValueOnce({ initialize });
  const start = applicationInitialization(load);
  await expect(start('/assets/app.js', ['initialize'])).rejects.toThrow('Synthetic transfer failure');
  await start('/assets/app.js', ['initialize']); await start('/assets/app.js', ['initialize']);
  expect(load).toHaveBeenCalledTimes(2); expect(initialize).toHaveBeenCalledOnce();
});

it('keeps an application initialization failure rather than replaying partially applied effects', async () => {
  const initialize = vi.fn(() => { throw new Error('Synthetic initialization failure'); });
  const load = vi.fn<(href: string) => Promise<unknown>>().mockResolvedValue({ initialize });
  const start = applicationInitialization(load);
  await expect(start('/assets/app.js', ['initialize'])).rejects.toThrow('Synthetic initialization failure');
  await expect(start('/assets/app.js', ['initialize'])).rejects.toThrow('Synthetic initialization failure');
  expect(load).toHaveBeenCalledOnce(); expect(initialize).toHaveBeenCalledOnce();
});

it.each(['export {};', ';', '"use strict";'])('does not transfer an extra application wrapper for a module marker %s', (marker) => {
  const bundle = {
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx',
      code: `import "./application.js";${marker}`, imports: ['assets/application.js'] }),
    application: chunk('assets/application.js'),
  };
  expect(firstScreenPlan(bundle)).toMatchObject({ application: { file: 'assets/application.js', initializers: [] } });
});

it('retains an application wrapper whose call has an argument rather than changing its initialization', () => {
  const bundle = {
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx',
      code: 'import { a as start } from "./application.js";start(1);', imports: ['assets/application.js'] }),
    application: chunk('assets/application.js'),
  };
  expect(firstScreenPlan(bundle)).toMatchObject({ application: { file: 'assets/application-entry.js', initializers: [] } });
});

it('keeps application entry code whenever the implementation cannot supply all of its effects', () => {
  const bundle = {
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx',
      code: 'import "./application.js";registerApplication();', imports: ['assets/application.js'] }),
    application: chunk('assets/application.js'),
  };
  expect(firstScreenPlan(bundle)).toMatchObject({ application: { file: 'assets/application-entry.js' } });
});

it('keeps a separate application entry when another imported effect is outside the implementation', () => {
  const bundle = {
    wrapper: chunk('assets/application-entry.js', { facadeModuleId: '/work/frontend/src/application.tsx',
      code: 'import "./application.js";import "./registration.js";', imports: ['assets/application.js', 'assets/registration.js'] }),
    application: chunk('assets/application.js'),
    registration: chunk('assets/registration.js'),
  };
  const plan = firstScreenPlan(bundle);
  expect(plan).toMatchObject({ application: { file: 'assets/application-entry.js' } });
  expect(plan.common).toContain('assets/registration.js');
});

it('keeps every font face external while leaving other small assets to their normal build policy', () => {
  for (const file of ['inter.woff2', 'italic.woff', 'font.ttf', 'font.otf']) {
    expect(inlineAsset(file)).toBe(false);
    expect(assetFileName({ names: [file] })).toBe('fonts/[name]-[hash][extname]');
  }
  expect(inlineAsset('mark.svg')).toBeUndefined();
  expect(assetFileName({ names: ['mark.svg'] })).toBe('assets/[name]-[hash][extname]');
});

it('names the complete frame dependency wave in the HTML instead of discovering shared scripts after execution', () => {
  const shell = { ...chunk('assets/shell.js', { name: 'shell', facadeModuleId: '/work/frontend/src/shell/Shell.tsx' }), imports: ['assets/controls.js', 'assets/rows.js'] };
  const controls = { ...chunk('assets/controls.js'), imports: ['assets/runtime.js'] };
  const rows = { ...chunk('assets/rows.js'), imports: ['assets/runtime.js', 'assets/controls.js'] };
  const bundle = { shell, controls, rows, runtime: chunk('assets/runtime.js'), late: chunk('assets/editor.js') };
  expect(firstWaveFiles(bundle)).toEqual(['assets/controls.js', 'assets/rows.js', 'assets/runtime.js', 'assets/shell.js']);
  // Four preloaded scripts occupy one of the six-connection profile's exchanges; no dependency waits for execution.
  expect(Math.ceil(firstWaveFiles(bundle).length / 6)).toBe(1);
});

it('visits a shared dependency once even when chunks import each other', () => {
  const shell = { ...chunk('assets/shell.js', { name: 'shell', facadeModuleId: '/work/frontend/src/shell/Shell.tsx' }), imports: ['assets/controls.js'] };
  const controls = { ...chunk('assets/controls.js'), imports: ['assets/shell.js'] };
  expect(firstWaveFiles({ shell, controls })).toEqual(['assets/controls.js', 'assets/shell.js']);
});

it('does not preload an unrelated icon just because the bundler named it shell', () => {
  const bundle = {
    frame: chunk('assets/frame.js', { facadeModuleId: '/work/frontend/src/shell/Shell.tsx' }),
    icon: chunk('assets/icon.js', { name: 'shell', facadeModuleId: '/work/frontend/node_modules/icons/shell.js' }),
  };
  expect(firstWaveFiles(bundle)).toEqual(['assets/frame.js']);
});

it('preloads a manually grouped frame by its actual contained module when it has no facade', () => {
  const bundle = {
    frame: chunk('assets/frame.js', { facadeModuleId: null, moduleIds: ['/work/frontend/src/shell/Shell.tsx'], imports: ['assets/shared.js'] }),
    shared: chunk('assets/shared.js'),
    icon: chunk('assets/icon.js', { facadeModuleId: null, moduleIds: ['/work/frontend/node_modules/icons/shell.js'] }),
  };
  expect(firstWaveFiles(bundle)).toEqual(['assets/frame.js', 'assets/shared.js']);
});

it('names the actual frame entry and page manifest beside their shared group before either import executes', () => {
  const bundle = {
    shell: chunk('assets/shell-shared.js', { name: 'shell' }),
    facade: chunk('assets/Shell-entry.js', { facadeModuleId: '/work/frontend/src/shell/Shell.tsx', imports: ['assets/shell-shared.js'] }),
    pages: chunk('assets/pages.js', { facadeModuleId: '/work/frontend/src/features/workbench/pages.ts', imports: ['assets/router.js'] }),
    router: chunk('assets/router.js'),
    editor: chunk('assets/editor.js', { facadeModuleId: '/work/frontend/src/ui/CodeView.tsx' }),
  };
  expect(firstWaveFiles(bundle)).toEqual(['assets/Shell-entry.js', 'assets/pages.js', 'assets/router.js', 'assets/shell-shared.js']);
});

it('asks for the session and the shell from the HTML in one request before any script chunk', async () => {
  const plugin = firstWavePlugin(), hook = plugin.transformIndexHtml;
  if (typeof hook !== 'object' || !('handler' in hook)) throw new Error('The production HTML transform is required.');
  const html = '<!doctype html><html><head><meta charset="utf-8"><script type="module" src="/assets/initial.js"></script></head><body></body></html>';
  const bundle = {
    initial: { ...chunk('assets/initial.js'), isEntry: true, imports: ['assets/runtime.js'] },
    runtime: chunk('assets/runtime.js'),
    shell: chunk('assets/shell.js', { name: 'shell', facadeModuleId: '/work/frontend/src/shell/Shell.tsx' }),
    thread: chunk('assets/thread.js', { facadeModuleId: '/work/frontend/src/routes/thread/$threadId/index.tsx?tsr-split=component' }),
    editor: chunk('assets/editor.js'),
  };
  const transformed = await hook.handler.call({} as ThisParameterType<typeof hook.handler>, html, { path: '/thread/one', filename: 'index.html', bundle } as unknown as Parameters<typeof hook.handler>[1]);
  const built = typeof transformed === 'object' && 'html' in transformed ? transformed.html : html;
  const document = new DOMParser().parseFromString(built, 'text/html');
  const scripts = [...document.querySelectorAll('script')];
  expect(scripts[0]?.hasAttribute('data-orch-startup')).toBe(true);
  expect(document.querySelector('script[type="module"][src]')).toBeNull();
  const source = scripts[0]?.textContent;
  if (source === undefined) throw new Error('The actual inline startup program is required.');
  let answer!: (response: Response) => void;
  const fetch = vi.fn<(path: string, init?: RequestInit) => Promise<Response>>().mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = { fetch, document, location: new URL('https://example.invalid/thread/one'), navigator: { language: 'en' }, AbortController, Intl, Date, TextDecoder };
  runInNewContext(source, { window, URL, Request, Response, Headers, AbortController, Promise, Date, Intl, setTimeout, clearTimeout });
  expect(fetch.mock.calls.map(([path, init]) => [path, init?.method])).toEqual([['/api/v1/auth/session/open?read=%2Fme%2Fbootstrap', 'POST']]);
  expect(fetch.mock.calls[0]?.[1]).toMatchObject({ credentials: 'same-origin', headers: { 'x-orch-csrf': '1', 'x-orch-view': '/thread/one' } });
  const preloaded = () => [...document.querySelectorAll('link[rel="modulepreload"]')].map((link) => link.getAttribute('href'));
  // A document from the network over HTTP/1.1 (a browser new to this release) asks for the frame's and the screen's code with
  // the entry, behind it: they come over the long line too.
  expect(preloaded()).toEqual(['/assets/initial.js', '/assets/runtime.js', '/assets/shell.js', '/assets/thread.js']);
  const ran = vi.fn();
  void window.__orchStartupReads?.scriptsReady.then(ran);
  const shell = { person: { id: 'own-reader' }, personal_revision: { personal: 0, inbox: 0, meta: 0, authority: 0 } };
  answer(pageLines({ session: { user: { id: 'own-reader', locale: 'en' }, access_token: 'synthetic-html-token', access_expires_at: null } },
    { read: 0, status: 'ready', data: shell }));
  const provider = window.__orchStartupReads!;
  const read = await provider.take(new Request('https://example.invalid/api/v1/me/bootstrap', { headers: { Authorization: 'Bearer synthetic-html-token' } }));
  expect(await read?.response.json()).toEqual(shell);
  expect(fetch).toHaveBeenCalledTimes(1);
  // Even a fast authenticated answer runs no feature code before the small shell paints.
  await Promise.resolve();
  expect(ran).not.toHaveBeenCalled();
  window.__orchStartupReads?.painted();
  await vi.waitFor(() => expect(ran).toHaveBeenCalledOnce());
  expect(preloaded()).toEqual(['/assets/initial.js', '/assets/runtime.js', '/assets/shell.js', '/assets/thread.js']);
  expect(preloaded()).not.toContain('/assets/editor.js');
});

/** An answer of POST /auth/session/open as the server streams it: one line of JSON each, here cut across its lines. */
function pageLines(...values: unknown[]): Response {
  const text = values.map((value) => JSON.stringify(value)).join('\n') + '\n';
  const pieces = [text.slice(0, 7), text.slice(7, text.length - 3), text.slice(text.length - 3)];
  return new Response(new ReadableStream({ start(controller) {
    for (const piece of pieces) controller.enqueue(new TextEncoder().encode(piece));
    controller.close();
  } }), { headers: { 'content-type': 'application/x-ndjson' } });
}

const threadId = '01000000-0000-7000-8000-000000000001';
const openingPath = `/api/v1/threads/${threadId}/opening`;
const documentSession = { user: { id: 'reader' }, access_token: 'fixture-token' };
const everyRead = (reads: string[]) => pageLines({ session: documentSession }, ...reads.map((read, index) => ({ read: index, status: 'ready', data: { path: `/api/v1${read}` } })));
function addressedDocument(address: string, kept: unknown = null, page: (reads: string[]) => Response = everyRead) {
  const origin = 'https://example.invalid';
  const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
  const fetch = vi.fn<(path: string, init?: RequestInit) => Promise<Response>>().mockImplementation((path) => {
    if (path.endsWith('/auth/session')) return Promise.resolve(Response.json(documentSession));
    if (path.startsWith('/api/v1/auth/session/open?')) return Promise.resolve(page(new URLSearchParams(path.slice(path.indexOf('?') + 1)).getAll('read')));
    return Promise.resolve(Response.json({ path }));
  });
  const localStorage = { getItem: (key: string) => key === 'orch.openings' && kept !== null ? JSON.stringify(kept) : null };
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = { fetch, document, location: new URL(address, origin), AbortController, Intl, Date, TextDecoder, localStorage };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: [], common: [], pages: [] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  const request = (path: string, token = 'fixture-token') => new Request(origin + path, { headers: { Authorization: `Bearer ${token}` } });
  return { fetch, provider: window.__orchStartupReads!, request };
}

const takeDocumentSession = (provider: HtmlReads) => provider.take(new Request('https://example.invalid/api/v1/auth/session', { method: 'POST', headers: { 'x-orch-csrf': '1' } }));
const threadOpening = `/api/v1/auth/session/open?read=%2Fme%2Fbootstrap&read=${encodeURIComponent(`/threads/${threadId}/opening`)}`;

it('opens the addressed thread and restores its browser session with one request before content, as every page opens', async () => {
  const { fetch, provider, request } = addressedDocument(`/thread/${threadId}/`);
  expect(await (await takeDocumentSession(provider))?.response.json()).toEqual(documentSession);
  expect(fetch.mock.calls.map(([path, init]) => [path, init?.method])).toEqual([[threadOpening, 'POST']]);
  expect(fetch.mock.calls[0]?.[1]).toMatchObject({ credentials: 'same-origin', headers: { 'x-orch-csrf': '1', 'x-orch-view': `/thread/${threadId}/` } });
  expect(provider.take(request(openingPath + '?continuation_id=elsewhere'))).toBeNull();
  const reply = await provider.take(request(openingPath));
  expect(await reply?.response.json()).toEqual({ path: openingPath });
  expect(provider.take(request(openingPath))).toBeNull();
  // The shell's read came in the same answer, and is taken once the conversation is shown.
  const shell = provider.take(request('/api/v1/me/bootstrap'));
  let given = false;
  void shell?.then(() => { given = true; });
  await new Promise((settle) => setTimeout(settle, 10));
  expect(given).toBe(false);
  provider.contentShown?.();
  expect((await shell)?.response.ok).toBe(true);
  expect(fetch).toHaveBeenCalledTimes(1);
});

it('asks a conversation\'s kept reads with its opening, and lends its panels theirs only once it is shown', async () => {
  const kept = { user: 'reader', plans: { [`/thread/${threadId}`]: { at: 1, unstable: [], reads: [`/threads/${threadId}/opening`, `/nodes/${threadId}/permissions`] } } };
  const { fetch, provider, request } = addressedDocument(`/thread/${threadId}`, kept);
  expect(new URLSearchParams(fetch.mock.calls[0]?.[0].split('?')[1]).getAll('read')).toEqual(['/me/bootstrap', `/threads/${threadId}/opening`, `/nodes/${threadId}/permissions`]);
  expect(await (await provider.take(request(openingPath)))?.response.json()).toEqual({ path: openingPath });
  const permissions = provider.take(request(`/api/v1/nodes/${threadId}/permissions`));
  let given = false;
  void permissions?.then(() => { given = true; });
  await new Promise((settle) => setTimeout(settle, 10));
  expect(given).toBe(false);
  provider.contentShown?.();
  expect(await (await permissions)?.response.json()).toEqual({ path: `/api/v1/nodes/${threadId}/permissions` });
  expect(fetch).toHaveBeenCalledTimes(1);
});

it('preserves the signed in session when the addressed opening reports a refusal', async () => {
  const problem = { status: 403, code: 'authz.denied' };
  const { provider, request } = addressedDocument(`/thread/${threadId}`, null, () => pageLines({ session: documentSession },
    { read: 1, status: 'failed', retry_after: 4, problem }, { read: 0, status: 'ready', data: { shell: true } }));
  expect(await (await takeDocumentSession(provider))?.response.json()).toEqual(documentSession);
  const reply = await provider.take(request(openingPath));
  expect(reply?.response.status).toBe(403);
  expect(reply?.response.headers.get('retry-after')).toBe('4');
  expect(await reply?.response.json()).toEqual(problem);
  // A conversation that cannot be shown holds nothing back.
  await vi.waitFor(() => expect(provider.afterThreadContent).toBeUndefined());
  expect(await (await provider.take(request('/api/v1/me/bootstrap')))?.response.json()).toEqual({ shell: true });
});

it('releases a waiting shell when cookie discovery finds an anonymous reader', async () => {
  const { provider, fetch } = addressedDocument(`/thread/${threadId}`, null, () => pageLines({ session: null }));
  const painted = provider.afterThreadContent;
  expect(painted).toBeDefined();
  expect(await (await takeDocumentSession(provider))?.response.json()).toBeNull();
  await painted;
  expect(provider.afterThreadContent).toBeUndefined();
  expect(fetch).toHaveBeenCalledTimes(1);
});

it('keeps the session request alive if its opening reader leaves and stops the transport when the session ends', async () => {
  const { fetch, provider, request } = addressedDocument(`/thread/${threadId}`);
  const controller = new AbortController();
  const pending = provider.take(new Request(request(openingPath), { signal: controller.signal }));
  controller.abort();
  expect(await pending).toBeNull();
  const signal = fetch.mock.calls[0]?.[1]?.signal;
  expect(signal?.aborted).toBe(false);
  expect(await (await takeDocumentSession(provider))?.response.json()).toEqual(documentSession);
  provider.cancel();
  expect(signal?.aborted).toBe(true);
});

it('keeps the addressed thread reply within the session that requested it', async () => {
  const { provider, request } = addressedDocument(`/thread/${threadId}`);
  expect(await provider.take(request(openingPath, 'other-reader'))).toBeNull();
  expect(await provider.take(request(openingPath))).toBeNull();
});

it('leaves a selected history address to the reader that knows its continuation', async () => {
  const { fetch, provider, request } = addressedDocument(`/thread/${threadId}?continuation=other`);
  expect((await provider.take(request('/api/v1/me/bootstrap')))?.response.ok).toBe(true);
  expect(fetch.mock.calls.map(([path]) => path)).toEqual(['/api/v1/auth/session/open?read=%2Fme%2Fbootstrap']);
  expect(provider.take(request(openingPath))).toBeNull();
});

const providersPlan = { user: 'reader', plans: { '/resources/providers': { at: 1, unstable: [], reads: [
  '/everything?scope=mine&kinds=provider', '/orgs/o1/tree?sort=navigation&parent_id=o1', '//elsewhere.invalid/x', '/me/bootstrap', 7] } } };

it('opens a page with its session, its shell and the reads its address asked last time in one request', async () => {
  const { fetch, provider, request } = addressedDocument('/resources/providers', providersPlan);
  expect(await (await takeDocumentSession(provider))?.response.json()).toEqual(documentSession);
  expect(fetch.mock.calls.map(([path, init]) => [path, init?.method])).toEqual([[
    '/api/v1/auth/session/open?read=%2Fme%2Fbootstrap&read=%2Feverything%3Fscope%3Dmine%26kinds%3Dprovider&read=%2Forgs%2Fo1%2Ftree%3Fsort%3Dnavigation%26parent_id%3Do1',
    'POST']]);
  expect(fetch.mock.calls[0]?.[1]).toMatchObject({ credentials: 'same-origin', headers: { 'x-orch-csrf': '1', 'x-orch-view': '/resources/providers' } });
  const list = '/api/v1/everything?scope=mine&kinds=provider';
  // Another query, or another reader, is not the read that was answered.
  expect(provider.take(request('/api/v1/everything?scope=mine&kinds=agent'))).toBeNull();
  expect(await provider.take(request(list, 'other-reader'))).toBeNull();
  const tree = '/api/v1/orgs/o1/tree?sort=navigation&parent_id=o1';
  expect(await (await provider.take(request(tree)))?.response.json()).toEqual({ path: tree });
  expect(provider.take(request(tree))).toBeNull();
  expect(await (await provider.take(request('/api/v1/me/bootstrap')))?.response.json()).toEqual({ path: '/api/v1/me/bootstrap' });
  expect(fetch).toHaveBeenCalledTimes(1);
});

it('lets the sidebar of a returning inventory start at the first content, or immediately on a change of destination', async () => {
  for (const leave of [false, true]) {
    const { provider } = addressedDocument('/resources/providers', providersPlan);
    const ready = vi.fn();
    expect(provider.afterNavigationContent).toBeDefined();
    void provider.afterNavigationContent?.then(ready);
    provider.visit('/resources/providers');
    await Promise.resolve();
    expect(ready).not.toHaveBeenCalled();
    if (leave) provider.visit('/workbench'); else provider.firstContent?.();
    await Promise.resolve();
    expect(ready).toHaveBeenCalledOnce();
    expect(provider.afterNavigationContent).toBeUndefined();
  }
  // A new browser's inventory draws from its composed answer too; an address whose reads the page chooses does not.
  expect(addressedDocument('/resources/providers').provider.afterNavigationContent).toBeDefined();
  expect(addressedDocument('/resources/providers?sort=owner').provider.afterNavigationContent).toBeUndefined();
});

it('answers each first read of a page with its own refusal and lends none once the opening is over', async () => {
  const refusal = { status: 403, code: 'authz.denied', request_id: 'read-one' };
  const { fetch, provider, request } = addressedDocument('/resources/providers', providersPlan, () => pageLines({ session: documentSession },
    { read: 1, status: 'failed', retry_after: 3, problem: refusal }, { read: 0, status: 'ready', data: { shell: true } }));
  const refused = await provider.take(request('/api/v1/everything?scope=mine&kinds=provider'));
  expect(refused?.response.status).toBe(403);
  expect(refused?.response.headers.get('retry-after')).toBe('3');
  expect(refused?.response.headers.get('x-request-id')).toBe('read-one');
  expect(await refused?.response.json()).toEqual(refusal);
  // A read the answer ended without is asked by the page itself.
  expect(await provider.take(request('/api/v1/orgs/o1/tree?sort=navigation&parent_id=o1'))).toBeNull();
  // Once the opening's reads have all been asked, an answer nobody took is not kept for a later read.
  provider.openingDone?.();
  expect(provider.take(request('/api/v1/me/bootstrap'))).toBeNull();
  expect(fetch).toHaveBeenCalledTimes(1);
});

it('asks for nothing more than the session of a browser that has none', async () => {
  const { provider, request } = addressedDocument('/resources/providers', providersPlan, () => pageLines({ session: null }));
  expect(await (await takeDocumentSession(provider))?.response.json()).toBeNull();
  expect(await provider.take(request('/api/v1/me/bootstrap'))).toBeNull();
  expect(await provider.take(request('/api/v1/everything?scope=mine&kinds=provider'))).toBeNull();
});

it('fetches the code and styles its address needed last time with the document, for the same release only', () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const open = (release: string) => {
    const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
    const kept = { user: 'reader', plans: { '/resources/machines': { at: 1, unstable: [], reads: [], release,
      files: ['assets/route-machines.js', 'assets/route-machines.css', 'assets/words/en-ab12.json', 'https://elsewhere.invalid/x.js', '../secret.js', 'assets/../secret.js'] } } };
    const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
      fetch: vi.fn(() => new Promise<Response>(() => undefined)), document, location: new URL('https://example.invalid/resources/machines'),
      AbortController, Intl, Date, TextDecoder, localStorage: { getItem: () => JSON.stringify(kept) } };
    runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: [], pages: [],
      application: { file: 'assets/application-2.js', styles: [], initializers: [] } }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
    return { scripts: [...document.querySelectorAll('link[rel="modulepreload"]')].map((link) => link.getAttribute('href')),
      styles: [...document.querySelectorAll<HTMLLinkElement>('link[rel="preload"][as="style"]')].map((link) => [link.getAttribute('href'), link.crossOrigin]),
      words: [...document.querySelectorAll<HTMLLinkElement>('link[rel="preload"][as="fetch"]')].map((link) => [link.getAttribute('href'), link.crossOrigin]) };
  };
  // A style is preloaded in the mode its stylesheet asks it (anonymous), so that it is fetched once.
  expect(open('assets/application-2.js')).toEqual({ scripts: ['/assets/initial.js', '/assets/route-machines.js', '/assets/application-2.js'],
    styles: [['/assets/route-machines.css', 'anonymous']], words: [['/assets/words/en-ab12.json', 'anonymous']] });
  // Another release names other files; its application's code is asked at once all the same.
  expect(open('assets/application-1.js')).toEqual({ scripts: ['/assets/initial.js', '/assets/application-2.js'], styles: [], words: [] });
});

it('asks for the frame words in the device language with the entry over HTTP/1.1, after the paint over h2, and none on the sign-in page', () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const open = (path: string, appearance: unknown, languages: string[], protocol = 'http/1.1') => {
    const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
    const stored: Record<string, string> = appearance === undefined ? {} : { 'orch.appearance': JSON.stringify(appearance) };
    const performance = { mark: () => undefined, getEntriesByType: () => [{ nextHopProtocol: protocol }] };
    const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
      fetch: vi.fn(() => new Promise<Response>(() => undefined)), document, location: new URL(`https://example.invalid${path}`),
      navigator: { languages }, AbortController, Intl, Date, TextDecoder, performance, localStorage: { getItem: (key: string) => stored[key] ?? null } };
    runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: [], pages: [], words: 'frame-part' },
      URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
    const words = () => [...document.querySelectorAll<HTMLLinkElement>('link[rel="preload"][as="fetch"]')].map((link) => [link.getAttribute('href'), link.crossOrigin]);
    const atOnce = words();
    window.__orchStartupReads?.painted();
    return { atOnce, painted: words() };
  };
  const zh = [['/assets/words/zh-CN-frame-part.json', 'anonymous']];
  expect(open('/resources/machines', { theme: 'dark', density: 'compact', locale: 'zh-CN' }, ['en-US'])).toEqual({ atOnce: zh, painted: zh });
  expect(open('/resources/machines', undefined, ['de-DE', 'zh-TW'])).toEqual({ atOnce: zh, painted: zh });
  expect(open('/', { locale: 'fr' }, ['en-GB']).atOnce).toEqual([['/assets/words/en-frame-part.json', 'anonymous']]);
  // The one h2 connection carries the session and the entry first; the words follow once the shell has painted.
  expect(open('/resources/machines', undefined, ['en-US'], 'h2')).toEqual({ atOnce: [], painted: [['/assets/words/en-frame-part.json', 'anonymous']] });
  expect(open('/login', undefined, ['en-US'])).toEqual({ atOnce: [], painted: [] });
});

it('asks for the application code with the entry over HTTP/1.1 and leaves an h2 connection to the session until the paint', () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const open = (protocol: string) => {
    const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
    const performance = { mark: () => undefined, getEntriesByType: () => [{ nextHopProtocol: protocol }] };
    const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
      fetch: vi.fn(() => new Promise<Response>(() => undefined)), document, location: new URL('https://example.invalid/resources/machines'),
      AbortController, Intl, Date, TextDecoder, performance, localStorage: { getItem: () => null } };
    runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: ['assets/Shell.js'],
      pages: [{ pattern: '^/resources/machines$', files: ['assets/machines.js'] }],
      application: { file: 'assets/application-2.js', styles: [], initializers: [] } }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
    const scripts = () => [...document.querySelectorAll('link[rel="modulepreload"]')].map((link) => link.getAttribute('href'));
    const atOnce = scripts();
    window.__orchStartupReads?.painted();
    return { atOnce, painted: scripts() };
  };
  // Over HTTP/1.1 a document from the network asks for the frame's and the page's code at once too, behind the application.
  expect(open('http/1.1')).toEqual({ atOnce: ['/assets/initial.js', '/assets/application-2.js', '/assets/Shell.js', '/assets/machines.js'],
    painted: ['/assets/initial.js', '/assets/application-2.js', '/assets/Shell.js', '/assets/machines.js'] });
  // A document the worker answered names no protocol: it is the browser's own, with a cache that holds the code, which
  // is asked for at once and released with the shell's paint.
  expect(open('')).toEqual({ atOnce: ['/assets/initial.js', '/assets/application-2.js'],
    painted: ['/assets/initial.js', '/assets/application-2.js', '/assets/machines.js'] });
  expect(open('h2')).toEqual({ atOnce: ['/assets/initial.js'], painted: ['/assets/initial.js', '/assets/machines.js'] });
});

it('asks for the code of a first visit before its words over HTTP/1.1, so that the six connections carry the code first', () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
    fetch: vi.fn(() => new Promise<Response>(() => undefined)), document, location: new URL('https://example.invalid/resources/machines'),
    navigator: { languages: ['en-US'] }, AbortController, Intl, Date, TextDecoder,
    performance: { mark: () => undefined, getEntriesByType: () => [{ nextHopProtocol: 'http/1.1' }] }, localStorage: { getItem: () => null } };
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js', 'assets/runtime.js'], common: ['assets/Shell.js', 'assets/Shell-entry.js'], words: 'frame',
    pages: [{ pattern: '^/resources/machines$', files: ['assets/machines.js'], words: ['machines'] }],
    application: { file: 'assets/application-2.js', styles: [], initializers: [] } }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  const asked = [...document.head.children].map((element) => element.getAttribute('href'));
  // The entry, the application, the frame, the screen; then the frame's words, then the screen's.
  expect(asked).toEqual(['/assets/initial.js', '/assets/runtime.js', '/assets/application-2.js', '/assets/Shell.js', '/assets/Shell-entry.js', '/assets/machines.js',
    '/assets/words/en-frame.json', '/assets/words/en-machines.json']);
});

it('asks for what the frame and the screen mount as they first draw with the first wave, after the screen\'s own code and words, and not on a screen of no frame', () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const open = (path: string, protocol = 'http/1.1') => {
    const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
    const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
      fetch: vi.fn(() => new Promise<Response>(() => undefined)), document, location: new URL(`https://example.invalid${path}`),
      navigator: { languages: ['en-US'] }, AbortController, Intl, Date, TextDecoder,
      performance: { mark: () => undefined, getEntriesByType: () => [{ nextHopProtocol: protocol }] }, localStorage: { getItem: () => null } };
    runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: ['assets/Shell.js'], words: 'frame', plain: ['^/register/?$'],
      first: { files: ['assets/FrameServices.js', 'assets/Sidebar.js', 'assets/Sidebar.css'], words: ['bar'] },
      pages: [{ pattern: '^/thread/[^/]+/?$', files: ['assets/thread.js'], words: ['thread'], first: { files: ['assets/Outline.js'], words: ['outline'] } },
        { pattern: '^/register/?$', files: ['assets/register.js'] }],
      application: { file: 'assets/application-2.js', styles: [], initializers: [] } }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
    const asked = () => [...document.head.children].map((element) => `${element.getAttribute('rel')}:${element.getAttribute('as') ?? ''}:${element.getAttribute('href')}`);
    const atOnce = asked();
    window.__orchStartupReads?.painted();
    return { atOnce, painted: asked() };
  };
  const thread = ['modulepreload::/assets/initial.js', 'modulepreload::/assets/application-2.js', 'modulepreload::/assets/Shell.js', 'modulepreload::/assets/thread.js',
    'preload:fetch:/assets/words/en-frame.json', 'preload:fetch:/assets/words/en-thread.json',
    'modulepreload::/assets/FrameServices.js', 'modulepreload::/assets/Sidebar.js', 'preload:style:/assets/Sidebar.css', 'modulepreload::/assets/Outline.js',
    'preload:fetch:/assets/words/en-bar.json', 'preload:fetch:/assets/words/en-outline.json'];
  // The screen's own code and words first, then the code the frame and the screen mount, then its words: stylesheets as styles, words as fetches.
  expect(open('/thread/a').atOnce).toEqual(thread);
  // Over h2 the one connection is left to the session and the entry until the shell has painted.
  expect(open('/thread/a', 'h2').atOnce).toEqual(['modulepreload::/assets/initial.js']);
  expect(open('/thread/a', 'h2').painted).toEqual(expect.arrayContaining(thread.slice(6)));
  // A screen that stands in no frame, and one of the workbench that has nothing of its own beyond the frame's.
  expect(open('/register').atOnce.filter((item) => /FrameServices|Sidebar|Outline|bar/.test(item))).toEqual([]);
  expect(open('/resources/machines').atOnce.filter((item) => /Outline|outline/.test(item))).toEqual([]);
  expect(open('/resources/machines').atOnce).toEqual(expect.arrayContaining(['modulepreload::/assets/FrameServices.js', 'preload:fetch:/assets/words/en-bar.json']));
});

it('fetches the frame, the code the landing needed last time and the build\'s landing list once the sign-in screen is here, behind everything else', async () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
  const kept = { user: 'reader', plans: { '/': { at: 1, unstable: [], reads: ['/orgs/o1/overview'], release: 'assets/application-2.js',
    files: ['assets/route-thread.js', 'assets/route-thread.css'] } } };
  const fetch = vi.fn<(path: string) => Promise<Response>>(() => new Promise<Response>(() => undefined));
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
    fetch, document, location: new URL('https://example.invalid/login'), AbortController, Intl, Date, TextDecoder, setTimeout,
    localStorage: { getItem: () => JSON.stringify(kept) } };
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: ['assets/Shell.js'],
    landing: { files: ['assets/Sidebar.js', 'assets/route-thread-2.js', 'assets/Sidebar.css'], words: ['bbb', 'ccc'] },
    pages: [{ pattern: '^/login$', files: ['assets/login.js'] }], application: { file: 'assets/application-2.js', styles: [], initializers: [] } },
    URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  const scripts = () => [...document.querySelectorAll('link[rel="modulepreload"]')].map((link) => link.getAttribute('href'));
  expect(scripts()).not.toContain('/assets/Shell.js');
  expect(scripts()).not.toContain('/assets/route-thread.js');
  // The first draw of the sign-in page asks for none of it: the screen's own code has the connections until it is here.
  window.__orchStartupReads?.painted();
  expect(scripts()).not.toContain('/assets/Shell.js');
  (window as { __orchSignInReady?: () => void }).__orchSignInReady?.();
  await vi.waitFor(() => expect(scripts()).toContain('/assets/Shell.js'));
  // This browser's kept files come first, then the frame, then the build's list in its order, then its words, all at low priority.
  expect(scripts().slice(-4)).toEqual(['/assets/route-thread.js', '/assets/Shell.js', '/assets/Sidebar.js', '/assets/route-thread-2.js']);
  expect(document.querySelector('link[rel="preload"][as="style"][href="/assets/route-thread.css"]')).not.toBeNull();
  expect([...document.querySelectorAll<HTMLLinkElement>('link[rel="preload"][as="fetch"]')].map((link) => [link.getAttribute('href'), link.getAttribute('crossorigin'), link.fetchPriority])).toEqual([
    ['/assets/words/en-bbb.json', 'anonymous', 'low'], ['/assets/words/en-ccc.json', 'anonymous', 'low']]);
  // The sign-in page reads nothing of the landing before the person has signed in.
  expect(fetch.mock.calls.map(([path]) => path)).toEqual(['/api/v1/auth/session']);
});

it('keeps a page on its shell alone when the device kept nothing for its address', () => {
  const { fetch } = addressedDocument('/settings/profile', providersPlan);
  expect(fetch.mock.calls.map(([path]) => path)).toEqual(['/api/v1/auth/session/open?read=%2Fme%2Fbootstrap']);
});

it('asks a resource list or a resource with its session in a browser that never opened it, as the page asks it with nothing chosen', async () => {
  const asked = (address: string, kept: unknown = null) => {
    const call = addressedDocument(address, kept).fetch.mock.calls[0]?.[0] ?? '';
    return new URLSearchParams(call.slice(call.indexOf('?') + 1)).getAll('read');
  };
  const list = (kind: string) => ['/me/bootstrap', `/everything?scope=mine&parent=resources&kinds=${kind}&resource_rows=true&resource_view=usable&sort=name&direction=asc&limit=50`];
  // The rows of Providers and Agents name their agent program: its read goes with them (5a91caecfe).
  expect(asked('/resources/providers')).toEqual([...list('provider'), '/harness-kinds']);
  expect(asked('/resources/machines/')).toEqual(list('machine'));
  expect(asked('/resources/mcp')).toEqual(list('mcp_server'));
  const id = '01a21e23-2f5d-7239-b6ed-099a0c36549e';
  expect(asked(`/resources/providers/${id}`)).toEqual(['/me/bootstrap', `/providers/${id}`]);
  expect(asked(`/resources/environments/${id}`)).toEqual(['/me/bootstrap', `/environments/${id}/sync`]);
  // An address that chooses its own view, a device that kept the address's reads, and a page with no reads of its own.
  expect(asked('/resources/providers?sort=owner')).toEqual(['/me/bootstrap']);
  expect(asked('/resources/providers', providersPlan)).toEqual(['/me/bootstrap', '/everything?scope=mine&kinds=provider', '/orgs/o1/tree?sort=navigation&parent_id=o1']);
  expect(asked('/resources/providers/not-an-id')).toEqual(['/me/bootstrap']);
  expect(asked('/settings/profile')).toEqual(['/me/bootstrap']);
  // The page takes the answer as its own read of that address.
  const { provider, request } = addressedDocument('/resources/machines');
  expect(await (await takeDocumentSession(provider))?.response.json()).toEqual(documentSession);
  const read = list('machine')[1] ?? '';
  expect(await (await provider.take(request(`/api/v1${read}`)))?.response.json()).toEqual({ path: `/api/v1${read}` });
});

it('asks the application\'s own address for its landing with the session, and the landing conversation\'s code and words as the answer names it', async () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const landed = '01a23685-e6ec-75b1-85bb-d812411d02bc';
  const ready = { shell: { person: { id: 'reader' } }, thread_id: landed, thread: { status: 'ready', data: { sync: {} } } };
  const open = (address: string, stored: Record<string, unknown>, protocol = 'http/1.1', landing: unknown = ready) => {
    const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
    const performance = { mark: () => undefined, getEntriesByType: () => [{ nextHopProtocol: protocol }] };
    const fetch = vi.fn<(path: string) => Promise<Response>>(() => Promise.resolve(pageLines({ session: documentSession }, { read: 0, status: 'ready', data: landing })));
    const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
      fetch, document, location: new URL(address, 'https://example.invalid'), navigator: { languages: ['en'] }, AbortController, Intl, Date, TextDecoder, performance,
      localStorage: { getItem: (key: string) => Object.hasOwn(stored, key) ? JSON.stringify(stored[key]) : null } };
    runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: [], words: 'frame',
      pages: [{ pattern: '^/thread/[^/]+/?$', files: ['assets/thread.js'], words: ['thread-part'] }, { pattern: '^/$', files: ['assets/home.js'], words: [] }] },
    URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
    const call = fetch.mock.calls[0]?.[0] ?? '';
    const provider = window.__orchStartupReads!;
    const shell = provider.shellRead ?? '';
    return { reads: new URLSearchParams(call.slice(call.indexOf('?') + 1)).getAll('read'), provider, shell,
      answered: async () => provider.take(new Request(`https://example.invalid/api/v1${shell}`, { headers: { Authorization: 'Bearer fixture-token' } })),
      thread: () => ({ code: document.querySelector('link[rel="modulepreload"][href="/assets/thread.js"]') !== null,
        words: document.querySelector('link[rel="preload"][as="fetch"][href="/assets/words/en-thread-part.json"]') !== null }) };
  };
  const remembered = (route: string, id = landed) => ({ 'orch.openings': { user: 'reader', plans: {} }, 'orch.reader.last-place': { node_id: id, route } });
  // A new browser, a device last in a conversation, and one last in a place that is no conversation.
  expect(open('/', {}).reads).toEqual(['/me/landing']);
  expect(open('/', remembered(`/thread/${landed}/`)).reads).toEqual([`/me/landing?thread=${landed}`]);
  expect(open('/', remembered('/org/acme', '01a21e22-ca63-73ff-9554-812b399052f4')).reads).toEqual(['/me/bootstrap']);
  // Any other address keeps the shell alone.
  expect(open('/resources/machines', {}).reads[0]).toBe('/me/bootstrap');
  expect(open('/resources/machines', {}).shell).toBe('/me/bootstrap');

  // The landing names a conversation that can be shown: its screen's code and words are asked for as the answer comes.
  const first = open('/', {});
  expect(first.shell).toBe('/me/landing');
  expect(first.thread()).toEqual({ code: false, words: false });
  expect(await (await first.answered())?.response.json()).toEqual(ready);
  expect(first.thread()).toEqual({ code: true, words: true });
  // Over h2 they wait, as the page's own code does, for the shell's paint.
  const multiplexed = open('/', {}, 'h2');
  await multiplexed.answered();
  expect(multiplexed.thread()).toEqual({ code: false, words: false });
  multiplexed.provider.painted();
  expect(multiplexed.thread()).toEqual({ code: true, words: true });
  // A landing without a conversation, or with one that cannot be read, asks for nothing more.
  for (const thread of [{ status: 'omitted' }, { status: 'failed', retry_after: null, problem: { status: 404 } }]) {
    const other = open('/', {}, 'http/1.1', { ...ready, thread });
    await other.answered();
    expect(other.thread()).toEqual({ code: false, words: false });
  }
});

it('asks for the screen\'s own words with its code, in the device language: at once over HTTP/1.1, after the paint over h2', () => {
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  const open = (path: string, protocol: string) => {
    const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
    const performance = { mark: () => undefined, getEntriesByType: () => [{ nextHopProtocol: protocol }] };
    const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
      fetch: vi.fn(() => new Promise<Response>(() => undefined)), document, location: new URL(`https://example.invalid${path}`),
      navigator: { languages: ['zh-CN'] }, AbortController, Intl, Date, TextDecoder, performance, localStorage: { getItem: () => null } };
    runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: [], words: 'frame',
      pages: [{ pattern: '^/resources/machines/?$', files: ['assets/machines.js'], words: ['machines-part'] }, { pattern: '^/login/?$', files: ['assets/login.js'], words: ['login-part'] }] },
    URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
    const words = () => [...document.querySelectorAll<HTMLLinkElement>('link[rel="preload"][as="fetch"]')].map((link) => link.getAttribute('href'));
    const atOnce = words();
    window.__orchStartupReads?.painted();
    return { atOnce, painted: words() };
  };
  const both = ['/assets/words/zh-CN-frame.json', '/assets/words/zh-CN-machines-part.json'];
  expect(open('/resources/machines', 'http/1.1')).toEqual({ atOnce: both, painted: both });
  expect(open('/resources/machines', 'h2')).toEqual({ atOnce: [], painted: both });
  // The sign-in page's words come with its own document.
  expect(open('/login', 'http/1.1')).toEqual({ atOnce: [], painted: [] });
});

it('permits only the response nonce for the inline request starter at the stock edge', () => {
  const policy = readFileSync(resolve(process.cwd(), '../deploy/nginx.conf'), 'utf8');
  expect(policy).toContain("'nonce-$request_id'");
  expect(policy).toContain("sub_filter '__ORCH_CSP_NONCE__' $request_id;");
  const script = /script-src ([^;]+)/.exec(policy)?.[1];
  expect(script).not.toContain("'unsafe-inline'");
});

const routeChunks: Record<string, BuiltChunk> = {
  'thread.js': chunk('thread.js', { isDynamicEntry: true, facadeModuleId: '/app/src/routes/thread/$threadId/index.tsx' }),
  'providers.js': chunk('providers.js', { isDynamicEntry: true, facadeModuleId: '/app/src/routes/resources/providers/index.tsx' }),
  'home.js': chunk('home.js', { isDynamicEntry: true, facadeModuleId: '/app/src/routes/index.tsx' }),
  'login.js': chunk('login.js', { isDynamicEntry: true, facadeModuleId: '/app/src/routes/login/index.tsx' }),
};

it('opens every screen but sign-in from the worker, sign-in keeping the document that carries its policy', () => {
  const screens = shellScreens(routeChunks).map((pattern) => new RegExp(pattern));
  const opened = (path: string) => screens.some((screen) => screen.test(path));
  for (const path of ['/', `/thread/${threadId}`, '/resources/providers', '/resources/providers/']) expect(opened(path)).toBe(true);
  for (const path of ['/login', '/login/', '/assets/thread.js', '/api/v1/meta', '/resources/providers/x/y']) expect(opened(path)).toBe(false);
});

it('pins the finished public document to the worker and changes both together on an update', async () => {
  const hook = shellWorkerPlugin(() => ['initial-hash', 'login-hash']).generateBundle;
  if (typeof hook !== 'object' || !('handler' in hook)) throw new Error('The finished document must be available.');
  const revisions: string[] = [];
  const starter = '<script nonce="__ORCH_CSP_NONCE__" data-orch-startup></script>';
  for (const revision of ['first release', 'second release']) {
    const document = `<html><head>${starter}</head><body>${revision}</body></html>`;
    const emitFile = vi.fn<(file: { fileName: string; source: string }) => string>(() => '');
    await hook.handler.call({ emitFile } as unknown as ThisParameterType<typeof hook.handler>, {} as Parameters<typeof hook.handler>[0],
      { 'index.html': { type: 'asset', source: document }, ...routeChunks } as unknown as Parameters<typeof hook.handler>[1], false);
    const emitted = new Map(emitFile.mock.calls.map(([file]) => [file.fileName, file]));
    const digest = createHash('sha256').update(JSON.stringify(document)).digest();
    const asset = emitted.get(`assets/shell-${digest.toString('hex')}.json`);
    const worker = emitted.get('sw.js');
    if (!asset || !worker) throw new Error('The build must emit the public document and its worker.');
    const login = emitted.get('login.html')?.source;
    expect(login).toContain('<template data-orch-login-meta><!--# include virtual="/internal/login-meta"');
    expect(login).toContain('</template>' + starter);
    expect(login).toContain('<meta name="orch-login-words" content="initial-hash login-hash">');
    expect(asset).toMatchObject({ fileName: `assets/shell-${digest.toString('hex')}.json`, source: JSON.stringify(document) });
    expect(worker.fileName).toBe('sw.js');
    expect(worker.source).toContain(`sha256-${digest.toString('base64')}`);
    expect(worker.source).toContain('/' + asset.fileName);
    expect(worker.source).toContain(JSON.stringify(shellScreens(routeChunks)));
    revisions.push(worker.source);
  }
  expect(revisions[0]).not.toBe(revisions[1]);
});

it('carries the document\'s own stylesheet in the document and in the worker\'s copy of it, and leaves the sign-in document the link it adds by script', async () => {
  const hook = shellWorkerPlugin(() => ['initial-hash']).generateBundle;
  if (typeof hook !== 'object' || !('handler' in hook)) throw new Error('The finished document must be available.');
  const style = '@layer base{*{margin:0}}';
  const starter = '<script nonce="__ORCH_CSP_NONCE__" data-orch-startup></script>';
  const document = { type: 'asset', source: `<html><head>${starter}<link rel="stylesheet" crossorigin href="/assets/initial-x.css"><link rel="stylesheet" href="/assets/ends-x.css"></head><body></body></html>` };
  const emitFile = vi.fn<(file: { fileName: string; source: string }) => string>(() => '');
  await hook.handler.call({ emitFile } as unknown as ThisParameterType<typeof hook.handler>, {} as Parameters<typeof hook.handler>[0], {
    'index.html': document, 'assets/initial-x.css': { type: 'asset', source: style }, 'assets/ends-x.css': { type: 'asset', source: 'a{}</style><script>x</script>' }, ...routeChunks,
  } as unknown as Parameters<typeof hook.handler>[1], false);
  const carried = `<html><head>${starter}<style data-orch-sheet="/assets/initial-x.css">${style}</style><link rel="stylesheet" href="/assets/ends-x.css"></head><body></body></html>`;
  const emitted = new Map(emitFile.mock.calls.map(([file]) => [file.fileName, file]));
  expect(document.source).toBe(carried);
  expect(emitted.get(`assets/shell-${createHash('sha256').update(JSON.stringify(carried)).digest('hex')}.json`)?.source).toBe(JSON.stringify(carried));
  const login = String(emitted.get('login.html')?.source);
  expect(login).not.toContain('<style data-orch-sheet="/assets/initial-x.css">');
  expect(login).toContain('<style data-orch-card-style>@layer base{*{margin:0}}');
});

function threadWorker() {
  const template = '<!doctype html><script nonce="__ORCH_CSP_NONCE__" data-orch-startup>start()</script>';
  const asset = '/assets/shell-fixture.json';
  const nonce = '00112233445566778899aabbccddeeff';
  const policy = `default-src 'self'; script-src 'self' 'nonce-${nonce}'; frame-ancestors 'none'`;
  const fetch = vi.fn<(arg: string | Request, init?: RequestInit) => Promise<Response>>((arg) => {
    if (arg !== asset) return Promise.resolve(new Response('network document'));
    return Promise.resolve(Response.json(template, { headers: { 'content-security-policy': policy, 'content-encoding': 'gzip', 'x-frame-options': 'DENY' } }));
  });
  interface FetchEvent {
    request: { url: string; mode: string; method: string };
    respondWith: (response: Promise<Response>) => void;
  }
  const listeners = new Map<string, (event: FetchEvent) => void>();
  const self = { location: new URL('https://example.invalid/sw.js'),
    addEventListener: (name: string, listener: (event: FetchEvent) => void) => listeners.set(name, listener) };
  const script = readFileSync(resolve(process.cwd(), 'public/sw.js'), 'utf8');
  runInNewContext(script.replace('const shell = null;', `const shell = ${JSON.stringify({ url: asset, integrity: 'sha256-fixture', screens: shellScreens(routeChunks) })};`),
    { self, fetch, URL, Headers, Response, crypto });
  const navigate = (path: string, method = 'GET', mode = 'navigate') => {
    let answer: Promise<Response> | undefined;
    listeners.get('fetch')?.({ request: { url: new URL(path, self.location.origin).href, mode, method }, respondWith: (value) => { answer = value; } });
    return answer;
  };
  return { navigate, fetch, asset, nonce };
}

it('opens a returning thread from the immutable public shell with a fresh document nonce', async () => {
  const { navigate, fetch, asset, nonce } = threadWorker();
  const nonces = new Set<string>();
  for (let visit = 0; visit < 2; visit++) {
    const answer = await navigate(`/thread/${threadId}`);
    expect(answer).toBeDefined();
    const policy = answer?.headers.get('content-security-policy') ?? '';
    const current = /'nonce-([a-f0-9]{32})'/.exec(policy)?.[1];
    expect(current).toBeDefined();
    expect(current).not.toBe(nonce);
    nonces.add(String(current));
    expect(await answer?.text()).toContain(`nonce="${current}"`);
    expect(answer?.headers.get('content-encoding')).toBeNull();
    expect(answer?.headers.get('x-frame-options')).toBe('DENY');
  }
  expect(nonces.size).toBe(2);
  expect(fetch.mock.calls.map(([url]) => url)).toEqual([asset, asset]);
  expect(fetch.mock.calls[0]?.[1]).toMatchObject({ cache: 'force-cache', credentials: 'omit', integrity: 'sha256-fixture' });
  // Every other screen opens from the same document, with its own nonce.
  for (const path of ['/', '/resources/providers']) {
    const answer = await navigate(path);
    expect(answer?.headers.get('content-type')).toBe('text/html; charset=utf-8');
    expect(await answer?.text()).not.toContain('__ORCH_CSP_NONCE__');
  }
  for (const path of ['/login', '/api/v1/auth/session', '/assets/thread.js', 'https://other.invalid/thread/' + threadId]) expect(navigate(path)).toBeUndefined();
  expect(navigate(`/thread/${threadId}`, 'POST')).toBeUndefined();
  expect(navigate(`/thread/${threadId}`, 'GET', 'cors')).toBeUndefined();
});

it('uses normal navigation when the release shell or its edge policy is unavailable', async () => {
  const { navigate, fetch } = threadWorker();
  for (const asset of [Response.json('missing the document policy'), new Response('missing', { status: 404 })]) {
    fetch.mockResolvedValueOnce(asset);
    expect(await (await navigate(`/thread/${threadId}`))?.text()).toBe('network document');
  }
});

it('takes the public sign-in policy from its document once without lending it to a signed-in reader', async () => {
  const document = new DOMParser().parseFromString('<html><head><template data-orch-login-meta></template></head></html>', 'text/html');
  const template = document.querySelector('template')!;
  const policy = { name: 'A & B <team>', local_login: false, may_create_org: false, needs_setup: false };
  template.content.textContent = JSON.stringify(policy);
  const fetch = vi.fn<(path: string) => Promise<Response>>().mockResolvedValue(Response.json(null));
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = {
    fetch, document, location: new URL('https://example.invalid/login/?redirect=%2Fsettings'), AbortController, Intl,
  };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: [], common: [], pages: [] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  const request = new Request('https://example.invalid/api/v1/meta');
  const provider = window.__orchStartupReads!;
  expect(await provider.take(new Request(request, { headers: { Authorization: 'Bearer fixture' } }))).toBeNull();
  expect(await (await provider.take(request))?.response.json()).toEqual(policy);
  expect(await provider.take(request)).toBeNull();
  expect(fetch.mock.calls.map(([path]) => path)).toEqual(['/api/v1/auth/session']);
});

it('starts loading the sign-in form and its styles with the document and the workbench only after the form has painted', async () => {
  const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
  const fetch = vi.fn().mockResolvedValue(Response.json({ code: 'auth.required' }, { status: 401 }));
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = { fetch, document, location: new URL('https://example.invalid/login'), AbortController, Intl, Date, setTimeout };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: ['assets/Shell.js'],
    application: { file: 'assets/app.js', styles: ['assets/app.css'], initializers: [] },
    pages: [{ pattern: '^/login$', files: ['assets/login.js'] }] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  expect(document.querySelector('link[rel=modulepreload][href="/assets/login.js"]')).not.toBeNull();
  expect(document.querySelector('link[rel=modulepreload][href="/assets/app.js"]')).not.toBeNull();
  expect(document.querySelector('link[rel=preload][as=style][href="/assets/app.css"]')).not.toBeNull();
  // Nothing of the workbench competes with the form's own code.
  expect(document.querySelector('link[href="/assets/Shell.js"]')).toBeNull();
  window.__orchStartupReads?.painted();
  expect(document.querySelector('link[href="/assets/Shell.js"]')).toBeNull();
  (window as { __orchSignInReady?: () => void }).__orchSignInReady?.();
  await vi.waitFor(() => expect(document.querySelector('link[href="/assets/Shell.js"]')).not.toBeNull());
  // Signing in lands in the workbench: its frame comes while the person types, behind everything the form asked for.
  expect(document.querySelector<HTMLLinkElement>('link[rel=modulepreload][href="/assets/Shell.js"]')?.fetchPriority).toBe('low');
  expect(fetch).toHaveBeenCalledTimes(1);
});

it('asks what signing in lands on from the document, behind the application\'s own file, without the screen being here', async () => {
  const document = new DOMParser().parseFromString('<html><head></head><body></body></html>', 'text/html');
  const fetch = vi.fn().mockResolvedValue(Response.json({ code: 'auth.required' }, { status: 401 }));
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = { fetch, document, location: new URL('https://example.invalid/login'), AbortController, Intl, Date, setTimeout };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: ['assets/initial.js'], common: ['assets/Shell.js'],
    landing: { files: ['assets/Thread.js'], words: ['thread'] },
    application: { file: 'assets/app.js', styles: [], initializers: [] }, pages: [{ pattern: '^/login$', files: [] }] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  const hrefs = () => [...document.querySelectorAll('link')].map((link) => link.getAttribute('href'));
  // The application's own file is asked at once; what follows it waits for the browser to be idle, and is asked at low priority.
  expect(hrefs()).toContain('/assets/app.js');
  expect(hrefs()).not.toContain('/assets/Thread.js');
  await vi.waitFor(() => expect(hrefs()).toContain('/assets/Thread.js'));
  expect(hrefs()).toContain('/assets/words/en-thread.json');
  expect(hrefs().indexOf('/assets/app.js')).toBeLessThan(hrefs().indexOf('/assets/Thread.js'));
  expect(document.querySelector<HTMLLinkElement>('link[href="/assets/Thread.js"]')?.fetchPriority).toBe('low');
  expect(document.querySelector<HTMLLinkElement>('link[href="/assets/app.js"]')?.fetchPriority).not.toBe('low');
});

/** The sign-in document as the build writes it, with the templates the starter draws from. */
function cardDocument(policy: Record<string, unknown>): { window: { __orchStartupReads?: HtmlReads; __orchCard?: (script: Element | null) => void } & Record<string, unknown>; document: Document } {
  const document = new DOMParser().parseFromString(`<html><head><template data-orch-login-meta></template></head><body><div id="root"></div>
    <template data-orch-card="en" data-title="Sign in"><div class="page"><main><h1 data-orch-name></h1><form><input autocomplete="username"><input autocomplete="current-password"><a>Forgot</a><button type="submit">Sign in</button></form><footer data-orch-foot></footer></main></div></template>
    <template data-orch-foot="en:open"><p>open</p></template>
    <template data-orch-band="en:info"><div class="band" data-tone="info"><p></p></div></template>
    <template data-orch-band="en:warning"><div class="band" data-tone="warning"><p></p></div></template>
    <template data-orch-band="en:address"><div class="band" data-tone="address"><p>moved</p><a href="/">Open</a></div></template>
    <template data-orch-check="en:box"><div data-reserve="box"></div></template>
    <template data-orch-check="en:unseen"><div data-reserve="unseen"></div></template></body></html>`, 'text/html');
  document.querySelector<HTMLTemplateElement>('template[data-orch-login-meta]')!.content.textContent = JSON.stringify({ name: 'Acme', version: '1.0', registration_mode: 'open', locales: ['en'],
    local_login: true, needs_setup: false, may_create_org: false, identity_providers: [], ...policy });
  const window: { __orchStartupReads?: HtmlReads; __orchCard?: (script: Element | null) => void } & Record<string, unknown> = {
    fetch: vi.fn().mockResolvedValue(Response.json(null)), document, location: new URL('https://acme.example/login'), AbortController, Intl, Date, setTimeout };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: [], common: [], pages: [{ pattern: '^/login$', files: [] }] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  return { window, document };
}

it('draws the sign-in card for every installation that offers the name and password form, and holds the room of what the policy adds above the button', () => {
  // The plain form, then each thing a policy adds: none of them takes the card away.
  const variants: [string, Record<string, unknown>][] = [
    ['plain', {}],
    ['a provider\'s button', { identity_providers: [{ key: 'acme', name: 'Acme SSO', auto_register: false }] }],
    ['a mail code', { mail: true, email_code_login: true }],
    ['a human check in a box', { human_check: { provider: 'turnstile', mode: 'checkbox', acts: ['sign_in'], site_key: 'k', alternate_host: false, wait_secs: 8 } }],
    ['a human check unseen', { human_check: { provider: 'hcaptcha', mode: 'invisible', acts: ['sign_in'], site_key: 'k', alternate_host: false, wait_secs: 8 } }],
    ['a banner', { banner: { level: 'warning', text: 'Maintenance at six', until: null } }],
  ];
  for (const [name, policy] of variants) {
    const { window, document } = cardDocument(policy);
    window.__orchCard?.(null);
    const card = document.querySelector('[data-orch-static-card]');
    expect(card, name).not.toBeNull();
    expect(card?.querySelector('input[autocomplete=username]'), name).not.toBeNull();
    expect(card?.querySelector('[data-orch-name]')?.textContent, name).toBe('Acme');
    const form = card!.querySelector('form')!;
    const reserve = form.querySelector('[data-reserve]');
    // Between the fields and the button, where the application draws the check.
    if (name.startsWith('a human check')) expect(reserve?.nextElementSibling?.tagName, name).toBe('BUTTON');
    else expect(reserve, name).toBeNull();
    const band = card!.querySelector('.band');
    // Above the page, where the frame draws the administrators' words.
    if (name === 'a banner') { expect(band?.textContent).toBe('Maintenance at six'); expect(band?.getAttribute('data-tone')).toBe('warning'); expect(band?.nextElementSibling?.tagName).toBe('MAIN'); }
    else expect(band, name).toBeNull();
  }
  // Where the form is not offered, or the system needs setting up, the application draws its own.
  for (const policy of [{ local_login: false }, { needs_setup: true }]) {
    const { window, document } = cardDocument(policy);
    window.__orchCard?.(null);
    expect(document.querySelector('[data-orch-static-card]')).toBeNull();
  }
});

it('draws the notice of a changed public address above the card, once, at an address that is none of the installation\'s', () => {
  const { window, document } = cardDocument({ public_url: 'https://orch.example/', public_address_revision: 2, alternate_urls: [] });
  window.__orchCard?.(null);
  const band = document.querySelector('[data-orch-static-card] .band');
  expect(band?.getAttribute('data-tone')).toBe('address');
  expect(band?.querySelector('a')?.getAttribute('href')).toBe('https://orch.example/');
  const same = cardDocument({ public_url: 'https://acme.example/', public_address_revision: 2, alternate_urls: [] });
  same.window.__orchCard?.(null);
  expect(same.document.querySelector('[data-orch-static-card] .band')).toBeNull();
});

it('preloads the frame without transferring another reader\'s whole English catalogue', () => {
  const bundle = {
    'assets/initial-aaa.js': chunk('assets/initial-aaa.js', { name: 'initial' }),
    'assets/shell-bbb.js': chunk('assets/shell-bbb.js', { name: 'shell', facadeModuleId: '/work/frontend/src/shell/Shell.tsx' }),
    'assets/en-ccc.js': chunk('assets/en-ccc.js', { name: 'en', facadeModuleId: '/work/frontend/src/i18n/en.json' }),
    'assets/zh-CN-ddd.js': chunk('assets/zh-CN-ddd.js', { name: 'zh-CN', facadeModuleId: '/work/frontend/src/i18n/zh-CN.json' }),
    'assets/Thread-eee.js': chunk('assets/Thread-eee.js', { name: 'Thread', facadeModuleId: '/work/frontend/src/features/thread/Thread.tsx' }),
    'assets/inter-fff.woff2': { type: 'asset', fileName: 'assets/inter-fff.woff2' },
  };
  expect(firstWaveFiles(bundle)).toEqual(['assets/shell-bbb.js']);
});

it('asks both sign-in vocabularies with the document, in the selected device language, with matching fetch credentials', () => {
  const document = new DOMParser().parseFromString('<html><head><meta name="orch-login-words" content="frame form"></head><body></body></html>', 'text/html');
  const window: { __orchStartupReads?: HtmlReads } & Record<string, unknown> = { fetch: vi.fn(() => new Promise<Response>(() => undefined)), document,
    location: new URL('https://example.invalid/login'), AbortController, Intl, Date, setTimeout, localStorage: { getItem: () => JSON.stringify({ locale: 'zh-CN' }) } };
  const source = readFileSync(resolve(process.cwd(), 'src/shell/startup.inline.js'), 'utf8');
  runInNewContext(`${source}(window,plan);`, { window, plan: { entry: [], common: [], pages: [{ pattern: '^/login$', files: [] }] }, URL, Request, Response, Headers, AbortController, Promise, Date, Intl });
  expect([...document.querySelectorAll('link[as=fetch]')].map((link) => [link.getAttribute('rel'), link.getAttribute('as'), link.getAttribute('crossorigin'), link.getAttribute('href')])).toEqual([
    ['preload', 'fetch', 'anonymous', '/assets/words/zh-CN-frame.json'],
    ['preload', 'fetch', 'anonymous', '/assets/words/zh-CN-form.json'],
  ]);
});

it('keeps feature words outside the first vocabulary and gives both languages the same parts', { timeout: 120_000 }, async () => {
  const plan = await vocabularyPlan(process.cwd());
  const initial = plan.parts.get('initial');
  expect(initial).toBeDefined();
  expect(initial?.keys.has('common.cancel')).toBe(true);
  expect(initial?.keys.has('settings.interface.reading.title')).toBe(false);
  const feature = plan.moduleParts.get('routes/settings/interface/index.tsx');
  expect(feature).toBeDefined();
  expect(plan.parts.get(feature ?? '')?.keys.has('settings.interface.reading.title')).toBe(true);
  // The emitted language pair shares an immutable address; the shell can derive the URL without a loader per feature.
  expect(feature).toBe(createHash('sha256').update(JSON.stringify(plan.parts.get(feature ?? '')?.words)).digest('hex').slice(0, 16));
  for (const part of plan.parts.values()) expect(Object.keys(part.words.en)).toEqual(Object.keys(part.words['zh-CN']));
});

it('ships the words of keys built from a head inside a name and of keys kept in a table of names', { timeout: 120_000 }, async () => {
  const plan = await vocabularyPlan(process.cwd());
  const parts = [...plan.parts.values()];
  const shipped = (key: string) => parts.some((part) => part.keys.has(key) || [...part.keys].some((held) => held.startsWith(`${key}_`)));
  // `profile.page.audience_${value}`: the head ends inside the last name.
  for (const audience of ['system', 'orgs', 'private']) expect(shipped(`profile.page.audience_${audience}`), audience).toBe(true);
  // A failure's own sentence is reached through the table of the names failures go by.
  const aliases = JSON.parse(readFileSync('src/i18n/error-aliases.json', 'utf8')) as Record<string, string>;
  expect(Object.values(aliases).filter((key) => !shipped(key))).toEqual([]);
  // The table is read where every failure is put into words, so its sentences come with the first vocabulary.
  expect(plan.parts.get('initial')?.keys.has(aliases.context_overflow ?? '')).toBe(true);
});

it('gives the frame and each lazily loaded part only the words of the code it loads, not those of every screen a route names', { timeout: 120_000 }, async () => {
  const plan = await vocabularyPlan(process.cwd());
  const keys = (module: string) => [...plan.parts.get(plan.moduleParts.get(module) ?? '')?.keys ?? []];
  // The frame names every screen by its route; a screen's own words come with that screen, when it is shown.
  expect(plan.moduleParts.get('shell/Shell.tsx')).toBeUndefined();
  // Neither the finder nor the left bar, both loaded beside every page, holds the words of a conversation's queue or markers.
  const conversation = (key: string) => key.startsWith('composer.queue.') || key.startsWith('timeline.marker.');
  for (const part of ['features/finder/Finder.tsx', 'features/navigation/Sidebar.tsx']) {
    expect(keys(part).length).toBeGreaterThan(0);
    expect(keys(part).filter(conversation)).toEqual([]);
  }
  // The conversation's own screen still has them.
  expect(keys('routes/thread/$threadId/index.tsx').filter(conversation).length).toBeGreaterThan(100);
});

it('draws with a stylesheet that the document carries without asking for its file', async () => {
  document.head.innerHTML = '<style data-orch-sheet="/assets/application.css">.copy{color:red}</style>';
  const reads = { scriptsReady: Promise.resolve(), sheetsReady: Promise.resolve(), application: { file: 'assets/application.js', styles: ['assets/application.css'], initializers: [] } };
  (window as unknown as { __orchStartupReads?: unknown }).__orchStartupReads = reads;
  try {
    const { loadApplication } = await import('@/shell/applicationCode');
    // The import of the built file is outside this unit; the sheet is what is looked at.
    await Promise.race([loadApplication().catch(() => undefined), new Promise((resolve) => setTimeout(resolve, 200))]);
    // Nothing is fetched for it: its link is switched off, and only names the file for the preload of a screen's code, which
    // compares the address a link resolves to.
    const links = [...document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')];
    expect(links.map((link) => [new URL(link.href).pathname, link.hasAttribute('disabled')])).toEqual([['/assets/application.css', true]]);
  } finally {
    delete (window as unknown as { __orchStartupReads?: unknown }).__orchStartupReads;
    document.head.innerHTML = '';
  }
});

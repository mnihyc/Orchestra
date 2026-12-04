/** The release's built files carry their brotli, and the shipped edge sends exactly those, typed as the files they hold. */
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { brotliDecompressSync } from 'node:zlib';
import { afterEach, expect, it } from 'vitest';

import { BEST_LEVEL_BYTES, brotliLevel, precompress, PRECOMPRESSED } from '../../build/precompress';

const made: string[] = [];
afterEach(() => { for (const directory of made.splice(0)) rmSync(directory, { recursive: true, force: true }); });

it('writes the brotli of every script, style, word list, picture and module beside it, and of nothing else', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'orch-precompress-'));
  made.push(directory);
  mkdirSync(join(directory, 'words'));
  const text = (name: string) => `/* ${name} */ ${'export const words = "a page of words";\n'.repeat(200)}`;
  const files: Record<string, string | Uint8Array> = {
    'application-a1.js': text('application'), 'worker-b2.mjs': text('worker'), 'initial-c3.css': text('style'),
    'words/en-d4.json': JSON.stringify({ common: { save: 'Save' } }), 'icon-e5.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
    'typeset-f6.wasm': new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]), 'photo-g7.png': new Uint8Array([137, 80, 78, 71]), 'notes-h8.md': '# notes',
  };
  for (const [name, content] of Object.entries(files)) writeFileSync(join(directory, name), content);
  const result = await precompress(directory);
  const compressible = Object.keys(files).filter((name) => PRECOMPRESSED.test(name));
  expect(compressible).toEqual(['application-a1.js', 'worker-b2.mjs', 'initial-c3.css', 'words/en-d4.json', 'icon-e5.svg', 'typeset-f6.wasm']);
  expect(result.files).toBe(compressible.length);
  for (const name of Object.keys(files)) {
    const packed = join(directory, `${name}.br`);
    expect(existsSync(packed), name).toBe(compressible.includes(name));
    if (existsSync(packed)) expect(brotliDecompressSync(readFileSync(packed)).equals(readFileSync(join(directory, name)))).toBe(true);
  }
  // A script of words compresses to a small part of itself.
  expect(readFileSync(join(directory, 'application-a1.js.br')).byteLength).toBeLessThan(readFileSync(join(directory, 'application-a1.js')).byteLength / 10);
  // Done again over a finished build, it makes no brotli of a brotli.
  await precompress(directory);
  expect(readdirSync(directory).filter((name) => name.endsWith('.br.br'))).toEqual([]);
});

it('compresses at brotli\'s best level but for the one very large module, which takes a fast level', () => {
  expect(brotliLevel(2_100_000)).toBe(11);
  expect(brotliLevel(BEST_LEVEL_BYTES)).toBe(11);
  expect(brotliLevel(28_563_612)).toBeLessThan(11);
});

it('sends a built file in brotli only for the types the build compresses, each typed as the file it holds', () => {
  const edge = readFileSync(resolve(process.cwd(), '../deploy/nginx.conf'), 'utf8');
  // The suffix the edge asks the disk for: `.br` for a browser that takes brotli and a file of a type below.
  const map = /map "\$http_accept_encoding\|\$uri" \$orch_brotli \{([^}]*)\}/.exec(edge)?.[1];
  expect(map).toBeDefined();
  const mapped = /\\\.\(\?:([a-z?|]+)\)\$" "\.br";/.exec(map ?? '')?.[1];
  const built = /\\\.\(\?:([a-z?|]+)\)\$/.exec(PRECOMPRESSED.source)?.[1];
  expect(mapped).toBe(built);
  const accepts = (header: string, uri: string) => {
    const rule = /"(~\*)?([^"]+)" "\.br";/.exec(map ?? '');
    return new RegExp(rule?.[2] ?? '$^', rule?.[1] === undefined ? '' : 'i').test(`${header}|${uri}`);
  };
  expect(accepts('gzip, deflate, br, zstd', '/assets/application-a1.js')).toBe(true);
  expect(accepts('br', '/assets/words/en-d4.json')).toBe(true);
  expect(accepts('gzip, deflate', '/assets/application-a1.js')).toBe(false);
  expect(accepts('gzip, brotli-like', '/assets/application-a1.js')).toBe(false);
  expect(accepts('gzip, deflate, br', '/assets/photo-g7.png')).toBe(false);
  expect(accepts('gzip, deflate, br', '/resources/providers')).toBe(false);
  // Every compressed type is typed as its file, internally only, and never compressed again.
  const typed = new Map([...edge.matchAll(/location ~ \^\/assets\/\.\+\\\.([a-z?]+)\\\.br\$ \{\n([\s\S]*?)\n\s*\}/g)].map((match) => [match[1], match[2] ?? '']));
  expect([...typed.keys()].sort()).toEqual((built ?? '').split('|').sort());
  for (const [extension, block] of typed) {
    expect(block, extension).toContain('internal;');
    expect(block, extension).toContain('types { }');
    expect(block, extension).toMatch(/default_type [a-z]+\/[a-z+]+;/);
    expect(block, extension).toContain('gzip off;');
  }
});

/** Each built file of a compressible type gets its brotli beside it (`x.js.br`), made once with the release at brotli's best
 * level: the shipped edge answers a browser that takes brotli with it (`deploy/nginx.conf`), a fifth to a third smaller than
 * the gzip the edge makes on the way for every other browser, and with no compression work per request. */
import { availableParallelism } from 'node:os';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { brotliCompress, constants } from 'node:zlib';
import type { Plugin } from 'vite';

/** The built files the edge sends in brotli: the types it otherwise compresses on the way (`gzip_types`), and nothing else. */
export const PRECOMPRESSED = /\.(?:m?js|css|json|svg|wasm)$/;
/**
 * Brotli's best level takes one and a half to two and a half seconds a megabyte, on threads of their own. A file above this
 * (today only the document typesetter's WebAssembly, 28 MB, which would take over a minute; every other file is under
 * 3 MB) takes a fast level instead, which still makes it a fifth smaller than the edge's gzip (a third at the best level)
 * in well under a second.
 */
export const BEST_LEVEL_BYTES = 8 * 1024 * 1024;
const FAST_LEVEL = 5;

const compress = promisify(brotliCompress);

/** The brotli level a file of this size is compressed at. */
export function brotliLevel(bytes: number): number {
  return bytes > BEST_LEVEL_BYTES ? FAST_LEVEL : constants.BROTLI_MAX_QUALITY;
}

/** The brotli of one file's bytes, at the level its size allows. */
export function brotliOf(bytes: Uint8Array): Promise<Buffer> {
  return compress(bytes, { params: { [constants.BROTLI_PARAM_QUALITY]: brotliLevel(bytes.byteLength), [constants.BROTLI_PARAM_SIZE_HINT]: bytes.byteLength } });
}

/** Writes the brotli of every compressible file below `directory`, a few at a time; answers what it wrote. */
export async function precompress(directory: string): Promise<{ files: number; bytes: number; compressed: number }> {
  const entries = await readdir(directory, { recursive: true, withFileTypes: true });
  const files = entries.filter((entry) => entry.isFile() && PRECOMPRESSED.test(entry.name)).map((entry) => join(entry.parentPath, entry.name));
  const total = { files: 0, bytes: 0, compressed: 0 };
  let next = 0;
  const worker = async () => {
    for (let file = files[next++]; file !== undefined; file = files[next++]) {
      const bytes = await readFile(file);
      const packed = await brotliOf(bytes);
      await writeFile(`${file}.br`, packed);
      total.files += 1; total.bytes += bytes.byteLength; total.compressed += packed.byteLength;
    }
  };
  await Promise.all(Array.from({ length: Math.max(1, Math.min(files.length, availableParallelism())) }, worker));
  return total;
}

/** After the release's files are written: the brotli of each file under `assets/`. */
export function precompressPlugin(): Plugin {
  let output = '';
  return {
    name: 'precompress',
    apply: 'build',
    enforce: 'post',
    configResolved(config) { output = resolve(config.root, config.build.outDir); },
    async writeBundle() {
      const made = await precompress(join(output, 'assets'));
      this.warn(`Brotli beside ${made.files} built files: ${made.bytes} bytes, ${made.compressed} compressed.`);
    },
  };
}

/** The frame's code and the reads an address starts, fetched as the document's plan names them (it stays after the document's reads are done, so that a
 * page that signed in finds the frame in the same way): the build says which chunk holds them and
 * what the small file that only starts and re-exports them (`frameEntry.ts`) would do, and that file is never asked for
 * (`build/first-wave.ts`). Without that plan (the development server, a build that did not keep the shape) it is the module itself. */
import { startupPlan } from '@/api/htmlReads';
import { applicationInitialization } from './applicationInitialization';
import type * as Frame from './frameEntry';

type FrameModule = typeof Frame;

const startFrame = applicationInitialization((href) => import(/* @vite-ignore */ href));

/** The frame's exports by the names the application uses, from the module under the names the build gave them. */
export function frameFrom(module: Record<string, unknown>, exports: Readonly<Record<string, string>>): FrameModule {
  const named = (name: keyof FrameModule): unknown => module[exports[name] ?? name];
  return { Shell: named('Shell'), startAddressedPageReads: named('startAddressedPageReads'), preloadFrameParts: named('preloadFrameParts') } as FrameModule;
}

export async function loadFrameCode(): Promise<FrameModule> {
  const frame = startupPlan()?.frame;
  if (frame === undefined) return import('./frameEntry');
  const url = new URL(`/${frame.file}`, location.href);
  if (url.origin !== location.origin) throw new Error('Application files must belong to this page.');
  return frameFrom(await startFrame(url.href, frame.initializers) as Record<string, unknown>, frame.exports);
}

/** The sentence of a prepared source ends with its folder where the server recorded one, and is whole without it. */
import { expect, it } from 'vitest';

import { markerSentence } from '@/features/timeline/items/Marker';
import type { MarkerPayload } from '@/generated/api-types';
import { i18n } from '@/i18n';

const ADA = { id: 'ada', display_name: 'Ada', redacted: false } as never;
const prepared = (directory: string): MarkerPayload => ({ marker: 'source_prepared', data: { by: ADA, directory, branch: null, head: null, job_id: 'job-1' } });

it('names the folder when there is one and drops the clause when there is none', () => {
  expect(markerSentence(prepared('repo'), i18n.t, { locale: 'en' })).toMatch(/prepared the source in repo$/u);
  expect(markerSentence(prepared(''), i18n.t, { locale: 'en' })).toMatch(/prepared the source$/u);
});

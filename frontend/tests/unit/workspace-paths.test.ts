/** A copied answer names a workspace file by its path, not by the product's address of it. */
import { expect, it } from 'vitest';
import { workspacePathsIn } from '@/features/timeline/workspacePaths';
import { itemText } from '@/features/timeline/ItemActions';
import { agentMessage } from '../doubles/thread-rows';

const ENV = '01a240b4-6a2e-7d80-a111-0123456789ab';

it('writes a file link as the file’s workspace path', () => {
  const text = `Wrote [walk4-demo/titlecase.js](/environments/${ENV}/files/walk4-demo/titlecase.js) and [the test](/environments/${ENV}/files/walk4-demo/titlecase.test.js#line=12).`;
  expect(workspacePathsIn(text)).toBe('Wrote `walk4-demo/titlecase.js` and `walk4-demo/titlecase.test.js:12`.');
});

it('leaves other links, images and plain words as written', () => {
  const text = `See [docs](https://example.com/a) and ![pic](/environments/${ENV}/files/a.png) and [x](/doc/${ENV}) and nothing else.`;
  expect(workspacePathsIn(text)).toBe(text);
});

it('is what an answer copies', () => {
  const item = agentMessage('a', `Done: [slugify.js](/environments/${ENV}/files/walk4-demo/slugify.js)`, { turn: 't' });
  expect(itemText(item)).toBe('Done: `walk4-demo/slugify.js`');
});

/** One function says whether a path is the product's own: `.orch` at the workspace's top. */
import { expect, it } from 'vitest';
import { isOrchOwn } from '@/features/inspector/orchOwn';

it.each(['.orch', '.orch/plans/plan-a.md', './.orch/attachments/red.png', '.orch/memory/x'])('says %s is the product’s own', (path) => {
  expect(isOrchOwn(path)).toBe(true);
});

it.each(['walk4-demo/titlecase.js', 'web/.orch/notes.md', '.orch_ignore', '.orchestra/x', 'orch/plans/a.md', '/work/env1/.orch/plans/a.md', ''])('says %s is the work’s', (path) => {
  expect(isOrchOwn(path)).toBe(false);
});

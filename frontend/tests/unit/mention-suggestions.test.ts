/** The file picker offers the thread's changed files, newest first, then the files open in tabs, before anything is typed. */
import { expect, it } from 'vitest';
import { suggestedFiles } from '@/features/composer/mentionSuggestions';
import { change, fileChange } from '../doubles/thread-rows';

const edit = (id: string, at: string, ...paths: string[]) => fileChange(id, { at, changes: paths.map((path) => change(path, '+a', { change: 'add' })) });

it('lists changed files newest first, then opened ones, each once', () => {
  const items = [edit('a', '2026-12-04T10:00:00Z', 'src/old.ts'), edit('b', '2026-12-04T11:00:00Z', 'src/new.ts', 'src/old.ts')];
  expect(suggestedFiles(items, ['README.md', 'src/new.ts'])).toEqual([
    { path: 'src/new.ts', why: 'changed' }, { path: 'src/old.ts', why: 'changed' }, { path: 'README.md', why: 'opened' },
  ]);
});

it('leaves out the product’s own files and deleted ones', () => {
  const gone = fileChange('c', { at: '2026-12-04T12:00:00Z', changes: [change('src/gone.ts', '-a', { change: 'delete' })] });
  const items = [edit('a', '2026-12-04T10:00:00Z', '.orch/plans/plan-a.md', 'src/kept.ts'), gone];
  expect(suggestedFiles(items, ['.orch/attachments/red.png'])).toEqual([{ path: 'src/kept.ts', why: 'changed' }]);
});

it('is empty where nothing was changed or opened', () => {
  expect(suggestedFiles([], [])).toEqual([]);
});

it('puts the later edit first where two were made in the same moment', () => {
  const first = { ...edit('a', '2026-12-04T10:00:00Z', 'src/one.ts'), seq_updated: 1 }, second = { ...edit('b', '2026-12-04T10:00:00Z', 'src/two.ts'), seq_updated: 2 };
  expect(suggestedFiles([first, second], []).map((one) => one.path)).toEqual(['src/two.ts', 'src/one.ts']);
});

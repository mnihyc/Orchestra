/** A wake names its task: the state word a program puts before it is not part of the name. */
import { expect, it } from 'vitest';
import { backgroundName, wakeCauses } from '@/features/running/backgroundWake';
import { i18n } from '@/i18n';

const t = i18n.t.bind(i18n);

it('leaves the state word out of the name', () => {
  expect(backgroundName({ kind: 'command', label: 'Running Run slugify test suite with node --test' }, t)).toBe('Run slugify test suite with node --test');
  expect(backgroundName({ kind: 'subagent', label: 'Build wordcount in walk4-demo' }, t)).toBe('Build wordcount in walk4-demo');
  expect(backgroundName({ kind: 'command', label: 'Running tests in CI' }, t)).toBe('tests in CI');
  expect(backgroundName({ kind: 'command', label: 'Runningtests' }, t)).toBe('Runningtests');
});

it('names the task in the line that says what woke the thread', () => {
  const causes = [{ id: 'a', item_id: 'i', turn_id: 't', kind: 'command', label: 'Running Run slugify test suite with node --test', state: 'completed' }] as never;
  expect(wakeCauses(causes, t)).toBe(t('backgroundWake.finished', { label: 'Run slugify test suite with node --test' }));
  expect(wakeCauses(causes, t)).not.toContain('Running');
});

/** A list of resources opened by its bare address is brought forward as the tab that shows it holds it. */
import { afterEach, beforeEach, expect, it } from 'vitest';

import { contentAddress } from '@/features/workbench/contentAddress';
import { openContent } from '@/features/workbench/contentNavigation';
import { findTab } from '@/features/workbench/layout';
import { useWorkbench } from '@/features/workbench/store';

const READER = '01950000-0000-7000-8000-000000000001';
const ENVIRONMENT = '01950000-0000-7000-8000-0000000000cc';

beforeEach(() => { useWorkbench.getState().leave(); useWorkbench.getState().enter(READER, 'page'); });
afterEach(() => { useWorkbench.getState().leave(); });

const addressOf = (id: string): string | null => {
  const tab = findTab(useWorkbench.getState().layout, id)?.tab;
  return tab === undefined ? null : contentAddress(tab);
};

it('brings the tab that shows a list forward and leaves its search and filters alone', () => {
  const list = useWorkbench.getState().openTab('page', { href: '/resources/environments?q=rg4&status=running' }, 'new');
  const held = addressOf(list);
  const page = openContent(`/resources/environments/${ENVIRONMENT}`, 'new');
  expect(useWorkbench.getState().activeContent).toBe(page);
  // The page of a deleted environment goes back to its list, and the list is what it was.
  expect(openContent('/resources/environments')).toBe(list);
  expect(addressOf(list)).toBe(held);
  expect(held).toContain('q=rg4');
  expect(useWorkbench.getState().activeContent).toBe(list);
});

it('sets the search of a list when the address names one', () => {
  const list = useWorkbench.getState().openTab('page', { href: '/resources/environments?q=rg4' }, 'new');
  expect(openContent('/resources/environments?q=other')).toBe(list);
  expect(addressOf(list)).toContain('q=other');
});

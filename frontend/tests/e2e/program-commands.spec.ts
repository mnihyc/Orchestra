/** The program's own commands in the slash list: after Orch's own, under the program's name, filtered with them, put into the box when chosen; a slash word nobody knows is said while it is typed. */
import { expect, type Page, test } from '@playwright/test';

import { MAIN, open, shoot, startIdle } from './polish-support.ts';
import { emit } from './support.ts';

startIdle();

const box = (page: Page) => page.getByRole('textbox', { name: 'Message to the agent' });
const list = (page: Page) => page.getByRole('listbox', { name: 'Commands' });
const reported = {
  program: 'Claude Code',
  total: 5,
  commands: [
    { name: '/compact', description: 'Clear the conversation history but keep a summary in context' },
    { name: '/code-review', kind: 'skill' as const },
    { name: '/model' },
    { name: '/design-sync', kind: 'skill' as const, description: 'Pull the design system into the project' },
    { name: '/security-review', kind: 'skill' as const },
  ],
};

test('a thread before its first session lists only Orch commands and says nothing of an unknown word', async ({ page }) => {
  await open(page);
  await box(page).fill('/');
  await expect(list(page).getByRole('option', { name: '/compact' })).toHaveCount(0);
  await expect(list(page).getByText('Claude Code', { exact: true })).toHaveCount(0);
  await box(page).fill('/nonsense');
  await expect(page.locator('[data-slash-unknown]')).toHaveCount(0);
});

test('the program lists its commands after Orch\'s own, one heading, filtered together, and choosing one puts it in the box', async ({ page }) => {
  await emit(MAIN, { thread: {}, programCommands: reported });
  await open(page);
  await box(page).fill('/');
  const options = list(page).getByRole('option');
  await expect(list(page).getByText('Claude Code', { exact: true })).toHaveCount(1);
  await expect(options.first()).toHaveAccessibleName(/^\/model/);
  await expect(list(page).getByRole('option', { name: /^\/compact/ })).toBeVisible();
  await expect(list(page).getByRole('option', { name: /^\/compact/ })).toContainText('Clear the conversation history');
  // The program's /model is Orch's own /model: listed once.
  await expect(list(page).getByRole('option', { name: /^\/model/ })).toHaveCount(1);
  await shoot(page, 'program-commands-list');
  await box(page).fill('/co');
  await expect(list(page).getByRole('option', { name: /^\/compact/ })).toBeVisible();
  await expect(list(page).getByRole('option', { name: /^\/code-review/ })).toBeVisible();
  await expect(list(page).getByRole('option', { name: /^\/design-sync/ })).toHaveCount(0);
  await box(page).fill('/code');
  await expect(options).toHaveCount(1);
  await box(page).press('Enter');
  await expect(box(page)).toHaveValue('/code-review ');
  await expect(list(page)).toHaveCount(0);
  // Written with its words, it is a message: no list, no line.
  await box(page).fill('/code-review the last change');
  await expect(list(page)).toHaveCount(0);
  await expect(page.locator('[data-slash-unknown]')).toHaveCount(0);
  // The pointer chooses as Enter does.
  await box(page).fill('/sec');
  await list(page).getByRole('option', { name: /^\/security-review/ }).click();
  await expect(box(page)).toHaveValue('/security-review ');
});

test('a slash word that is neither Orch\'s nor the program\'s is said while it is typed and blocks nothing', async ({ page }) => {
  await emit(MAIN, { thread: {}, programCommands: reported });
  await open(page);
  await box(page).fill('/nonsense');
  const line = page.locator('[data-slash-unknown]');
  await expect(line).toHaveText('/nonsense is not a command here; Enter sends it as a message.');
  await shoot(page, 'program-commands-unknown');
  await box(page).fill('/nonsense and more words');
  await expect(line).toContainText('/nonsense is not a command here');
  await box(page).fill('/compact');
  await expect(line).toHaveCount(0);
  await box(page).fill('/nonsense');
  await expect(line).toHaveCount(1);
  await box(page).fill('');
  await expect(line).toHaveCount(0);
  // Enter sends it as a message.
  await box(page).fill('/nonsense');
  await box(page).press('Enter');
  await expect(box(page)).toHaveValue('');
});

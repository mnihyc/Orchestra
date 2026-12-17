/** Add skill closes on the server's answer: the lists the new skill changes are read after the dialog has gone, not before it. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import { ADA } from '../doubles/chat-rows';
import { extraResourceFixtures } from '../doubles/extra-resources';
import { PEOPLE, scenario, signIn } from './support';

const owned = { administers: false, participating: true, admin_only: [], permissions: ['skill.view', 'skill.use', 'skill.manage'], through: [{ kind: 'owner' as const }] };

test('Add skill closes on the answer while the lists it changed are still being read', async ({ page }) => {
  await scenario();
  await signIn(page, PEOPLE.ada);
  const made = { ...extraResourceFixtures(ADA, () => owned).skill, id: '0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a99', name: 'meeting-notes', latest: null, versions: 0, origin: null };
  let answered = false;
  const held: (() => void)[] = [];
  // Once the skill is made, every read of a list waits: the lists the act changed are what a busy server takes seconds over.
  await page.route((url) => url.pathname === '/api/v1/skills' || url.pathname === '/api/v1/everything', async (route) => {
    const request = route.request();
    if (request.method() === 'POST') { answered = true; await route.fulfill({ status: 201, json: made }); return; }
    if (answered) await new Promise<void>((release) => held.push(release));
    await route.fallback().catch(() => undefined);
  });
  await page.goto('/resources/skills');
  await page.getByRole('button', { name: english.resourceDetails.skill.add, exact: true }).first().click();
  const dialog = page.getByRole('dialog', { name: english.resourceDetails.skill.add, exact: true });
  await dialog.getByRole('radio', { name: english.resourceDetails.skill.form.new, exact: true }).click();
  await dialog.getByRole('textbox', { name: english.resources.edit.name, exact: true }).fill('meeting-notes');
  await dialog.getByRole('textbox', { name: english.resources.listDescription, exact: true }).fill('Takes the notes of a meeting.');
  await dialog.getByRole('button', { name: english.common.add, exact: true }).click();
  // The reads that follow the act are held; the dialog is gone all the same.
  await expect(dialog).toBeHidden({ timeout: 3000 });
  await expect.poll(() => held.length).toBeGreaterThan(0);
  for (const release of held) release();
});

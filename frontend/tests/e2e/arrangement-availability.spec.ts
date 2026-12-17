/** Walk the shipping creation and switch controls without hiding native arrangement refusals. */
import { expect, type Locator, type Page, type Request, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import type { ArrangementConsent, ProviderListedPage, ProviderSetup } from '../../src/generated/api-types';
import { MAIN, openHistory } from './change-support';
import { bodySent, readsOneByOne, scenario, signIn } from './support';

async function language(page: Page, locale: 'en' | 'zh-CN') {
  if (locale === 'zh-CN') {
    await page.goto('/settings/interface');
    await page.getByRole('combobox', { name: /^(Language|语言)$/ }).click();
    await page.getByRole('option', { name: '简体中文', exact: true }).click();
  }
  await expect(page.locator('html')).toHaveAttribute('lang', locale);
}

async function fits(control: Locator, width: number) {
  const bounds = await control.boundingBox();
  if (bounds === null) throw new Error('the actual arrangement control is not visible');
  expect(bounds.x).toBeGreaterThanOrEqual(0);
  expect(bounds.x + bounds.width).toBeLessThanOrEqual(width + 1);
}

const switchConsents: ArrangementConsent[] = [
  { type: 'separated', allowed: true, available: true, puts: '', form: null },
  { type: 'key_separated', allowed: false, available: true, puts: '', form: null },
  { type: 'credential_shared', allowed: true, available: false, puts: '', form: null },
  { type: 'handed_over', allowed: false, available: false, puts: '', form: null },
];

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) {
  test(`switch arrangement reasons ${locale}/${theme}`, async ({ page }, info) => {
    await scenario();
    await page.emulateMedia({ colorScheme: theme });
    await page.route(/\/api\/v1\/providers(?:\?|$)/, async (route) => {
      if (route.request().method() !== 'GET') { await route.continue(); return; }
      const response = await route.fetch();
      const data = await response.json() as ProviderListedPage;
      await route.fulfill({ response, json: { ...data, items: data.items.map((row) =>
        'arrangements' in row ? { ...row, arrangements: switchConsents } : row) } });
    });
    await openHistory(page);
    await language(page, locale);
    // A page's first reads come in its opening request on the built application; the providers are read by themselves, through the case's route.
    await readsOneByOne(page);
    const words = locale === 'en' ? english : chinese;
    for (const width of [1280, 400]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.goto(`/thread/${MAIN}`);
      // Switch stands in the thread's menu since its head is one row that never wraps (d6eb142c5f), first among the acts
      // the head once held beside the title.
      await page.locator('[data-thread-header] [data-thread-more]').click();
      await page.getByRole('menuitem', { name: words.change.menu.switch, exact: true }).click();
      const form = page.getByRole('dialog').filter({ has: page.locator('[data-thread-change-pickers]') });
      // The provider is the model's: the model of the other provider is chosen, from its group of the list.
      const model = form.getByRole('button', { name: new RegExp(`^${words.composer.model.chip}`) });
      const fromOpenAI = (await model.innerText()).includes('GPT');
      await model.click();
      await page.getByRole('menuitemradio', { name: fromOpenAI ? /Claude Sonnet 5/ : /^GPT-5\.4$/ }).first().click();
      await form.locator('[data-change-runs] > details > summary').click();
      const group = form.getByRole('radiogroup', { name: words.start.arrangement.label, exact: true });
      const ownerRefused = group.getByRole('radio', { name: words.choiceCatalog.arrangement.key_separated.name, exact: true });
      const machineRefused = group.getByRole('radio', { name: words.choiceCatalog.arrangement.credential_shared.name, exact: true });
      await expect(group.getByRole('radio')).toHaveCount(5);
      await expect(ownerRefused).toBeDisabled();
      await expect(ownerRefused).toHaveAttribute('aria-description', words.arrangementAvailability.owner);
      await expect(machineRefused).toBeDisabled();
      await expect(machineRefused).toHaveAttribute('aria-description', words.arrangementAvailability.machine);
      // The compact group puts no explanation beside its options: the reason is each option's accessible description,
      // and a pointer resting on the option shows it as well.
      const reasonOf = (text: string) => new RegExp(text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
      await expect(ownerRefused).toHaveAccessibleDescription(reasonOf(words.arrangementAvailability.owner));
      await expect(machineRefused).toHaveAccessibleDescription(reasonOf(words.arrangementAvailability.machine));
      await expect(group.getByText(words.arrangementAvailability.machine, { exact: true })).toBeHidden();
      // The plan that is still being asked for moves the rows when it arrives, under a pointer that rests where the option was: the pointer is
      // put on the option once the dialog has its plan.
      await expect(form.getByText(words.liveWork.planning, { exact: true })).toHaveCount(0);
      await machineRefused.hover();
      await expect(page.getByRole('tooltip').filter({ hasText: words.arrangementAvailability.machine })).toBeVisible();
      await expect(machineRefused.locator('svg')).toHaveCount(1);
      const allowed = group.getByRole('radio', { name: words.choiceCatalog.arrangement.separated.name, exact: true });
      await allowed.click();
      await expect(allowed).toBeChecked();
      // A refused choice is a step of the arrow keys, so that the keyboard reaches its reason, shown on focus as on hover; nothing chooses it.
      await page.keyboard.press('ArrowDown');
      await expect(ownerRefused).toBeFocused();
      await expect(page.getByRole('tooltip').filter({ hasText: words.arrangementAvailability.owner })).toBeVisible();
      await page.keyboard.press('Space');
      await page.keyboard.press('Enter');
      await ownerRefused.click({ force: true });
      await expect(ownerRefused).toBeFocused();
      await page.keyboard.press('ArrowDown');
      await expect(machineRefused).toBeFocused();
      await expect(page.getByRole('tooltip').filter({ hasText: words.arrangementAvailability.machine })).toBeVisible();
      await expect(allowed).toBeChecked();
      await expect(ownerRefused).not.toBeChecked();
      await expect(machineRefused).not.toBeChecked();
      await expect(page.getByRole('alertdialog')).toHaveCount(0);
      await fits(group, width);
      await info.attach(`switch-arrangements-${locale}-${theme}-${width}`, { body: await page.screenshot(), contentType: 'image/png' });
      await form.getByRole('button', { name: words.common.cancel, exact: true }).click();
      await expect(form).toHaveCount(0);
    }
  });

  test(`creation arrangement reasons ${locale}/${theme}`, async ({ page }, info) => {
    await scenario();
    await page.emulateMedia({ colorScheme: theme });
    let keeperName: string | undefined;
    // A returning page asks the reads it remembers in one opening request (POST /auth/session/open?read=…, fed6bdafc0),
    // which this route never sees: every load starts without that plan, so the setup read is the one supplied here.
    await page.addInitScript(() => { try { localStorage.removeItem('orch.openings'); } catch { /* storage refused */ } });
    await page.route('**/api/v1/provider-setup?*', async (route) => {
      const response = await route.fetch();
      const data = await response.json() as ProviderSetup;
      const keeper = data.machines?.find((choice) => choice.roles.includes('provider'));
      if (keeper === undefined) throw new Error('the native creation fixture needs a provider keeper');
      keeperName = keeper.machine.name;
      await route.fulfill({ response, json: { ...data,
        api_arrangements: data.api_arrangements.map((consent) => ({ ...consent, allowed: consent.type === 'separated' })),
        machines: data.machines?.map((choice) => ({ ...choice, arrangements: ['separated', 'key_separated'] })),
      } });
    });
    await signIn(page);
    await language(page, locale);
    const words = locale === 'en' ? english : chinese;
    for (const width of [1280, 400]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.goto('/resources/providers');
      await page.locator('[data-resource-kind="providers"]').getByRole('button', { name: words.providers.list.add, exact: true }).click();
      const form = page.getByRole('dialog', { name: words.providers.add.title, exact: true });
      await form.getByRole('combobox', { name: words.resources.home.label, exact: true }).click();
      await page.getByRole('option', { name: 'Acme', exact: true }).click();
      await form.getByRole('combobox', { name: words.providerCreation.examples, exact: true }).click();
      await page.getByRole('option', { name: 'OpenAI', exact: true }).click();
      await form.getByRole('button', { name: words.common.next, exact: true }).click();
      await form.locator('details > summary').filter({ hasText: words.providers.add.arrangements }).click();
      const proposed = form.getByRole('checkbox', { name: words.providerCreation.arrangements.separated, exact: true });
      const optional = form.getByRole('checkbox', { name: words.providerCreation.arrangements.key_separated, exact: true });
      await expect(proposed).toBeChecked();
      await expect(optional).toBeEnabled();
      await expect(optional).not.toBeChecked();
      await optional.click();
      await expect(optional).toBeChecked();
      const keeper = keeperName;
      if (keeper === undefined) throw new Error('the setup read must name its keeper');
      await form.getByRole('combobox', { name: words.providerCreation.keyMachine, exact: true }).click();
      await page.getByRole('option', { name: keeper, exact: true }).click();
      const refused = form.getByRole('checkbox', { name: words.providerCreation.arrangements.credential_shared, exact: true });
      await expect(refused).toBeDisabled();
      await expect(refused).not.toBeChecked();
      await expect(refused).toHaveAccessibleDescription(words.arrangementAvailability.machine);
      await expect(optional).toBeChecked();
      await expect(page.getByRole('alertdialog')).toHaveCount(0);
      await fits(form.locator('details').filter({ has: page.getByRole('checkbox', { name: words.providerCreation.arrangements.credential_shared, exact: true }) }), width);
      await info.attach(`creation-arrangements-${locale}-${theme}-${width}`, { body: await page.screenshot(), contentType: 'image/png' });
      const writes: Request[] = [];
      const record = (request: Request) => { if (request.method() === 'POST' && new URL(request.url()).pathname === '/api/v1/providers') writes.push(request); };
      page.on('request', record);
      const name = `Explicit setup ${width}`;
      await form.getByLabel(words.providers.add.name, { exact: true }).fill(name);
      expect(writes).toHaveLength(0);
      const sent = page.waitForRequest((request) => request.method() === 'POST' && new URL(request.url()).pathname === '/api/v1/providers');
      await form.getByRole('button', { name: words.providerCreation.create, exact: true }).click();
      expect(await bodySent(await sent)).toMatchObject({ name, arrangements: ['separated', 'key_separated'] });
      await expect(form).toHaveCount(0);
      expect(writes).toHaveLength(1);
      page.off('request', record);
    }
  });
}

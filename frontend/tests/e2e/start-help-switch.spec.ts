/** Start, help and switch controls at both widths, languages and themes. */
import { expect, type Page, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import type { BindingOptions, Place, PlaceHost } from '../../src/generated/api-types';
import { expectOrdinaryWizardControls, expectSameActionRow } from './change-control-geometry';
import { MAIN, openHistory } from './change-support';
import { requestsOf } from './start-support';
import { ACME, scenario, signIn } from './support';

async function language(page: Page, locale: 'en' | 'zh-CN'): Promise<void> {
  if (locale === 'zh-CN') {
    await page.goto('/settings/interface');
    await page.getByRole('combobox', { name: /^(Language|语言)$/ }).click();
    await page.getByRole('option', { name: '简体中文', exact: true }).click();
  }
  await expect(page.locator('html')).toHaveAttribute('lang', locale);
}

for (const width of [1440, 400]) for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) {
  test.describe(`start/help/switch ${width}/${locale}/${theme}`, () => {
    test.beforeEach(async ({ page }) => {
      await scenario();
      await page.setViewportSize({ width, height: 900 });
      await page.emulateMedia({ colorScheme: theme });
    });

    test('four choices, optional setup and one help view retain the original draft', async ({ page }, info) => {
      await signIn(page); await language(page, locale);
      const words = locale === 'en' ? english : chinese;
      await page.goto(`/topic/${ACME.fixLogin}`);
      const starter = page.locator('[data-quick-start]');
      await starter.getByRole('textbox').fill('Keep this first message');
      const topicAddress = page.url();
      await starter.getByRole('button', { name: words.start.quick.change, exact: true }).click();
      const form = page.getByRole('dialog', { name: words.start.title.replace('{{parent}}', 'Fix login'), exact: true });
      await expect(form).toBeVisible();
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
      // The model (whose provider is its group), its effort and the agent are chip buttons of the box's kind (ac5282d505); the two comboboxes are where it runs and General access.
      await expect(form.getByRole('combobox')).toHaveCount(2);
      await expect(form.getByRole('combobox', { name: words.start.where.title, exact: true })).toBeVisible();
      for (const label of [words.start.model.model, words.composer.row.agentName]) {
        await expect(form.getByRole('button', { name: new RegExp(`^${label}`) })).toBeVisible();
      }
      // The name comes first in the dialog (6028d09f97); no other text field is there until Options is opened.
      await expect(form.getByRole('textbox')).toHaveCount(1);
      await expect(form.getByRole('textbox', { name: new RegExp(`^${words.start.options.name}`) })).toBeVisible();
      // Where it runs is one field; a new environment is its first row, not a second control.
      await expect(form.getByRole('radiogroup')).toHaveCount(0);
      await expectOrdinaryWizardControls(form, 'four initial choices');
      await expectSameActionRow(form.locator('[data-start-actions]'));
      await info.attach('start-four-choices', { body: await page.screenshot(), contentType: 'image/png' });

      await form.getByRole('button', { name: words.start.options.title, exact: true }).click();
      const name = form.getByRole('textbox', { name: new RegExp(`^${words.start.options.name}`) });
      await name.fill('Retained setup');
      await expect(form.getByRole('textbox', { name: words.start.message.title, exact: true })).toHaveValue('Keep this first message');
      await page.keyboard.press('F1');
      const help = page.locator('[data-help-reading]');
      await expect(help).toBeVisible();
      await expect(page.getByRole('dialog')).toHaveCount(0);
      await expect(page.getByRole('alertdialog')).toHaveCount(0);
      await expect(page).toHaveURL(topicAddress);
      await help.getByRole('tab', { name: new RegExp(`^${words.help.parts.articles}`) }).click();
      await help.getByRole('button', { name: words.craftGuides.gettingStarted, exact: true }).click();
      const article = help.getByRole('region', { name: words.craftGuides.gettingStarted, exact: true });
      await expect(article).toBeVisible();
      const position = await article.evaluate((element) => { element.scrollTop = Math.min(160, element.scrollHeight - element.clientHeight); element.focus(); return element.scrollTop; });
      await page.keyboard.press('Control+k');
      const finder = page.getByRole('dialog', { name: words.finder.title, exact: true });
      await expect(finder).toBeVisible();
      await expect(help).toBeHidden();
      await page.keyboard.press('Escape');
      await expect(finder).toBeHidden();
      await expect(article).toBeVisible();
      expect(await article.evaluate((element) => element.scrollTop)).toBe(position);
      await info.attach('help-reading-view', { body: await page.screenshot(), contentType: 'image/png' });
      await help.getByRole('button', { name: words.helpFlow.back, exact: true }).click();
      await expect(form).toBeVisible();
      await expect(name).toHaveValue('Retained setup');
      await expect(form.getByRole('textbox', { name: words.start.message.title, exact: true })).toHaveValue('Keep this first message');
      await expectOrdinaryWizardControls(form, 'returned setup');
      await expectSameActionRow(form.locator('[data-start-actions]'));
      await form.getByRole('button', { name: words.common.cancel, exact: true }).click();
      await expect(starter.getByRole('textbox')).toHaveValue('Keep this first message');
      expect(await requestsOf('POST', /\/threads$/)).toHaveLength(0);
    });

    test('an impossible new-environment setup is disabled before any creation request', async ({ page }, info) => {
      await signIn(page); await language(page, locale);
      const words = locale === 'en' ? english : chinese;
      let hosts: PlaceHost[] | null = null;
      await page.route(`**/nodes/${ACME.fixLogin}/binding/options**`, async (route) => {
        const response = await route.fetch();
        const payload: unknown = await response.json();
        const offered = payload as BindingOptions;
        if (hosts === null) {
          // The minimal binding fixture omits hosts; reuse the same reader's actual place judgements.
          const placements = await route.fetch({ url: new URL(`/api/v1/nodes/${ACME.fixLogin}/places`, route.request().url()).href });
          expect(placements.ok()).toBe(true);
          hosts = (await placements.json() as Place[]).filter((place): place is PlaceHost => !('environment' in place) && 'host' in place && place.usable);
          expect(hosts.length).toBeGreaterThan(0);
        }
        const fresh = new URL(route.request().url()).searchParams.get('environment_new') === 'true';
        await route.fulfill({ response, json: { ...offered, hosts, providers: !fresh ? offered.providers : offered.providers.map((provider) => ({ ...provider,
          agents: provider.agents.map((agent) => ({ ...agent, usable: false, reason: 'executor_missing',
            arrangements: agent.arrangements.map((arrangement) => ({ ...arrangement, available: false, reason: 'executor_missing', detail: null })),
          })),
        })) } });
      });
      await page.goto(`/topic/${ACME.fixLogin}`);
      const starter = page.locator('[data-quick-start]');
      await starter.getByRole('textbox').fill('Keep this first message');
      await starter.getByRole('button', { name: words.start.quick.change, exact: true }).click();
      const form = page.getByRole('dialog', { name: words.start.title.replace('{{parent}}', 'Fix login'), exact: true });
      const judged = page.waitForResponse((response) => response.url().includes(`/nodes/${ACME.fixLogin}/binding/options`) && new URL(response.url()).searchParams.get('environment_new') === 'true');
      await form.getByRole('combobox', { name: words.start.where.title, exact: true }).click();
      await page.getByRole('option', { name: words.start.where.newRow, exact: true }).click();
      await judged;
      await expect(form.getByRole('button', { name: words.start.create, exact: true })).toBeDisabled();
      await form.getByRole('button', { name: new RegExp(`^${words.composer.row.agentName}`) }).click();
      // The Agent list names every profile, the ones that cannot be used greyed with their reason (C1254; ac5282d505), so
      // "Codex on ada-laptop" stands beside "Codex": the profile is named whole.
      const profile = page.getByRole('menuitemradio', { name: 'Codex', exact: true });
      await expect(profile).toBeDisabled();
      await expect(profile).toHaveAccessibleDescription(words.start.reason.executor_missing);
      await info.attach('unavailable-new-environment', { body: await page.screenshot(), contentType: 'image/png' });
      await page.keyboard.press('Escape');
      await form.getByRole('button', { name: words.start.options.title, exact: true }).click();
      await expect(form.getByRole('textbox', { name: words.start.message.title, exact: true })).toHaveValue('Keep this first message');
      await expectOrdinaryWizardControls(form, 'unavailable setup');
      expect(await requestsOf('POST', /\/(environments|threads|topics)$/)).toHaveLength(0);
      expect(await requestsOf('PUT', /\/default-environment$/)).toHaveLength(0);
    });

    test('a disabled Switch explains the wait beside ordinary action buttons', async ({ page }, info) => {
      await openHistory(page); await language(page, locale);
      const words = locale === 'en' ? english : chinese;
      await page.goto(`/thread/${MAIN}`);
      // Switch stands in the thread's menu since its head is one row that never wraps (d6eb142c5f), first among the acts
      // the head once held beside the title.
      await page.locator('[data-thread-header] [data-thread-more]').click();
      await page.getByRole('menuitem', { name: words.change.menu.switch, exact: true }).click();
      const form = page.getByRole('dialog').filter({ has: page.locator('[data-thread-change-pickers]') });
      const confirm = form.getByRole('button', { name: words.change.confirm.switch, exact: true });
      await expect(confirm).toHaveAttribute('aria-disabled', 'true');
      await expect(form.getByRole('list', { name: words.change.steps.label })).toHaveCount(0);
      await expect(form.locator('[data-change-reason]')).toHaveText(words.changeReady.unchanged);
      await expectOrdinaryWizardControls(form, 'unchanged switch');
      await expectSameActionRow(confirm.locator('..'));
      let release: () => void = () => undefined;
      const held = new Promise<void>((resolve) => { release = resolve; });
      let body: unknown;
      await page.route('**/api/v1/threads/*/forks/preflight', async (route) => {
        // Interception materializes the streamed body; a server receipt cannot exist while this route is held.
        body = route.request().postDataJSON();
        await held; await route.continue();
      }, { times: 1 });
      try {
        const model = form.getByRole('button', { name: new RegExp(`^${words.composer.model.chip}`) });
        const fromOpenAI = (await model.innerText()).includes('GPT');
        await Promise.all([
          page.waitForRequest('**/api/v1/threads/*/forks/preflight'),
          (async () => { await model.click(); await page.getByRole('menuitemradio', { name: fromOpenAI ? /Claude Sonnet 5/ : /^GPT-5\.4$/ }).first().click(); })(),
        ]);
        await expect.poll(() => body).toMatchObject({ to: { model: fromOpenAI ? 'claude-sonnet-5' : 'gpt-5.4' } });
        await expect(confirm).toHaveAttribute('aria-disabled', 'true');
        await expect(form.locator('[data-change-reason]')).toHaveText(words.changeReady.checking);
        await expectSameActionRow(confirm.locator('..'));
        await info.attach('switch-waiting-with-reason', { body: await page.screenshot(), contentType: 'image/png' });
        release();
        await expect(form.locator('[data-plan]')).toBeVisible();
        await expect(form.locator('[data-plan]')).not.toHaveAttribute('data-planning', 'true');
        expect(await form.locator('[data-change-reason]').allTextContents()).not.toContain(words.changeReady.checking);
        // A native policy refusal also has to be visible and associated; an allowed plan has no refusal.
        const refused = await confirm.getAttribute('aria-disabled') === 'true';
        expect(await confirm.getAttribute('aria-describedby')).toBe(refused ? await form.locator('[data-change-reason]').getAttribute('id') : null);
        if (refused) await expect(form.locator('[data-change-reason]')).toBeVisible();
        await expectOrdinaryWizardControls(form, 'reviewed switch');
        await info.attach('switch-reviewed', { body: await page.screenshot(), contentType: 'image/png' });
      } finally { release(); }
    });
  });
}

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [400, 1440]) {
  test(`marks the environment reported as this topic's default (${locale}/${theme}/${width})`, async ({ page }) => {
    await scenario();
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    await signIn(page); await language(page, locale);
    const preview: { defaultName: string | null } = { defaultName: null };
    await page.route('**/api/v1/nodes/*/binding/options**', async (route) => {
      const response = await route.fetch();
      const options: unknown = await response.json();
      if (typeof options !== 'object' || options === null || !('environments' in options) || !Array.isArray(options.environments)) throw new Error('The native binding preview supplies environment choices.');
      const first: unknown = options.environments[0];
      if (typeof first !== 'object' || first === null || !('environment' in first) || typeof first.environment !== 'object' || first.environment === null
        || !('name' in first.environment) || typeof first.environment.name !== 'string') throw new Error('This default-mark fixture needs one native environment.');
      preview.defaultName = first.environment.name;
      await route.fulfill({ response, json: { ...options, environments: options.environments.map((entry: unknown, index: number) => {
        if (typeof entry !== 'object' || entry === null) throw new Error('A binding environment is an object.');
        return { ...entry, is_default: index === 0 };
      }) } });
    });
    const words = locale === 'en' ? english : chinese;
    await page.goto(`/topic/${ACME.fixLogin}`);
    await page.locator('[data-quick-start]').getByRole('button', { name: words.start.quick.change, exact: true }).click();
    const form = page.getByRole('dialog', { name: words.start.title.replace('{{parent}}', 'Fix login'), exact: true });
    await form.getByRole('button', { name: words.start.options.title, exact: true }).click();
    const where = form.locator('[data-start-where]');
    // The selected binding carries its origin in the field heading.
    const heading = form.getByRole('heading').filter({ hasText: words.start.where.title });
    await expect(heading.getByText(words.startImplicit.origin.shared_default, { exact: true })).toBeVisible();
    await where.getByRole('combobox', { name: words.start.where.title, exact: true }).click();
    if (preview.defaultName === null) throw new Error('The default environment must come from the native preview.');
    const option = page.getByRole('option', { name: preview.defaultName, exact: true });
    await expect(option).toHaveAttribute('aria-selected', 'true');
    await expect(option.getByText(words.start.topicDefault, { exact: true })).toHaveCount(0);
  });
}

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [400, 1440]) {
  test(`opens complete reference documentation from the Arrangement heading (${locale}/${theme}/${width})`, async ({ page }) => {
    await scenario(); await page.setViewportSize({ width, height: 1000 }); await page.emulateMedia({ colorScheme: theme });
    await signIn(page); await language(page, locale);
    const words = locale === 'en' ? english : chinese;
    await page.goto(`/topic/${ACME.fixLogin}`);
    const starter = page.locator('[data-quick-start]');
    await starter.getByRole('textbox').fill('Keep the setup while reading');
    await starter.getByRole('button', { name: words.start.quick.change, exact: true }).click();
    const form = page.getByRole('dialog').filter({ has: page.locator('[data-start-actions]') });
    await form.getByRole('button', { name: words.start.options.title, exact: true }).click();
    const question = form.getByRole('button', { name: words.help.hint.label.replace('{{term}}', words.start.arrangement.label), exact: true });
    await expect(question).toHaveCount(1);
    await question.click();
    await page.getByRole('button', { name: words.help.hint.more, exact: true }).click();
    const help = page.locator('[data-help-reading]');
    await expect(help.getByRole('heading', { name: locale === 'en' ? 'Choose an arrangement' : '选择运行方式', exact: true })).toBeVisible();
    await help.getByRole('link', { name: locale === 'en' ? 'option field reference' : '选项字段参考', exact: true }).click();
    await expect(help.getByRole('heading', { name: locale === 'en' ? 'Option field reference' : '选项字段参考', exact: true })).toBeVisible();
    await expect(help.getByText('option:ChangeOptions.active_turn', { exact: true })).toBeVisible();
    await expect(help).toContainText(locale === 'en' ? 'How to treat a turn that is under way.' : '如何处理正在运行的轮次。');
    const summaryOption = help.getByText('option:SummaryTargetOptions.automatic', { exact: true });
    await summaryOption.scrollIntoViewIfNeeded();
    await expect(summaryOption).toBeVisible();
    await expect(help).toContainText(locale === 'en' ? 'Allow automatic refresh for this target. Off as shipped; explicit Refresh is separate.' : '允许此目标自动刷新。默认关闭；手动刷新是独立操作。');
    const groupOption = help.getByText('option:ModelGroupOptions.request_options', { exact: true });
    await groupOption.scrollIntoViewIfNeeded();
    await expect(groupOption).toBeVisible();
    await help.getByRole('link', { name: locale === 'en' ? 'settings reference' : '设置参考', exact: true }).click();
    await expect(help.getByRole('heading', { name: locale === 'en' ? 'Settings reference' : '设置参考', exact: true })).toBeVisible();
    const askSetting = help.getByRole('row').filter({ has: page.getByText('setting:ask.max_steps', { exact: true }) });
    await askSetting.scrollIntoViewIfNeeded();
    await expect(askSetting).toContainText(words.settingRegistry.ask.max_steps.description);
    await help.getByRole('link', { name: locale === 'en' ? 'state reference' : '状态参考', exact: true }).click();
    const closed = help.getByRole('row').filter({ has: page.getByRole('link', { name: words.ask.closed, exact: true }).and(page.locator('[href="#state:AskState.closed"]')) });
    await closed.scrollIntoViewIfNeeded();
    await expect(closed).toContainText(locale === 'en' ? 'You no longer have access to this conversation\'s organization. Ask an owner about access.' : '你已无法访问此对话所属的组织。可向所有者询问访问权限。');
    const unfinished = help.getByRole('row').filter({ has: page.getByRole('link', { name: words.adminArtifacts.uploadStates.partial, exact: true }).and(page.locator('[href="#state:UploadInventoryState.partial"]')) });
    await unfinished.scrollIntoViewIfNeeded();
    await expect(unfinished).toContainText(locale === 'en' ? 'Only part of the file was received. Check the upload before deciding whether to resume.' : '只收到了部分文件。可查看上传情况，再决定是否继续。');
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
  });
}

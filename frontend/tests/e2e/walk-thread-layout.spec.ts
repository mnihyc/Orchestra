/** Thread controls and kept Ask work stay readable through live layout changes in both languages. */
import { expect, test } from '@playwright/test';
import { ASK_ID, askSnapshot } from '../unit/ask-fixtures';
import { threadDraft } from '../doubles/thread-rows';
import type { ProviderModel, ThreadOpening } from '../../src/generated/api-types';
import { fixture, language } from './ask-support';
import { ACME, DOUBLE, emit, PEOPLE, playScene, scenario } from './support';

test.use({ timezoneId: 'Asia/Singapore' });

for (const locale of ['en', 'zh-CN'] as const) for (const width of [400, 1440]) for (const theme of ['light', 'dark'] as const) {
  // Thread → expand connection → scroll conversation → collapse; the binding names each keep room.
  // 线程 → 展开工具连接 → 滚动对话 → 折叠；各个绑定名称都有可读空间。
  // Interface → This device → leave → hover the full value; Ask → draft → resize → reload → keyboard hints.
  // 界面 → 此设备 → 离开 → 悬停查看完整值；问一问 → 草稿 → 调整宽度 → 刷新 → 键盘提示。
  test(`thread and Ask keep their layout through resize ${locale}/${width}/${theme}`, async ({ page, request }, info) => {
    await scenario(); await playScene(ACME.mainThread, 'long', 12);
    await page.setViewportSize({ width, height: 900 }); await page.emulateMedia({ colorScheme: theme });
    const server = await fixture(page, [askSnapshot()]), t = await language(page, request, locale, theme);
    server.drafts.set(ASK_ID, threadDraft([{ type: 'text', text: 'A saved question' }]));
    // The thread's binding and model are named at length through the fake API, as the server would answer: the agent on the thread,
    // and the model's entry at the provider it runs on (the page's own opening comes joined to its session, so it is read outside the page).
    const login = await fetch(`${DOUBLE}/api/v1/auth/login`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ login: PEOPLE.ada.login, password: PEOPLE.ada.password }) });
    const authorized = { headers: { Authorization: `Bearer ${((await login.json()) as { access_token: string }).access_token}` } };
    const { sync: { thread: held } } = await (await fetch(`${DOUBLE}/api/v1/threads/${ACME.mainThread}/opening`, authorized)).json() as ThreadOpening;
    if (held.binding === null) throw new Error('This screen has an active binding');
    const listed = await (await fetch(`${DOUBLE}/api/v1/providers/${held.binding.provider.id}/models`, authorized)).json() as ProviderModel[] | { items: ProviderModel[] };
    const entry = (Array.isArray(listed) ? listed : listed.items).find((one) => one.model_name === held.model);
    if (entry === undefined) throw new Error('The provider lists the thread\'s model');
    const named = await fetch(`${DOUBLE}/__double/model/entry`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ model_name: entry.model_name, display_name: 'Large example model', parameters: entry.parameters }) });
    expect(named.ok).toBe(true);
    await emit(ACME.mainThread, { thread: { binding: { ...held.binding, agent: { ...held.binding.agent, name: 'Example coding agent' } }, model_display: 'Large example model' } });
    await page.goto(`/thread/${ACME.mainThread}`);
    const thread = page.locator('[data-screen="thread"]'), controls = thread.locator('[data-composer-controls]');
    // The ordinary tool connection is not drawn in the conversation (it is read under Diagnostics).
    await expect(thread.getByText(t('regionalGateways.toolConnection'), { exact: true })).toHaveCount(0);
    const log = thread.getByRole('log', { name: t('timeline.label'), exact: true });
    await expect(log).toBeVisible();
    // The row names the agent and the model; the provider is said in the lists the two open (the agent's under "Does not work with …", the model's by its group).
    const chipName = (what: string, value: string) => t('composer.chip.value', { what, value });
    await expect(controls.getByRole('button', { name: chipName(t('composer.row.agentName'), 'Example coding agent'), exact: true })).toBeVisible();
    await expect(controls.getByRole('button', { name: chipName(t('composer.model.chip'), 'Large example model'), exact: true })).toBeVisible();
    await expect(controls.locator('[data-composer-chip="model"]').getByText('Large example model', { exact: true })).toBeVisible();
    if (width === 400) {
      const binding = await controls.locator('[data-composer-control="agent"]').boundingBox(), model = await controls.locator('[data-composer-control="model"]').boundingBox();
      if (binding === null || model === null) throw new Error('The binding and model controls are visible');
      expect(model.y).toBeGreaterThanOrEqual(binding.y + binding.height - 1);
      // The agent's name is cut in its middle to the room it has, its whole name on the cut text; the model's chip keeps its place in the second row
      // and cuts its name at the end (the whole name is in the chip's own name, checked above).
      const agentLabel = controls.locator('[data-composer-control="agent"] [data-overflow-text]');
      await expect(agentLabel).toHaveAttribute('data-overflow-text', 'Example coding agent');
      expect(await agentLabel.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    }
    expect(await thread.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    await info.attach('thread-controls', { body: await page.screenshot({ animations: 'disabled' }), contentType: 'image/png' });

    await page.goto('/settings/interface');
    const zone = page.getByRole('combobox', { name: t('profile.look.timeZone'), exact: true });
    await zone.click(); await page.getByRole('option', { name: t('choiceCatalog.timeZone.device.name'), exact: true }).click();
    await page.getByRole('heading', { level: 1 }).click();
    const value = await zone.inputValue(); expect(value).toContain('Asia/Singapore');
    expect(await zone.evaluate((element) => getComputedStyle(element).textOverflow)).toBe('ellipsis');
    await zone.hover();
    if (await zone.evaluate((element) => element.scrollWidth > element.clientWidth)) await expect(page.getByRole('tooltip')).toHaveText(value);
    await info.attach('time-zone-value', { body: await page.screenshot({ animations: 'disabled' }), contentType: 'image/png' });

    await page.getByRole('button', { name: t('ask.open'), exact: true }).click();
    const panel = page.locator('[data-view-window="ask"]'), box = panel.getByRole('textbox', { name: t('ask.composer'), exact: true });
    await expect(box).toHaveValue('A saved question'); await expect(box).toBeEnabled(); await box.fill('Keep this question through a live resize');
    await expect.poll(() => [...server.drafts.values()].some((draft) => draft?.content.some((part) => part.type === 'text' && part.text === 'Keep this question through a live resize'))).toBe(true);
    const editor = await box.elementHandle();
    for (const nextWidth of width === 1440 ? [400, 1440, 400] : [1440, 400]) {
      await page.setViewportSize({ width: nextWidth, height: 900 });
      await expect(box).toHaveValue('Keep this question through a live resize');
      expect(await box.evaluate((element, original) => element === original, editor)).toBe(true);
      await expect(box).toBeInViewport(); await expect(panel.getByRole('button', { name: t('composer.send'), exact: true })).toBeInViewport();
      if (nextWidth === 400) {
        await expect.poll(() => panel.evaluate((element) => {
          const sheet = element.closest('[role="dialog"]'), chrome = document.querySelector('[data-workbench-chrome]');
          return sheet === null || chrome === null ? null : Math.abs(sheet.getBoundingClientRect().top - Math.ceil(chrome.getBoundingClientRect().bottom));
        })).toBeLessThanOrEqual(1);
      }
    }
    await page.mouse.move(1, 899);
    page.once('dialog', (dialog) => dialog.accept()); await page.reload();
    const label = t('workbench.containers.menu', { name: t('ask.title') });
    const action = page.locator('[data-active-container="ask"] [data-container-title]').getByRole('button', { name: label, exact: true });
    await expect(action).toBeFocused(); await expect(page.getByRole('tooltip').filter({ hasText: label })).toHaveCount(0);
    await info.attach('ask-quiet-restoration', { body: await page.screenshot({ animations: 'disabled' }), contentType: 'image/png' });
    // The head of the Ask is laid out again when its conversation arrives, under a pointer that rests where a control was: the keyboard and the
    // pointer are moved once the conversation is drawn.
    await expect(page.getByText('Read the release notes.', { exact: true })).toBeVisible();
    await action.press('Tab'); await page.keyboard.press('Shift+Tab');
    await expect(action).toBeFocused(); await expect(page.getByRole('tooltip').filter({ hasText: label })).toBeVisible();
    // Escape with a sheet open is the sheet's (the tooltip hands it on: handOverEscape in Tooltip.tsx): the hint is put away by
    // moving the keyboard on, and the pointer brings it back.
    await page.keyboard.press('Tab'); await expect(page.getByRole('tooltip').filter({ hasText: label })).toHaveCount(0);
    // A pointer that comes onto the control in the very moment the keyboard let go of it may find the hint still closing (the first move onto a control
    // is the one that opens it), so the pointer comes onto it from outside again, as a person's does.
    await expect(async () => {
      await page.mouse.move(1, 899); await action.hover();
      await expect(page.getByRole('tooltip').filter({ hasText: label })).toBeVisible({ timeout: 3_000 });
    }).toPass({ timeout: 30_000 });
    expect(server.sends).toHaveLength(0);
    await info.attach('ask-resize-restored', { body: await page.screenshot({ animations: 'disabled' }), contentType: 'image/png' });
  });
}

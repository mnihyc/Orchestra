/** A real menu-to-plan-to-completion path retains the environment's identity in both languages. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { change, MAIN, openHistory } from './change-support';
import { scenario } from './support';

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [400, 1440]) {
  test(`moves a thread into its named environment from the existing menu (${locale}/${theme}/${width})`, async ({ page }) => {
    await scenario(); await change.mode('manual');
    await page.setViewportSize({ width, height: 1000 }); await page.emulateMedia({ colorScheme: theme });
    await openHistory(page);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
      await expect(page.locator('html')).toHaveAttribute('lang', locale);
      await page.goto(`/thread/${MAIN}`);
    }
    const words = locale === 'en' ? english : chinese;
    const header = page.locator('[data-thread-header]');
    await header.getByRole('button', { name: words.actions.actions.named.replace('{{name}}', 'Main thread'), exact: true }).click();
    await page.getByRole('menuitem', { name: words.thread.header.placement, exact: true }).hover();
    await page.getByRole('menuitem', { name: words.change.menu.move, exact: true }).click();
    // The act opens the thread's location field (aba8e846c4); a new environment chosen there is planned in the switch it opens.
    await expect(page.getByRole('dialog', { name: words.change.directory.label, exact: true })).toBeVisible();
    await page.getByRole('option', { name: words.start.where.newRow, exact: true }).click();
    const form = page.getByRole('dialog', { name: words.change.title.switch.replace('{{name}}', 'Main thread'), exact: true });
    await expect(form.getByRole('combobox', { name: words.change.where.label, exact: true })).toContainText(words.changeCompact.destination.new);
    await form.getByRole('textbox', { name: words.change.where.name }).fill('Moved work');
    const confirm = form.getByRole('button', { name: words.change.confirm.switch, exact: true });
    await expect(confirm).toBeEnabled();
    await expect(confirm).not.toHaveAttribute('aria-disabled', 'true');
    await expect(form.locator('[data-plan]')).toContainText('Moved work');
    await expect(form.locator('[data-plan]')).not.toHaveAttribute('data-planning', 'true');
    await confirm.click();
    const heading = locale === 'en' ? 'Switching to Moved work on host-1' : '正在切换到 host-1 上的 Moved work';
    await expect(form.getByRole('heading', { name: heading, exact: true })).toBeVisible();
    await change.finish();
    const done = locale === 'en' ? 'This thread now runs in Moved work.' : '此会话现在在 Moved work 中运行。';
    await expect(form.getByText(done, { exact: true })).toBeVisible();
    await form.getByRole('button', { name: words.change.result.doneButton, exact: true }).click();
    const history = page.getByRole('log', { name: words.timeline.label, exact: true });
    // The thread's header scrolls with its conversation: on a phone the reader went up to reach the header's menu, so the new line
    // waits below and the page says so ("Jump to latest" or "N new below"). The reader goes to the latest line from the keyboard, as the
    // conversation's shared scroll allows (End), and the control goes away at the end.
    await expect(form).toBeHidden();
    const latest = page.getByRole('button', { name: locale === 'en' ? /^(Jump to latest|\d+ new below)$/ : /^(跳到最新|下方有 \d+ 条新内容)$/ });
    if (await latest.isVisible()) { await history.focus(); await page.keyboard.press('End'); await expect(latest).toBeHidden(); }
    await expect(history.getByText(locale === 'en' ? /Ada Lovelace moved .+ to Moved work on host-1/ : /Ada Lovelace 将 .+ 迁移到 host-1 上的 Moved work/)).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
  });
}

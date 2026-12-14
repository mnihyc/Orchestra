/** P9: a person opens and types in Find while the real shell aggregate is held, then keeps that same field. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { ACME, PEOPLE, readsOneByOne, scenario, signIn } from './support.ts';

test.beforeEach(async () => { await scenario(); });

for (const width of [1440, 400]) for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) {
  test(`Ctrl+K opens during Loading and retains its query through readiness at ${width}/${locale}/${theme}`, async ({ page }, info) => {
    await page.setViewportSize({ width, height: 900 }); await page.emulateMedia({ colorScheme: theme });
    if (locale === 'zh-CN') {
      await signIn(page); await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
      await expect(page.locator('html')).toHaveAttribute('lang', locale);
    }
    let release: (() => void) | undefined;
    let requested: (() => void) | undefined;
    const held = new Promise<void>((resolve) => { release = resolve; });
    const seen = new Promise<void>((resolve) => { requested = resolve; });
    const reads: string[] = [];
    page.on('request', (request) => {
      const path = new URL(request.url()).pathname;
      if (request.method() === 'GET' && path.startsWith('/api/v1/')) reads.push(path.slice('/api/v1'.length));
    });
    await readsOneByOne(page);
    await page.route('**/api/v1/me/bootstrap', async (route) => { requested?.(); await held; await route.continue(); });
    try {
      if (locale === 'en') {
        // An ordinary signed-out deep link keeps the loading destination fixed, independent of landing-page reads.
        await page.goto(`/login?redirect=${encodeURIComponent(`/topic/${ACME.fixLogin}`)}`);
        await page.getByLabel('Username or email address').fill(PEOPLE.ada.login);
        await page.getByLabel('Password', { exact: true }).fill(PEOPLE.ada.password);
        await page.getByRole('button', { name: 'Sign in', exact: true }).click();
        await expect(page).toHaveURL(new RegExp(`/topic/${ACME.fixLogin}`));
      }
      else await page.goto(`/topic/${ACME.fixLogin}`);
      await seen;
      const chrome = page.locator('[data-workbench-chrome]');
      await expect(chrome).toBeVisible();
      await expect(page.locator('[data-main-area]').getByRole('status', { name: /^(Loading…|加载中…)$/, exact: true })).toBeVisible();
      if (width === 1440) {
        await expect(page.locator('[data-navigation-rail]')).toBeVisible();
        // View bodies wait for admitted bootstrap; their retained chrome starts disabled.
        const words = locale === 'en' ? english : chinese;
        await expect(page.getByRole('button', { name: words.workbench.areas.left, exact: true })).toBeDisabled();
      } else {
        // Container choices need admitted views; the phone's shell Find control remains usable before bootstrap.
        const words = locale === 'en' ? english : chinese;
        await expect(chrome.getByRole('button', { name: words.finder.open, exact: true })).toBeEnabled();
        await expect(page.locator('[data-narrow-containers]')).toHaveCount(0);
      }
      expect(reads.filter((path) => /^\/(?:orgs|topics|projects|threads|documents|environments|providers|agents)(?:\/|$)/.test(path))).toEqual([]);
      expect(reads.filter((path) => path.startsWith('/me/') && path !== '/me/bootstrap')).toEqual([]);
      const originalChrome = await chrome.elementHandle();
      await page.screenshot({ path: info.outputPath('bootstrap-held.png'), fullPage: true, animations: 'disabled' });
      await page.keyboard.press('Control+k');
      const dialog = page.getByRole('dialog', { name: /^(Find|查找)$/, exact: true });
      await expect(dialog).toBeVisible();
      const field = dialog.getByRole('combobox');
      await expect(field).toBeFocused(); await field.fill('Acme');
      await expect(field).toHaveValue('Acme');
      // Search is usable before bootstrap answers, rather than merely accepting text into a waiting box.
      await expect(dialog.getByRole('option', { name: /Acme/ }).first()).toBeVisible();
      expect(reads).toContain('/search/names');
      expect(reads.filter((path) => ['/orgs', '/me/state', '/me/favorites', '/me/admin-mode', '/me/chat-states'].includes(path))).toEqual([]);
      expect(reads.filter((path) => path === '/me/bootstrap')).toHaveLength(1);
      const original = await field.elementHandle();
      release?.();
      await expect(page.locator('[data-workbench-chrome]')).toBeAttached();
      expect(await originalChrome.evaluate((element) => element.isConnected)).toBe(true);
      await expect(dialog.getByRole('option', { name: /Acme/ }).first()).toBeVisible();
      expect(await original.evaluate((element) => element.isConnected)).toBe(true);
      await expect(field).toBeFocused(); await expect(field).toHaveValue('Acme');
      expect(reads.filter((path) => path === '/me/bootstrap')).toHaveLength(1);
      // The full frame's later shortcut registration must not add a second dispatcher/toggle.
      await page.keyboard.press('Control+k'); await expect(dialog).toHaveCount(0);
      await page.keyboard.press('Control+k'); await expect(dialog).toHaveCount(1);
      await page.keyboard.press('Escape'); await expect(dialog).toHaveCount(0);
    } finally { release?.(); }
  });
}

for (const width of [1440, 400]) for (const theme of ['light', 'dark'] as const) {
  test(`a failed bootstrap keeps navigation and retries only on request at ${width}/${theme}`, async ({ page }, info) => {
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    let attempts = 0;
    let release: (() => void) | undefined;
    const held = new Promise<void>((resolve) => { release = resolve; });
    // The personal feed's baseline retake, which reads again by itself when the feed joins, is the second read: it is held
    // here, so that the page is looked at while it runs, and it fails too.
    let releaseRetake: (() => void) | undefined;
    const heldRetake = new Promise<void>((resolve) => { releaseRetake = resolve; });
    const reads: string[] = [];
    page.on('request', (request) => {
      const path = new URL(request.url()).pathname;
      if (request.method() === 'GET' && path.startsWith('/api/v1/')) reads.push(path.slice('/api/v1'.length));
    });
    await page.route('**/api/v1/me/bootstrap', async (route) => {
      attempts += 1;
      if (attempts <= 2) {
        if (attempts === 2) await heldRetake;
        await route.fulfill({ status: 503, contentType: 'application/problem+json', json: {
          type: 'orch:error:internal', code: 'internal', title: 'Workspace read failed', status: 503,
          detail: 'The workspace could not be read.', request_id: 'bootstrap-recovery',
        } });
      } else { await held; await route.continue(); }
    });
    try {
      await page.goto(`/login?redirect=${encodeURIComponent(`/topic/${ACME.fixLogin}`)}`);
      await page.getByLabel('Username or email address').fill(PEOPLE.ada.login);
      await page.getByLabel('Password', { exact: true }).fill(PEOPLE.ada.password);
      await page.getByRole('button', { name: 'Sign in', exact: true }).click();
      const notice = page.getByRole('alert').filter({ hasText: 'Could not bring your account up to date.' });
      const retry = notice.getByRole('button', { name: 'Try again', exact: true });
      // While the automatic second read runs (the feed's baseline retake) the page still says what failed.
      await expect.poll(() => attempts).toBe(2);
      await expect(retry).toBeVisible();
      await expect(notice).toBeVisible();
      releaseRetake?.();
      await expect(retry).toBeVisible();
      const chrome = page.locator('[data-workbench-chrome]');
      await expect(chrome).toBeVisible();
      const originalChrome = await chrome.elementHandle();
      if (width === 1440) await expect(page.locator('[data-navigation-rail]')).toBeVisible();
      else {
        await expect(chrome.getByRole('button', { name: english.finder.open, exact: true })).toBeEnabled();
        // The addressed page is shown at once, and so is the strip of the phone's places beside it.
        await expect(page.locator('[data-narrow-containers]')).toHaveCount(1);
      }
      await page.screenshot({ path: info.outputPath('bootstrap-failed.png'), fullPage: true, animations: 'disabled' });
      await page.keyboard.press('Control+k');
      const dialog = page.getByRole('dialog', { name: 'Find', exact: true });
      await expect(dialog).toBeVisible();
      await dialog.getByRole('combobox').fill('Acme');
      await expect(dialog.getByRole('option', { name: /Acme/ }).first()).toBeVisible();
      await page.keyboard.press('Escape');
      expect(attempts).toBe(2);
      // The addressed page reads its own content at once (its topic, its tree); no list of the account's places is read.
      expect(reads.filter((path) => /^\/(?:orgs|topics|projects|threads|documents|environments|providers|agents)$/.test(path))).toEqual([]);
      expect(reads.filter((path) => path.startsWith('/me/') && path !== '/me/bootstrap')).toEqual([]);
      await retry.click();
      await expect.poll(() => attempts).toBe(3);
      // The page is already shown (the addressed content reads at once); the press is answered in the frame's notice line.
      await expect(page.getByRole('status').filter({ hasText: 'Taking longer than usual · retrying' })).toBeVisible();
      expect(await originalChrome.evaluate((element) => element.isConnected)).toBe(true);
      release?.();
      await expect(page.getByRole('heading', { name: 'Fix login', exact: true })).toBeVisible();
      expect(await originalChrome.evaluate((element) => element.isConnected)).toBe(true);
      expect(attempts).toBe(3);
      await expect(retry).toHaveCount(0);
    } finally { release?.(); releaseRetake?.(); }
  });
}

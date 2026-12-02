/** Own bilingual click path through the one audience banner, people card and existing sharing. */
import { expect, test } from '@playwright/test';
import type { AuthThreadOpening, Entry, PermissionPage, ThreadOpening, UserRef } from '../../src/generated/api-types';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { ACME, scenario, signIn } from './support';
import { showWorkbenchView } from './workbench-support';

const reader: UserRef = { id: '00000000-0000-4000-8001-000000000090', kind: 'human', username: 'grace', display_name: 'Grace Hopper', avatar: { text: 'GH', color: 2 } };
const longPlace = 'Acme > Web > Landing page > A thread whose full audience name remains readable inside its detail card';

for (const locale of ['en', 'zh-CN'] as const) for (const width of [400, 1440]) for (const theme of ['light', 'dark'] as const) {
  test(`thread audience sharing path ${locale}/${width}/${theme}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await scenario(); await signIn(page);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: /^(Language|语言)$/ }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const words = locale === 'en' ? english : chinese;
    const audience = { reads: 0, extra: false, personal: true, release: null as (() => void) | null };
    const waiting = new Promise<void>((resolve) => { audience.release = resolve; });
    // The first screen carries the compact personal-read flag used by this notice.
    await page.route(new RegExp(`/api/v1/threads/${ACME.mainThread}/opening(?:\\?|$)`), async (route) => {
      if (route.request().method() !== 'GET') { await route.fallback(); return; }
      const response = await route.fetch(); expect(response.status()).toBe(200);
      const native = await response.json() as ThreadOpening;
      if (native.parameters?.composer === undefined || native.parameters.composer === null) throw new Error('The composer facts are supplied by the opening.');
      native.parameters.composer.owner_reads = audience.personal;
      await route.fulfill({ json: native });
    });
    // A page remembers its reads and sends them with the session at its next load; forgetting them before every load keeps
    // the permission read below an ordinary read that this case answers, also after its reloads.
    await page.addInitScript(() => { try { localStorage.removeItem('orch.openings'); } catch { /* storage may be unavailable */ } });
    // A thread's address is opened by one read with the session, whose opening is the same first screen.
    await page.route(new RegExp(`/api/v1/auth/session/thread/${ACME.mainThread}(?:\\?|$)`), async (route) => {
      const response = await route.fetch(); expect(response.status()).toBe(200);
      const first = await response.json() as AuthThreadOpening;
      const native = first.opening.status === 'ready' ? first.opening.data : null;
      if (native?.parameters?.composer === undefined || native.parameters.composer === null) throw new Error('The composer facts are supplied by the opening.');
      native.parameters.composer.owner_reads = audience.personal;
      await route.fulfill({ response, json: first });
    });
    await page.route(`**/api/v1/nodes/${ACME.mainThread}/permissions`, async (route) => {
      if (route.request().method() !== 'GET') { await route.fallback(); return; }
      audience.reads += 1;
      const response = await route.fetch(); expect(response.status()).toBe(200);
      const native = await response.json() as PermissionPage;
      const entry: Entry = { id: '00000000-0000-4000-8009-000000000090', holder: { kind: 'user', user: reader }, options: {}, outside: false, read_first: false,
        expires_at: null, note: '', source: 'page', created_by: native.owner, created_at: '2026-11-09T00:00:00Z', revision: 1 };
      const extra: Entry = { ...entry, id: '00000000-0000-4000-8009-000000000091', holder: { kind: 'agents', node: { id: ACME.mainThread, kind: 'thread', name: longPlace, redacted: false } } };
      // These page snapshots isolate presentation. Real grants, tool delegation and confirmation are
      // decided by the adjacent Rust cases; this browser path makes no authority or write claim.
      const shown: PermissionPage = { ...native, state: 'custom', owners: native.owners.filter((one) => one.holder.kind === 'user' && one.holder.user.id === native.owner?.id),
        rows: native.rows.map((row) => ({ ...row, inherit: false, inherited: null, locked: null, entries: row.permission === 'thread.view' ? [entry, ...(audience.extra ? [extra] : [])] : [] })) };
      await waiting;
      await route.fulfill({ json: shown });
    });
    await page.goto(`/thread/${ACME.mainThread}`);
    await page.locator('html').evaluate((element, value) => { element.setAttribute('data-theme', value); }, theme);
    await expect.poll(() => audience.reads).toBe(1);
    await expect(page.locator('[data-thread-audience]')).toHaveCount(0);
    audience.release?.();
    const banner = page.getByRole('status').filter({ has: page.locator('[data-thread-audience]') });
    await expect(banner).toBeVisible();
    await expect(banner).toContainText(words.thread.audience.personal);
    const line = page.locator('[data-thread-audience]');
    const geometry = await line.evaluate((element) => ({ height: Math.ceil(element.getBoundingClientRect().height), line: Math.ceil(parseFloat(getComputedStyle(element).lineHeight)) }));
    expect(geometry.height).toBeLessThanOrEqual(geometry.line);
    const peopleCount = locale === 'en' ? '1 person' : '1 人';
    await banner.getByRole('button', { name: words.thread.audience.shared.replace('{{audience}}', peopleCount), exact: true }).focus();
    await page.keyboard.press('Enter');
    const people = page.getByRole('dialog', { name: words.thread.audience.title, exact: true });
    await expect(people.getByText(reader.display_name, { exact: true })).toBeVisible();
    await expect(page.locator('[data-overflow-tooltip]')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(people).toHaveCount(0);
    await banner.getByRole('button', { name: words.thread.audience.sharing, exact: true }).click();
    const sharing = page.getByRole('dialog').filter({ has: page.getByRole('combobox', { name: words.access.add.label, exact: true }) });
    await expect(sharing).toBeVisible();
    const overflow = await page.locator('[data-screen="thread"]').evaluate((element) => element.scrollWidth > element.clientWidth);
    expect(overflow).toBe(false);
    // An Escape can go first to a layer inside the dialog (it stayed open in every variant); its own Close ends it.
    await sharing.getByRole('button', { name: words.common.close, exact: true }).click(); await expect(sharing).toHaveCount(0);
    await banner.getByRole('button', { name: words.common.dismiss, exact: true }).click();
    await expect(line).toHaveCount(0);
    const beforeReload = audience.reads;
    await page.reload();
    await page.locator('html').evaluate((element, value) => { element.setAttribute('data-theme', value); }, theme);
    await expect.poll(() => audience.reads).toBeGreaterThan(beforeReload);
    await page.locator('[data-thread-header] [data-thread-more]').click();
    await page.getByRole('menuitem', { name: words.thread.header.shareThread, exact: true }).click();
    await expect(sharing).toContainText(reader.display_name);
    await expect(line).toHaveCount(0);
    // An Escape can go first to a layer inside the dialog (it stayed open in every variant); its own Close ends it.
    await sharing.getByRole('button', { name: words.common.close, exact: true }).click(); await expect(sharing).toHaveCount(0);
    audience.extra = true; audience.personal = false;
    await page.reload();
    await page.locator('html').evaluate((element, value) => { element.setAttribute('data-theme', value); }, theme);
    await expect(banner).toBeVisible();
    await expect(banner).not.toContainText(words.thread.audience.personal);
    await banner.locator('[data-thread-audience]').getByRole('button').click();
    const fullName = people.getByText(words.access.holder.agentsOf.replace('{{place}}', longPlace), { exact: true });
    await expect(fullName).toBeVisible();
    const detail = await fullName.evaluate((element) => ({
      height: element.getBoundingClientRect().height,
      line: parseFloat(getComputedStyle(element).lineHeight),
      fits: element.scrollWidth <= element.clientWidth,
    }));
    expect(detail.height).toBeGreaterThan(detail.line);
    expect(detail.fits).toBe(true);
    await page.keyboard.press('Escape');
    await showWorkbenchView(page, 'Parameters');
    const inspector = page.getByTestId('personal-read-state');
    await expect(inspector).toContainText(words.thread.audience.reads.off);
    await expect(inspector).toContainText(words.thread.audience.reads.shared);
    await inspector.getByRole('button', { name: words.thread.audience.reads.guide, exact: true }).click();
    await expect(page.getByRole('heading', { name: words.settingRegistry.orch_tools.owner_reads.title, exact: true, level: 1 })).toBeVisible();
    // EN: Thread (no pending flash) → audience count → person card → Sharing → Close → reload (stays closed) → new audience (returns) → Parameters (Off) → About personal reads.
    // 中文：会话（等待时不闪现提示条）→ 受众人数 → 人员卡片 → 共享 → 关闭 → 刷新（仍关闭）→ 新受众（再次出现）→ 参数（关闭）→ 了解个人读取。
    // EN: The new agent audience opens its full wrapped hierarchy in the same bounded card.
    // 中文：新增智能体受众后，在同一有界卡片中查看自动换行的完整层级名称。
    // Component cases additionally apply live native page add/sender/removal/expiry/lock changes.
  });
}

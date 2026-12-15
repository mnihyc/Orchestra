/** The compatibility observations use the existing timeline and the native generic approval card. */
import { expect, test } from '@playwright/test';
import { errorItem, marker } from '../doubles/thread-rows.ts';
import { ACME, DOUBLE, bodySent, emit, playScene, scenario, signIn } from './support.ts';

// The line of an update the program sent and Orch cannot show was reworded by 3b9f9a775f ("Settle the last words that named
// one thing two ways"): it names the program, says what Orch cannot do yet, and keeps the update's name.
const words = {
  en: { event: 'Claude Code sent an update that Orch cannot show yet (future_update)', stream: 'Claude Code sent an update that Orch cannot show yet (stream_event/future_update)', method: 'Claude Code sent an update that Orch cannot show yet (control_request/future_method)', allow: 'Allow once', deny: 'Deny' },
  'zh-CN': { event: 'Claude Code 发来了 Orch 暂时无法显示的更新（future_update）', stream: 'Claude Code 发来了 Orch 暂时无法显示的更新（stream_event/future_update）', method: 'Claude Code 发来了 Orch 暂时无法显示的更新（control_request/future_method）', allow: '允许一次', deny: '拒绝' },
} as const;

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) {
  test(`Claude protocol additions remain visible and decidable (${locale}, ${theme})`, async ({ page }, info) => {
    await scenario();
    await signIn(page);
    const appearance = await fetch(`${DOUBLE}/__double/first-steps/appearance`, {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ locale, theme }), signal: AbortSignal.timeout(10_000),
    });
    expect(appearance.ok).toBe(true);
    await page.goto(`/thread/${ACME.mainThread}`);
    await expect(page.locator('[data-thread-header]')).toBeVisible();
    const base = { program: 'Claude Code', previous: { state: 'unsupported' as const }, expected: { state: 'unsupported' as const },
      changed: false, diverged: false, next_turn: false, turn_id: null, reported_at: '2026-10-08T14:00:01Z', value: { count: 1 } };
    await emit(ACME.mainThread, { items: [
      marker('claude-future-event', { marker: 'harness_changed', data: { ...base, change: 'unrecognized_event', subject: 'future_update' } }),
      marker('claude-future-method', { marker: 'harness_changed', data: { ...base, change: 'unrecognized_event', subject: 'control_request/future_method' } }),
      marker('claude-future-stream', { marker: 'harness_changed', data: { ...base, change: 'unrecognized_event', subject: 'stream_event/future_update' } }),
      errorItem('claude-malformed-line', 'the harness wrote a line that is not a JSON object: {broken', { code: 'harness_error' }),
    ] });
    await page.goto('/org/acme');
    await page.getByRole('tab', { name: /Main thread/ }).first().click();
    // The updates the program sent that Orch cannot show are its status lines, read under Diagnostics (the reading control stays in the head at full width only).
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.locator('[data-thread-header] [data-thread-detail]').getByRole('combobox').click();
    await page.getByRole('option', { name: locale === 'en' ? 'Diagnostics' : '诊断', exact: true }).click();
    for (const width of [1440, 400]) {
      await page.setViewportSize({ width, height: 900 });
      await expect(page.getByText(words[locale].event, { exact: true })).toBeVisible();
      await expect(page.getByText(words[locale].method, { exact: true })).toBeVisible();
      await expect(page.getByText(words[locale].stream, { exact: true })).toBeVisible();
      await expect(page.getByText('the harness wrote a line that is not a JSON object: {broken', { exact: true })).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      await page.screenshot({ path: info.outputPath(`claude-tolerance-${width}.png`) });
    }
    await playScene(ACME.mainThread, 'everything');
    await page.goto('/approvals');
    const generic = page.getByRole('region', { name: 'Something else the harness asks' });
    await expect(generic.getByText('Open a connection to the build cache', { exact: true })).toBeVisible();
    await expect(generic.getByRole('button', { name: new RegExp(`^${words[locale].allow} ·`) })).toBeVisible();
    const refused = page.waitForRequest(request => request.method() === 'POST' && request.url().includes('/approvals/') && request.url().endsWith('/decision'));
    await generic.getByRole('button', { name: new RegExp(`^${words[locale].deny} ·`) }).click();
    expect(await bodySent(await refused)).toMatchObject({ option_id: 'deny' });
    await expect(generic.getByRole('button', { name: new RegExp(`^${words[locale].allow} ·`) })).toHaveCount(0);
  });
}

/** A row of Environments whose deletion is under way draws that one state: the deletion, not the last report of a unit that had failed. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { detailEnvironment } from '../component/resource-detail-fixtures';
import { resourceInventoryRow } from '../doubles/everything-row';
import { readsOneByOne, scenario, signIn } from './support';

const removal = { phase: 'removing' as const, deleted_at: null, deleted_by: null, keep_days: 0, purge_at: null, purged_at: null, bytes: null, size_at: null, reason: null, revision: 1, can_inspect: false, can_restore: false, can_purge: false, job: null };

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`a deleting environment's row says Deleting once and never Failed (${locale}/${theme}/${width})`, async ({ page }, info) => {
    await scenario(); await page.setViewportSize({ width, height: 860 }); await page.emulateMedia({ colorScheme: theme }); await signIn(page);
    const words = locale === 'en' ? english : chinese;
    await page.goto('/settings/interface'); await page.getByRole('radio', { name: theme === 'dark' ? 'Dark' : 'Light', exact: true }).click();
    if (locale === 'zh-CN') {
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    await readsOneByOne(page);
    const base = { ...detailEnvironment, placement: 'connected' as const, host: null, threads: [] };
    const rows = [{ ...base, id: 'environment-leaving', name: 'rg5-leaving', status: 'failed' as const, removal }, { ...base, id: 'environment-failed', name: 'rg5-failed', status: 'failed' as const, removal: null }];
    await page.route('**/api/v1/everything?*', async (route) => {
      const params = new URL(route.request().url()).searchParams;
      if (params.get('resource_rows') !== 'true' || params.get('kinds') !== 'environment') { await route.continue(); return; }
      const items = rows.map((value) => resourceInventoryRow({ id: value.id, kind: 'environment', name: value.name, owner: value.owner, parent_id: 'resources', resource: { kind: 'environment', value } }));
      const response = await route.fetch(); await route.fulfill({ response, json: { items, next_cursor: null } });
    });
    // A row that a job is working on holds its own read: the fake API does not know this unit, so that read is answered here too.
    await page.route('**/api/v1/environments/environment-leaving', (route) => route.fulfill({ json: rows[0] }));
    // The row follows its own feed until its job ends; this unit has none in the fake API, so its feed stays followed and quiet.
    await page.routeWebSocket(/\/api\/v1\/ws(?:\?|$)/, (socket) => {
      const server = socket.connectToServer(), answered = new Set<number>();
      socket.onMessage((raw) => {
        const frame = JSON.parse(String(raw)) as { op: string; id?: number; feed?: string };
        if (frame.op === 'sub' && frame.feed === 'env:environment-leaving' && frame.id !== undefined) {
          answered.add(frame.id);
          socket.send(JSON.stringify({ op: 'subscribed', id: frame.id, feed: frame.feed, seq: null, mode: 'ephemeral' }));
        } else if (frame.op === 'unsub' && frame.id !== undefined && answered.delete(frame.id)) {
          socket.send(JSON.stringify({ op: 'closed', id: frame.id, feed: 'env:environment-leaving', reason: 'unsubscribed' }));
        } else server.send(raw);
      });
    });
    await page.goto('/resources/environments');
    const row = (name: string) => page.getByRole('row').filter({ has: page.getByRole('link', { name, exact: true }) });
    await expect(row('rg5-leaving')).toBeVisible();
    await expect(row('rg5-leaving').getByText(words.environments.lifecycle.removing, { exact: true })).toHaveCount(1);
    await expect(row('rg5-leaving').getByText(words.environments.status.failed, { exact: true })).toHaveCount(0);
    // A unit that failed and is not being deleted still says so.
    await expect(row('rg5-failed').getByText(words.environments.status.failed, { exact: true }).first()).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    const shot = info.outputPath(`environment-deleting-row-${locale}-${theme}-${width}.png`);
    await page.screenshot({ path: shot, animations: 'disabled' });
    await info.attach(`environment-deleting-row-${locale}-${theme}-${width}`, { path: shot, contentType: 'image/png' });
  });
}

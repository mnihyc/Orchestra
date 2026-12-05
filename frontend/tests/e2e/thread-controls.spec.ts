/** The compact header and full composer row at desktop and phone widths, with native-mode choices and references that wait in the draft. */
import { expect, type Locator, type Page, test } from '@playwright/test';
import type { ProviderModel, ThreadAttachmentCreateReply, ThreadOpening, UploadSessionCompletion } from '../../src/generated/api-types';

import { begin } from './inspector-support.ts';
import { ACME, bodySent, DOUBLE, emit, PEOPLE, playScene, replySent, signIn, threadHeld } from './support.ts';
import { turn } from '../doubles/thread-rows.ts';

const MAIN = ACME.mainThread;
const AT = '2026-10-15T00:00:00.000Z';
const controls = (page: Page) => page.getByRole('group', { name: 'Message controls', exact: true });
const box = (page: Page) => page.getByRole('textbox', { name: 'Message to the agent' });

test.beforeEach(async () => {
  await begin('');
  await emit(MAIN, { thread: { state: 'idle', description: '', usage: { input_tokens: 12_000, cached_input_tokens: 0, output_tokens: 3_000, reasoning_tokens: 0, total_tokens: 15_000,
    context_used: 142_000, context_window: 200_000, compact_at: 180_000, updated_at: AT } } });
});

async function open(page: Page): Promise<void> {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/thread/${MAIN}`);
  await expect(box(page)).toBeVisible();
  await expect(controls(page).getByRole('button', { name: 'Approval mode: On request' })).toBeVisible();
}

async function bounds(locator: Locator) {
  await expect(locator).toBeVisible();
  const rect = await locator.boundingBox();
  expect(rect).not.toBeNull();
  return rect!;
}

for (const width of [1280, 1440, 390, 400]) {
  test(`the header and every message control fit with readable compact labels at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await open(page);
    const header = page.locator('[data-thread-header]');
    const frame = await bounds(header), title = await bounds(header.getByRole('heading', { name: 'Main thread' }));
    const state = await bounds(header.getByText('Idle', { exact: true }));
    expect(state.x).toBeGreaterThanOrEqual(frame.x); expect(state.x + state.width).toBeLessThanOrEqual(frame.x + frame.width);
    // One row: the title and the state stand on one line, and the row is as high as a control.
    expect(frame.height).toBeLessThanOrEqual(40);
    expect(Math.abs(title.y + title.height / 2 - (state.y + state.height / 2))).toBeLessThanOrEqual(4);
    const menu = await bounds(header.getByRole('button', { name: 'Actions for Main thread', exact: true }));
    expect(menu.x + menu.width).toBeLessThanOrEqual(width);
    await header.locator('[data-thread-more]').click();
    for (const name of ['Duplicate', 'Duplicate to…', 'Side thread…', 'Switch provider or agent…', 'Find in the conversation', 'Star', 'Share thread']) await expect(page.getByRole('menuitem', { name, exact: true })).toHaveCount(1);
    await page.keyboard.press('Escape');
    await expect(header.getByText('Add a description')).toHaveCount(0);
    await expect(header.getByRole('button', { name: /^Model:|^Effort:|Approval mode|Show what fills the context|Edit links/ })).toHaveCount(0);
    const row = controls(page);
    const order = await row.locator('[data-composer-control]').evaluateAll((items) => items.map((item) => item.getAttribute('data-composer-control')));
    // Where the thread works stands after the attachment, before the agent and the model. The sandbox is the second level of the
    // approvals control, not a control of the row.
    expect(order.slice(0, 5)).toEqual(['attach', 'where', 'agent', 'model', 'mode']);
    expect(order).not.toContain('sandbox');
    expect(order.slice(-2)).toEqual(['context', 'send']);
    // On a phone the agent (with the environment, the effort and Plan) stands in "More options", and the row is the plus, the model, the approval mode, More, the ring and Send.
    if (width < 640) {
      await expect(row.getByRole('button', { name: /^Agent:/ })).toBeHidden();
      await row.getByRole('button', { name: 'More options', exact: true }).click();
      await expect(page.getByRole('dialog', { name: 'More options', exact: true }).getByRole('button', { name: /^Agent:/ })).toBeVisible();
      await row.getByRole('button', { name: 'More options', exact: true }).click();
      await expect(page.getByRole('dialog', { name: 'More options', exact: true })).toBeHidden();
    } else await expect(row.getByRole('button', { name: /^Agent:/ })).toBeVisible();
    await expect(row.locator('[data-composer-control="model"]').getByRole('button', { name: /^Model:/ })).toBeVisible();
    expect(await row.locator('[data-composer-control="send"]').getByRole('button').allTextContents()).toEqual(['Send', '']);
    await expect(row.getByRole('button', { name: 'More ways to send' })).toBeVisible();
    const add = await bounds(row.getByRole('button', { name: 'Add to message' }));
    const mode = await bounds(row.getByRole('button', { name: 'Approval mode: On request' }));
    const ring = await bounds(row.getByRole('button', { name: /^Show what fills the context/ }));
    const send = await bounds(row.getByRole('button', { name: 'Send', exact: true }));
    const more = await bounds(row.getByRole('button', { name: 'More ways to send' }));
    const rowBox = await bounds(row);
    expect(send.height).toBe(mode.height);
    expect(more.height).toBe(mode.height);
    expect(send.width).toBeLessThan(rowBox.width / 2);
    expect(send.x).toBeGreaterThan(ring.x);
    expect(more.x + more.width).toBeLessThanOrEqual(Math.min(width, rowBox.x + rowBox.width) + 1);
    expect(send.y + send.height).toBeLessThanOrEqual(rowBox.y + rowBox.height + 1);
    expect(send.y + send.height).toBeLessThanOrEqual(900);
    expect(send.x).toBeGreaterThanOrEqual(rowBox.x);
    for (const control of [add, mode, ring, send, more]) {
      expect(control.x).toBeGreaterThanOrEqual(rowBox.x - 1); expect(control.x + control.width).toBeLessThanOrEqual(rowBox.x + rowBox.width + 1);
      expect(control.y).toBeGreaterThanOrEqual(rowBox.y - 1); expect(control.y + control.height).toBeLessThanOrEqual(rowBox.y + rowBox.height + 1);
    }
    await expect(box(page)).toHaveCSS('resize', 'none');
    if (width < 640) await expect(page.locator('[data-mobile-main] + nav')).toHaveCount(0);
    await expect(row.getByRole('button', { name: 'Send', exact: true })).toBeDisabled();
    await box(page).fill('Read these files first');
    await expect(row.getByRole('button', { name: 'Send', exact: true })).toBeEnabled();
  });
}

for (const width of [1440, 400]) {
  test(`running delivery uses the same ordinary control height and stays at the right end at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await emit(MAIN, { thread: { state: 'running' }, turns: [turn('control-turn', { ordinal: 1, state: 'running', inputId: 'control-input' })] });
    await open(page);
    const row = controls(page);
    const stop = await bounds(row.getByRole('button', { name: 'Stop', exact: true }));
    const mode = await bounds(row.getByRole('button', { name: 'Approval mode: On request' }));
    const more = await bounds(row.getByRole('button', { name: 'More ways to send' }));
    const rowBox = await bounds(row);
    expect(stop.height).toBe(mode.height);
    expect(more.height).toBe(mode.height);
    expect(more.x + more.width).toBeLessThanOrEqual(width);
    expect(stop.y + stop.height).toBeLessThanOrEqual(900);
    // Controls wrap to the pane width while the delivery buttons stay together at the end.
    expect(Math.abs(stop.y - more.y)).toBeLessThanOrEqual(1);
    expect(Math.abs(more.x + more.width - rowBox.x - rowBox.width)).toBeLessThanOrEqual(1);
    await row.getByRole('button', { name: 'More ways to send' }).click();
    await expect(page.getByRole('menuitem', { name: /^Queue/ })).toBeVisible();
    await expect(page.getByRole('menuitem', { name: /^Steer now/ })).toBeVisible();
  });

  test(`a running sub-agent opens its indented lane and the same read-only panel at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await playScene(MAIN, 'everything');
    await open(page);
    // A sub-agent opens from the agents panel of the header, in place of the main conversation. The button counts the sub-agents that work now: this one, not the main agent.
    await page.getByRole('button', { name: '1 agent' }).click();
    await page.getByRole('dialog', { name: 'Agents', exact: true }).getByRole('button', { name: /^reviewer · review/ }).click();
    const lane = page.getByRole('region', { name: 'Sub-agent reviewer', exact: true });
    await expect(lane.getByRole('log')).toContainText('The redirect needs to stay on the same origin.');
    await expect(lane.locator('[data-subagent-role]')).toHaveText('review');
    const border = await lane.evaluate((element) => ({ width: getComputedStyle(element).borderLeftWidth, padding: getComputedStyle(element).paddingLeft }));
    expect(Number.parseFloat(border.width)).toBeGreaterThan(0);
    expect(Number.parseFloat(border.padding)).toBeGreaterThan(0);
    await expect(lane.getByRole('button', { name: 'Open in panel' })).toHaveCount(0);
    // The sub-agent's own head has the raw call too; the row that started it, in the main conversation, has it as well once the way back is taken.
    await lane.getByRole('button', { name: 'Show the raw call' }).click();
    await expect(lane.getByRole('button', { name: 'Show the display' })).toBeVisible();
    await lane.getByRole('button', { name: 'Show the display' }).click();
    await page.getByRole('button', { name: 'Back to Main', exact: true }).click();
    const parentRow = page.locator('[data-step="t-sub"] [data-tool-row]').first();
    const raw = parentRow.getByRole('button', { name: 'Show the raw call' });
    const openPanel = parentRow.getByRole('button', { name: 'Open in panel' });
    for (const action of [raw, openPanel]) {
      const actionBox = await bounds(action), rowBox = await bounds(parentRow);
      // The row is two lines (the task, then its figures): the acts stand level with the first.
      expect(Math.abs(actionBox.y + actionBox.height / 2 - rowBox.y - 16)).toBeLessThanOrEqual(4);
      await expect(action).toHaveText('');
    }
    await openPanel.click();
    const panel = page.locator('[data-subagent-panel="t-sub"]');
    await expect(panel.getByRole('log')).toContainText('The redirect needs to stay on the same origin.');
    await expect(panel.getByRole('button', { name: /npm test login/ })).toBeVisible();
    await expect(panel.getByRole('textbox')).toHaveCount(0);
  });
}

test('at 400 px a long title is cut to one line with its whole name under the pointer, and the head stays one row', async ({ page }) => {
  await page.setViewportSize({ width: 400, height: 900 });
  await open(page);
  const name = 'New thread about the release and the final provider review';
  await emit(MAIN, { thread: { name } });
  const header = page.locator('[data-thread-header]');
  const heading = header.getByRole('heading', { name, exact: true });
  await expect(heading).toBeVisible();
  await expect(heading).toHaveAttribute('title', name);
  const frame = await bounds(header), title = await bounds(heading);
  const state = await bounds(header.getByText('Idle', { exact: true }));
  expect(frame.height).toBeLessThanOrEqual(40);
  expect(title.x + title.width).toBeLessThanOrEqual(400);
  expect(state.x + state.width).toBeLessThanOrEqual(400);
  expect(Math.abs(title.y + title.height / 2 - (state.y + state.height / 2))).toBeLessThanOrEqual(4);
  await header.getByRole('button', { name: /Rename/ }).click();
  await expect(header.getByRole('textbox')).toHaveValue(name);
});

test('at 400 px full agent and long model names stay available without enlarging Send’s row', async ({ page }) => {
  await page.setViewportSize({ width: 400, height: 900 });
  // The thread's real binding, from its opening as the API answers it (the page's own opening comes joined to its session),
  // read outside the browser so that no session of the page is made by it.
  const login = await fetch(`${DOUBLE}/api/v1/auth/login`, { method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ login: PEOPLE.ada.login, password: PEOPLE.ada.password }) });
  const { access_token: token } = await login.json() as { access_token: string };
  const authorized = { headers: { Authorization: `Bearer ${token}` } };
  const read = await fetch(`${DOUBLE}/api/v1/threads/${MAIN}/opening`, authorized);
  expect(read.ok).toBe(true);
  const { sync: { thread } } = await read.json() as ThreadOpening;
  if (thread.binding === null) throw new Error('The main fixture needs its real agent binding');
  const agent = 'Scripted agent for the release review';
  const model = 'Mock Large reasoning model for release work';
  // The model control names a model as its provider lists it: the provider lists the thread's model by the long name, with
  // everything else of its entry as it was.
  const listed = await (await fetch(`${DOUBLE}/api/v1/providers/${thread.binding.provider.id}/models`, authorized)).json() as ProviderModel[] | { items: ProviderModel[] };
  const entry = (Array.isArray(listed) ? listed : listed.items).find((one) => one.model_name === thread.model);
  if (entry === undefined) throw new Error('The provider lists the thread\'s model');
  const named = await fetch(`${DOUBLE}/__double/model/entry`, { method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ model_name: entry.model_name, display_name: model, parameters: entry.parameters }) });
  expect(named.ok).toBe(true);
  await open(page);
  await emit(MAIN, { thread: { binding: { ...thread.binding, agent: { ...thread.binding.agent, name: agent } }, model_display: model, effort: 'high' } });
  const row = controls(page);
  // At this width the agent stands in "More options": its whole name is there, under the pointer and the keyboard.
  await row.getByRole('button', { name: 'More options', exact: true }).click();
  const list = page.getByRole('dialog', { name: 'More options', exact: true });
  const agentButton = list.getByRole('button', { name: `Agent: ${agent}`, exact: true });
  await expect(agentButton.locator('span').first()).toHaveText(agent);
  await expect(agentButton.locator('span').first()).not.toHaveClass(/\bhidden\b/);
  const agentBox = await bounds(agentButton);
  expect(agentBox.x).toBeGreaterThanOrEqual(0); expect(agentBox.x + agentBox.width).toBeLessThanOrEqual(400);
  await agentButton.hover();
  await expect(page.getByRole('tooltip')).toContainText(agent);
  await agentButton.focus();
  await expect(page.getByRole('tooltip')).toContainText(agent);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('tooltip')).toHaveCount(0);
  await expect(list).toBeHidden();
  const modelButton = row.getByRole('button', { name: /^Model: Mock Large reasoning model for release work/ });
  await expect(modelButton).toContainText(model);
  await modelButton.scrollIntoViewIfNeeded();
  await modelButton.hover();
  await expect(page.getByRole('tooltip')).toContainText(model);
  await modelButton.focus();
  await expect(page.getByRole('tooltip')).toContainText(model);
  for (const button of [modelButton, row.getByRole('button', { name: 'More ways to send' })]) {
    const rect = await bounds(button);
    expect(rect.x).toBeGreaterThanOrEqual(0);
    expect(rect.x + rect.width).toBeLessThanOrEqual(400);
  }
  await box(page).fill('Read the complete names before sending');
  const send = row.getByRole('button', { name: 'Send', exact: true });
  await expect(send).toBeEnabled();
  const sendBox = await bounds(send);
  expect(sendBox.height).toBe((await bounds(modelButton)).height);
  // The compact agent control can wrap its name and provider while Send stays an ordinary control.
  expect(sendBox.height).toBe((await bounds(row.getByRole('button', { name: /^Approval mode:/ }))).height);
  expect(Math.abs(sendBox.y - (await bounds(row.getByRole('button', { name: 'More ways to send', exact: true }))).y)).toBeLessThanOrEqual(1);
  expect(sendBox.y + sendBox.height).toBeLessThanOrEqual(900);
});

for (const width of [400, 1440]) {
  test(`the blocked reason has room and its action fits at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await open(page);
    const detail = 'The selected sandbox is unavailable on this machine. Choose another agent or change the environment settings.';
    await emit(MAIN, { thread: { state: 'blocked', blocked: { reason: 'binding_invalid', detail } } });
    const reason = page.locator('[data-blocked="binding_invalid"]');
    await expect(reason).toContainText(detail);
    const banner = reason.locator('..').locator('..');
    const action = banner.getByRole('button', { name: /Switch.*(provider|agent)/ });
    const text = await bounds(reason.locator('..'));
    const button = await bounds(action);
    const alert = await bounds(banner);
    expect(button.x + button.width).toBeLessThanOrEqual(alert.x + alert.width);
    if (width < 640) {
      expect(button.y).toBeGreaterThanOrEqual(text.y + text.height);
      // After the notice icon and padding, the reason gets the rest of the phone's line.
      expect(text.width).toBeGreaterThan(alert.width * 0.75);
    } else expect(button.x).toBeGreaterThanOrEqual(text.x + text.width);
    await action.click();
    await expect(page.getByRole('dialog', { name: 'Switch “Main thread”', exact: true })).toBeVisible();
  });
}

for (const width of [400, 1440]) {
  test(`item actions share the first text line's centre at ${width}px in both themes`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1000 });
    await playScene(MAIN, 'everything');
    await open(page);
    const log = page.getByRole('log', { name: 'Conversation', exact: true });
    await expect(log.locator('[data-item-acts]').first()).toBeAttached();
    for (const theme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme: theme });
      await page.evaluate(() => document.fonts.ready);
      await expect.poll(async () => log.locator('[data-item]').evaluateAll((items) => {
        const offsets: number[] = [];
        for (const item of items) {
          const menu = item.querySelector(':scope > [data-item-acts] button');
          const body = item.querySelector(':scope > [data-item-body]');
          if (menu === null || body === null || menu.getBoundingClientRect().height === 0) continue;
          const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
          for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
            if (node.textContent?.trim() === '' || node.parentElement?.closest('[aria-hidden="true"], [role="img"], svg, .avatar, [hidden], .sr-only') !== null) continue;
            const range = document.createRange(); range.selectNodeContents(node);
            const line = range.getClientRects()[0];
            if (line === undefined || line.width === 0 || line.height <= 1) continue;
            const button = menu.getBoundingClientRect();
            offsets.push(Math.abs(button.top + button.height / 2 - line.top - line.height / 2));
            break;
          }
        }
        return offsets.length === 0 ? 1000 : Math.max(...offsets);
      })).toBeLessThan(1);
    }
  });
}

test('the composer approval picker changes the displayed native mode without inventing Auto support', async ({ page }) => {
  await open(page);
  await controls(page).getByRole('button', { name: 'Approval mode: On request' }).click();
  const modes = page.getByRole('dialog', { name: 'Approval mode', exact: true });
  // Native approval choices use their own names, including Ask.
  await expect(modes.getByRole('button', { name: 'Ask', exact: true })).toBeEnabled();
  await expect(modes.getByRole('button', { name: 'Auto', exact: true })).toHaveCount(0);
  await modes.getByRole('button', { name: 'Ask', exact: true }).click();
  await expect(controls(page).getByRole('button', { name: 'Approval mode: Ask' })).toBeVisible();
  expect((await threadHeld(MAIN)).inputs).toHaveLength(0);
});

test('plus, /file and @ reach the same file picker and add actual paths to an unsent message', async ({ page }) => {
  await open(page);
  const row = controls(page);
  await row.getByRole('button', { name: 'Add to message' }).click();
  await expect(page.getByRole('menuitem', { name: 'Attach files…' })).toBeVisible();
  await expect(page.getByRole('menuitem', { name: 'Mention a document…' })).toBeVisible();
  await page.getByRole('menuitem', { name: 'Mention a workspace file…' }).click();
  const picker = page.getByRole('dialog', { name: 'Find a file or document' });
  await picker.getByRole('button', { name: 'README.md', exact: true }).click();
  await expect(box(page)).toHaveValue('`README.md`\n');
  expect((await threadHeld(MAIN)).inputs).toHaveLength(0);

  await box(page).fill('/file app.ts');
  await box(page).press('Enter');
  await picker.getByRole('button', { name: 'web/src/app.ts', exact: true }).click();
  await expect(box(page)).toHaveValue('`web/src/app.ts`\n');
  await box(page).fill('');
  await box(page).press('@');
  await expect(picker).toBeVisible();
  const search = picker.getByRole('textbox', { name: 'Find a file or document', exact: true });
  await expect(search).toBeFocused();
  await expect(picker.getByRole('button', { name: 'README.md', exact: true })).toBeVisible();
  await search.press('Escape');
  await expect(picker).toBeHidden();
  await expect(box(page)).toHaveValue('');
  expect((await threadHeld(MAIN)).inputs).toHaveLength(0);
});

test('a chosen document is attached as a copy and still waits for Send', async ({ page }) => {
  await open(page);
  await box(page).fill('/document Release checklist');
  await box(page).press('Enter');
  const picker = page.getByRole('dialog', { name: 'Find a file or document' });
  const completed = page.waitForResponse((response) => response.request().method() === 'POST'
    && /\/uploads\/sessions\/[^/]+\/complete$/.test(new URL(response.url()).pathname));
  const reserved = page.waitForResponse((response) => response.request().method() === 'POST'
    && new URL(response.url()).pathname === `/api/v1/threads/${MAIN}/attachments`);
  await picker.getByRole('button', { name: /^Release checklist/ }).click();
  await expect(picker).toHaveCount(0);
  const uploadResponse = await completed;
  expect(uploadResponse.ok()).toBe(true);
  // The copy's upload is complete when it is answered as ready, with the file it made.
  const completion = await replySent(uploadResponse) as UploadSessionCompletion;
  if (completion.state !== 'ready') throw new Error('The copy is attached only after its upload is ready');
  const uploaded = completion.file;
  expect(uploaded.size).toBeGreaterThan(0);
  const attachmentResponse = await reserved;
  expect(attachmentResponse.status()).toBe(200);
  expect(await bodySent(attachmentResponse.request())).toEqual({ blob: uploaded.blob, name: uploaded.name });
  expect(await replySent(attachmentResponse) as ThreadAttachmentCreateReply).toEqual({
    blob: uploaded.blob, name: 'Release checklist.md', path: '.orch/attachments/Release checklist.md', size: uploaded.size,
  });
  const attachments = page.getByRole('list', { name: 'Attached files' });
  await expect(attachments).toContainText('Release checklist');
  await expect(controls(page).getByRole('button', { name: 'Send', exact: true })).toBeEnabled();
  expect((await threadHeld(MAIN)).inputs).toHaveLength(0);
});

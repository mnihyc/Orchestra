/** The summary view preserves content and delegates only explicit acts in either language. */
import { act, cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import { ApiError } from '@/api/client';
import { SummaryBox } from '@/features/summaries/SummaryBox';
import type { SummaryAskContext, SummarySnapshot, SummaryTarget } from '@/features/summaries/model';
import { i18n, setLocale } from '@/i18n';
import { show } from './support';

const target: SummaryTarget = { kind: 'thread', reference: '/thread/review' };
const snapshot = (changes: Partial<SummarySnapshot> = {}): SummarySnapshot => ({
  revision: '1', state: 'fresh', text: 'The review is ready', producer: { kind: 'extension', name: 'Rules' }, updated_at: null, ...changes,
});
/** What stopped a summary, each as the server names it in the problem it keeps; `nothing_new` is no failure and has its own cases. */
const failureReasons = ['asker_ended', 'source_gone', 'source_unreadable', 'no_summarizer', 'provider_gone', 'provider_not_ready', 'no_interface', 'model_off', 'model_not_allowed',
  'provider_forbidden', 'not_allowed', 'effort_not_offered', 'no_keeper', 'keeper_offline', 'cap_no_room', 'output_cut', 'model_failed', 'unusable_answer', 'unexpected'] as const;
/** The problem a summary that could not be written carries: the one code every such failure has, and the reason of this one. */
const stopped = (reason: string) => new ApiError({ type: 'orch:error:provider.unavailable', code: 'provider.unavailable', status: 503, title: '',
  detail: 'The summary could not be written.', request_id: 'summary-case', reason }, null);
function deferred() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
afterEach(async () => { cleanup(); await setLocale('en'); });

for (const locale of ['en', 'zh-CN'] as const) {
  it.each(['thread', 'topic', 'document', 'chat', 'help', 'search_results'] as const)(`keeps a %s summary explicit and seeds Ask (${locale})`, async (kind) => {
    await setLocale(locale);
    const onRefresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const onAsk = vi.fn<(context: SummaryAskContext) => void>();
    const summary = snapshot();
    const page = { ...target, kind };
    show(<SummaryBox readerKey="preview-reader" target={page} summary={summary} onRefresh={onRefresh} onAsk={onAsk} />);
    expect(screen.getByRole('heading', { name: i18n.t(kind === 'chat' ? 'summaryBox.catchUp' : 'summaryBox.title') })).toBeVisible();
    expect(screen.getByText(kind === 'chat' ? i18n.t('summaryBox.subjectState', { subject: i18n.t('summaryBox.catchUp'), state: i18n.t('summaryBox.state.fresh') }) : i18n.t('summaryBox.state.fresh'))).toBeVisible();
    expect(screen.getByText(summary.text ?? '')).toBeVisible();
    expect(onRefresh).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: i18n.t(kind === 'chat' ? 'summaryBox.catchUpActions.ask' : 'summaryBox.ask') }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith({ target: page, summary: summary.text });
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it(`retains the paragraph during a single pending refresh and keeps Ask available (${locale})`, async () => {
    await setLocale(locale);
    const user = userEvent.setup();
    const waiting = deferred();
    const onRefresh = vi.fn(() => waiting.promise);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot()} onRefresh={onRefresh} onAsk={vi.fn()} />);
    const refresh = screen.getByRole('button', { name: i18n.t('summaryBox.refresh') });
    await user.click(refresh);
    expect(refresh).toHaveAttribute('aria-busy', 'true');
    expect(screen.getByText(i18n.t('summaryBox.state.updating'))).toBeVisible();
    expect(screen.getByText('The review is ready')).toBeVisible();
    expect(screen.getByRole('button', { name: i18n.t('summaryBox.ask') })).toBeEnabled();
    await user.click(refresh);
    expect(onRefresh).toHaveBeenCalledTimes(1);
    await act(async () => { waiting.resolve(); await waiting.promise; });
    view.rerender(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ revision: '2', text: 'The review was accepted' })} onRefresh={onRefresh} onAsk={vi.fn()} />);
    expect(screen.getByText('The review was accepted')).toBeVisible();
    expect(screen.queryByText('The review is ready')).not.toBeInTheDocument();
  });

  it(`shows a safe recorded model without inventing a provider identity or opening its card (${locale})`, async () => {
    await setLocale(locale);
    show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ producer: { kind: 'model', providerId: null,
      model: { model_name: 'recorded-route', display_name: 'Recorded model', parameters: {} } } })} onAsk={vi.fn()} />);
    const name = screen.getByText('Recorded model', { exact: true });
    expect(name).toBeVisible();
    expect(name.closest('button, a')).toBeNull();
    await userEvent.hover(name);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(await screen.findByRole('tooltip')).toHaveTextContent('recorded-route');
  });

  it(`shows an empty updating state without inventing a paragraph (${locale})`, async () => {
    await setLocale(locale);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'updating', text: null })} onRefresh={vi.fn()} onAsk={vi.fn()} />);
    expect(view.container.querySelector('[data-summary-text]')).toBeNull();
    expect(view.container.querySelector('section')).toHaveAttribute('aria-busy', 'true');
    expect(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') })).toHaveAttribute('aria-disabled', 'true');
  });

  it(`keeps a failed paragraph and retries only when asked (${locale})`, async () => {
    await setLocale(locale);
    const onRefresh = vi.fn<() => Promise<void>>().mockRejectedValueOnce(new Error('A synthetic refusal')).mockResolvedValue(undefined);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot()} onRefresh={onRefresh} onAsk={vi.fn()} />);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') }));
    await waitFor(() => expect(view.container.querySelector('section')).toHaveAttribute('data-summary-state', 'failed'));
    expect(screen.getByRole('alert')).toBeVisible();
    expect(screen.getByText('The review is ready')).toBeVisible();
    expect(onRefresh).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') }));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
    expect(onRefresh).toHaveBeenCalledTimes(2);
  });

  it.each([null, 'The previous summary'])(`leaves a page askable without a summarizer and keeps setup explicit (${locale}, %s)`, async (text) => {
    await setLocale(locale);
    const onAsk = vi.fn<(context: SummaryAskContext) => void>();
    const onConfigure = vi.fn();
    const onRefresh = vi.fn();
    show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'no_summarizer', producer: null, text })} onRefresh={onRefresh} onConfigure={onConfigure} onAsk={onAsk} />);
    expect(screen.queryByText(i18n.t('summaryBox.state.no_summarizer'))).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: i18n.t('summaryBox.refresh') })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.ask') }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith({ target, summary: text });
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.choose') }));
    expect(onConfigure).toHaveBeenCalledOnce();
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it(`explains a refused refresh without dispatch and gives readers no settings act (${locale})`, async () => {
    await setLocale(locale);
    const onRefresh = vi.fn();
    const reason = locale === 'en' ? 'Provider access required' : '需要提供方使用权限';
    show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot()} refreshBlockedReason={reason} onRefresh={onRefresh} onAsk={vi.fn()} />);
    const button = screen.getByRole('button', { name: i18n.t('summaryBox.refresh') });
    expect(button).toHaveAttribute('aria-disabled', 'true');
    await userEvent.click(button);
    await userEvent.hover(button);
    expect(await screen.findByRole('tooltip')).toHaveTextContent(reason);
    expect(onRefresh).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: i18n.t('summaryBox.choose') })).not.toBeInTheDocument();
  });

  it(`shows an admitted model through ResourceChip and a known timestamp (${locale})`, async () => {
    await setLocale(locale);
    const at = '2026-11-08T03:00:00Z';
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ updated_at: at, producer: {
      kind: 'model', providerId: 'provider', model: { model_name: 'small', display_name: 'Small model', parameters: {} },
    } })} onAsk={vi.fn()} />);
    expect(view.container.querySelector('.resource-chip')).toHaveTextContent('Small model');
    expect(view.container.querySelector('time')).toHaveAttribute('datetime', at);
  });

  it(`never offers model refresh for written help (${locale})`, async () => {
    await setLocale(locale);
    const onRefresh = vi.fn();
    show(<SummaryBox readerKey="preview-reader" target={{ kind: 'help', reference: '/help/getting-started' }} summary={snapshot({ producer: { kind: 'written' } })} onRefresh={onRefresh} onAsk={vi.fn()} />);
    expect(screen.getByText(i18n.t('summaryBox.written'))).toBeVisible();
    expect(screen.queryByRole('button', { name: i18n.t('summaryBox.refresh') })).not.toBeInTheDocument();
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it(`keeps an outdated paragraph distinct from work that is actually updating (${locale})`, async () => {
    await setLocale(locale);
    const onRefresh = vi.fn();
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'stale' })} onRefresh={onRefresh} onAsk={vi.fn()} />);
    expect(screen.getByText(i18n.t('summaryBox.state.stale'))).toBeVisible();
    expect(screen.getByText('The review is ready')).toBeVisible();
    expect(view.container.querySelector('section')).toHaveAttribute('aria-busy', 'false');
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it.each(['source_changed', 'content_changing', 'settings_changed'] as const)(`explains a changing source and summarizes again only when asked (${locale}, %s)`, async (reason) => {
    await setLocale(locale);
    const onRefresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'stale', error: stopped(reason) })} onRefresh={onRefresh} onAsk={vi.fn()} />);
    expect(screen.getByText('The review is ready')).toBeVisible();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.queryByText(i18n.t('summaryBox.state.fresh'))).not.toBeInTheDocument();
    const sentence = locale === 'en'
      ? { source_changed: 'Source changed while writing · Result discarded · Usage still counted', content_changing: 'Content kept changing before writing', settings_changed: 'Summary settings changed before completion' }[reason]
      : { source_changed: '撰写时来源已更改 · 结果已丢弃 · 用量仍计入统计', content_changing: '撰写前内容持续变化', settings_changed: '摘要完成前设置已更改' }[reason];
    expect(screen.getByText(sentence, { exact: false })).toBeVisible();
    expect(view.container.querySelector('section')).toHaveAttribute('data-summary-state', 'stale');
    expect(onRefresh).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: locale === 'en' ? 'Summarize again' : '重新生成摘要' }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it.each(['source_changed', 'content_changing'] as const)(`distinguishes discarded work from unpaid source churn before the first paragraph (${locale}, %s)`, async (reason) => {
    await setLocale(locale);
    const refresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ text: null, state: 'empty', error: stopped(reason) })} onRefresh={refresh} onAsk={vi.fn()} />);
    const recorded = locale === 'en' ? 'Usage still counted' : '用量仍计入统计';
    if (reason === 'source_changed') expect(screen.getByText(recorded, { exact: false })).toBeVisible();
    else expect(screen.queryByText(recorded, { exact: false })).not.toBeInTheDocument();
    expect(view.container.querySelector('section')).toHaveAttribute('data-summary-state', 'empty');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.queryByText(i18n.t('summaryBox.failure.kept'), { exact: false })).not.toBeInTheDocument();
    expect(refresh).not.toHaveBeenCalled();
  });

  it.each(['output_cut', 'unusable_answer'] as const)(`says an unused answer keeps its recorded usage in the existing failure line (${locale}, %s)`, async (reason) => {
    await setLocale(locale);
    const refresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'failed', error: stopped(reason) })} onRefresh={refresh} onAsk={vi.fn()} />);
    const words = locale === 'en'
      ? { output_cut: 'Output allowance reached · Answer discarded · Usage still counted', unusable_answer: 'Unusable answer discarded · Usage still counted' }[reason]
      : { output_cut: '已用完输出额度 · 回答已丢弃 · 用量仍计入统计', unusable_answer: '无法使用的回答已丢弃 · 用量仍计入统计' }[reason];
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(words);
    expect(alert).toHaveTextContent(locale === 'en' ? 'Previous paragraph kept' : '保留先前段落');
    expect(view.container.querySelectorAll('[role="alert"]')).toHaveLength(1);
    expect(screen.getByText('The review is ready')).toBeVisible();
    expect(refresh).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it(`does not call a missing paragraph fresh while a summarizer is configured (${locale})`, async () => {
    await setLocale(locale);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'empty', text: null })} onRefresh={vi.fn()} onAsk={vi.fn()} />);
    expect(screen.getByText(i18n.t('summaryBox.empty'))).toBeVisible();
    expect(screen.queryByText(i18n.t('summaryBox.state.fresh'))).not.toBeInTheDocument();
    expect(view.container.querySelector('[data-summary-text]')).toBeNull();
  });

  it(`renders a supplied failure without disclosing an absent producer (${locale})`, async () => {
    await setLocale(locale);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'failed', producer: null })} onAsk={vi.fn()} />);
    expect(screen.getByText(i18n.t('summaryBox.state.failed'))).toBeVisible();
    expect(screen.getByRole('alert')).toBeVisible();
    expect(screen.getByText('The review is ready')).toBeVisible();
    expect(view.container.querySelector('.resource-chip')).toBeNull();
    expect(screen.queryByText('Rules')).not.toBeInTheDocument();
  });

  it(`drops an old page's pending failure when the target changes (${locale})`, async () => {
    await setLocale(locale);
    const waiting = deferred();
    const onAsk = vi.fn<(context: SummaryAskContext) => void>();
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot()} onRefresh={() => waiting.promise} onAsk={onAsk} />);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') }));
    const next: SummaryTarget = { kind: 'document', reference: '/doc/next' };
    view.rerender(<SummaryBox readerKey="preview-reader" target={next} summary={snapshot({ text: 'A different document' })} onAsk={onAsk} />);
    await act(async () => { waiting.reject(new Error('An old request failed')); await waiting.promise.catch(() => undefined); });
    expect(screen.getByText('A different document')).toBeVisible();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.ask') }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith({ target: next, summary: 'A different document' });
  });

  it(`lets a newer durable revision supersede an older failed request (${locale})`, async () => {
    await setLocale(locale);
    const waiting = deferred();
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot()} onRefresh={() => waiting.promise} onAsk={vi.fn()} />);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') }));
    view.rerender(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ revision: '2', text: 'Newly delivered summary' })} onAsk={vi.fn()} />);
    await act(async () => { waiting.reject(new Error('The earlier request failed')); await waiting.promise.catch(() => undefined); });
    expect(view.container.querySelector('section')).toHaveAttribute('data-summary-state', 'fresh');
    expect(screen.getByText('Newly delivered summary')).toBeVisible();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it.each(failureReasons)(`says what stopped a summary in its own sentence, never that the provider is not ready (${locale}, %s)`, async (reason) => {
    await setLocale(locale);
    show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'failed', text: null, error: stopped(reason) })} onRefresh={vi.fn()} onAsk={vi.fn()} />);
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(i18n.t(`summaryBox.failure.${reason}`));
    expect(alert).not.toHaveTextContent(i18n.t('errors.provider.unavailable'));
    expect(alert).not.toHaveTextContent(i18n.t('summaryBox.failure.kept'));
  });

  it(`keeps the paragraph of a failed refresh and says that it is kept (${locale})`, async () => {
    await setLocale(locale);
    show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'failed', error: stopped('keeper_offline') })} onRefresh={vi.fn()} onAsk={vi.fn()} />);
    expect(screen.getByText('The review is ready')).toBeVisible();
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(i18n.t('summaryBox.failure.keeper_offline'));
    expect(alert).toHaveTextContent(i18n.t('summaryBox.failure.kept'));
    expect(alert).not.toHaveTextContent(i18n.t('errors.provider.unavailable'));
  });

  it(`gives a failure that names no reason the words its code has (${locale})`, async () => {
    await setLocale(locale);
    show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'failed', text: null, error: stopped('a_reason_no_page_knows') })} onAsk={vi.fn()} />);
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent(i18n.t('errors.provider.unavailable'));
    expect(alert).not.toHaveTextContent(i18n.t('summaryBox.failure.kept'));
  });

  it.each([
    { kind: 'thread', line: 'summaryBox.nothingNew.other', text: null },
    { kind: 'thread', line: 'summaryBox.nothingNew.other', text: 'The review is ready' },
    { kind: 'chat', line: 'summaryBox.nothingNew.chat', text: null },
    { kind: 'chat', line: 'summaryBox.nothingNew.chat', text: 'The review is ready' },
  ] as const)(`says that there is nothing new as a plain line, not as an error (${locale}, $kind, paragraph: $text)`, async ({ kind, line, text }) => {
    await setLocale(locale);
    const page = { ...target, kind };
    const view = show(<SummaryBox readerKey="preview-reader" target={page} summary={snapshot({ state: 'failed', text, error: stopped('nothing_new') })} onRefresh={vi.fn()} onAsk={vi.fn()} />);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(view.container.querySelector('section')).not.toHaveAttribute('data-summary-state', 'failed');
    expect(screen.queryByText(i18n.t('summaryBox.state.failed'))).not.toBeInTheDocument();
    const said = i18n.t(line);
    expect(screen.getByText(said)).toBeVisible();
    if (kind === 'chat') {
      expect(screen.getByText(locale === 'en' ? 'Nothing new' : '暂无新内容')).toBeVisible();
      expect(screen.getAllByText(i18n.t('summaryBox.catchUp'), { exact: false })).toHaveLength(1);
    }
    if (text !== null) expect(screen.getByText(text)).toBeVisible();
    expect(view.container.querySelector('section')).not.toHaveAttribute('data-summary-state', 'fresh');
    expect(screen.queryByText(i18n.t('errors.provider.unavailable'))).not.toBeInTheDocument();
  });

  it(`says that there is nothing new when the server refuses a refresh for that reason, without an error (${locale})`, async () => {
    await setLocale(locale);
    const refused = new ApiError({ type: 'orch:error:summary.nothing_new', code: 'summary.nothing_new', status: 409, title: '', detail: 'There is nothing new to summarize', request_id: 'summary-case' }, null);
    const onRefresh = vi.fn<() => Promise<void>>().mockRejectedValue(refused);
    const view = show(<SummaryBox readerKey="preview-reader" target={target} summary={snapshot({ state: 'empty', text: null })} onRefresh={onRefresh} onAsk={vi.fn()} />);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.refresh') }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalledOnce());
    expect(await screen.findByText(i18n.t('summaryBox.nothingNew.other'))).toBeVisible();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(view.container.querySelector('section')).not.toHaveAttribute('data-summary-state', 'failed');
  });

  it(`blocks Refresh for a source that has nothing in it and says why, without asking for anything (${locale})`, async () => {
    await setLocale(locale);
    const onRefresh = vi.fn();
    const chat: SummaryTarget = { kind: 'chat', reference: '/chat/read-to-the-end' };
    show(<SummaryBox readerKey="preview-reader" target={chat} summary={snapshot({ state: 'empty', text: null })} onRefresh={onRefresh} nothingNew onAsk={vi.fn()} />);
    expect(screen.getByRole('heading', { name: i18n.t('summaryBox.catchUp') })).toBeVisible();
    const button = screen.getByRole('button', { name: i18n.t('summaryBox.catchUpActions.refresh') });
    expect(button).toHaveAttribute('aria-disabled', 'true');
    await userEvent.click(button);
    await userEvent.hover(button);
    expect(await screen.findByRole('tooltip')).toHaveTextContent(i18n.t('summaryBox.nothingNew.chat'));
    expect(onRefresh).not.toHaveBeenCalled();
  });

  it(`isolates readers of the same chat even when their revision strings match (${locale})`, async () => {
    await setLocale(locale);
    const waiting = deferred();
    const chat: SummaryTarget = { kind: 'chat', reference: '/chat/shared' };
    const onAsk = vi.fn<(context: SummaryAskContext) => void>();
    const view = show(<SummaryBox readerKey="first-reader" target={chat} summary={snapshot()} onRefresh={() => waiting.promise} onAsk={onAsk} />);
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.catchUpActions.refresh') }));
    view.rerender(<SummaryBox readerKey="second-reader" target={chat} summary={snapshot({ text: 'The second reader’s catch-up' })} onAsk={onAsk} />);
    await act(async () => { waiting.reject(new Error('The first reader’s request failed')); await waiting.promise.catch(() => undefined); });
    expect(view.container.querySelector('section')).toHaveAttribute('data-summary-state', 'fresh');
    expect(screen.getByText('The second reader’s catch-up')).toBeVisible();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.queryByText('The review is ready')).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.catchUpActions.ask') }));
    expect(onAsk).toHaveBeenCalledExactlyOnceWith({ target: chat, summary: 'The second reader’s catch-up' });
  });
}

it.each(['en', 'zh-CN'] as const)('folds a place summary that has nothing yet into one closed row, and opens it as soon as it has words (%s)', async (locale) => {
  await setLocale(locale);
  const page: SummaryTarget = { kind: 'topic', reference: '/topic/login' };
  const empty = snapshot({ state: 'empty', text: null, producer: null });
  const props = { readerKey: 'fold-reader', target: page, onRefresh: vi.fn<() => Promise<void>>().mockResolvedValue(undefined), onAsk: vi.fn() };
  const view = show(<SummaryBox {...props} summary={empty} foldWhenEmpty />);
  // One row, closed: its title and that it has nothing yet; its acts and its empty line wait until it is opened.
  const row = screen.getByRole('button', { name: new RegExp(i18n.t('summaryBox.title'), 'u') });
  expect(row).toHaveAttribute('aria-expanded', 'false');
  expect(row).toHaveTextContent(i18n.t('summaryBox.empty'));
  expect(screen.queryByRole('button', { name: i18n.t('summaryBox.ask') })).not.toBeInTheDocument();
  await userEvent.click(row);
  expect(screen.getByRole('button', { name: i18n.t('summaryBox.ask') })).toBeVisible();
  expect(screen.getByRole('button', { name: i18n.t('summaryBox.title') })).toHaveAttribute('aria-expanded', 'true');
  // A summary with words is shown as it always was, open.
  view.rerender(<SummaryBox {...props} summary={snapshot({ revision: '2' })} foldWhenEmpty />);
  expect(view.container.querySelector('[data-summary-fold]')).toBeNull();
  expect(screen.getByText('The review is ready')).toBeVisible();
});

it.each(['en', 'zh-CN'] as const)('keeps an empty thread summary closed whatever the person chose for one with words, and their choice for one with words (%s)', async (locale) => {
  await setLocale(locale);
  const thread: SummaryTarget = { kind: 'thread', reference: '/thread/t1' };
  const onOpenChange = vi.fn<(open: boolean) => void>();
  const props = { readerKey: 'thread-fold-reader', target: thread, onRefresh: vi.fn<() => Promise<void>>().mockResolvedValue(undefined), onAsk: vi.fn(), foldWhenEmpty: true };
  // The person keeps summaries shown, but this one has nothing yet: one closed row.
  const view = show(<SummaryBox {...props} summary={snapshot({ state: 'empty', text: null, producer: null })} fold={{ open: true, onOpenChange }} />);
  expect(screen.getByRole('button', { name: new RegExp(i18n.t('summaryBox.title'), 'u') })).toHaveAttribute('aria-expanded', 'false');
  expect(screen.queryByRole('button', { name: i18n.t('summaryBox.ask') })).not.toBeInTheDocument();
  // With words it is shown, and its title puts it away, as the person's own choice.
  view.rerender(<SummaryBox {...props} summary={snapshot({ revision: '2' })} fold={{ open: true, onOpenChange }} />);
  expect(screen.getByText('The review is ready')).toBeVisible();
  const title = screen.getByRole('button', { name: i18n.t('summaryBox.title') });
  expect(title).toHaveAttribute('aria-expanded', 'true');
  await userEvent.click(title);
  expect(onOpenChange).toHaveBeenCalledExactlyOnceWith(false);
  // Put away, its row says its first line.
  view.rerender(<SummaryBox {...props} summary={snapshot({ revision: '3', text: 'The review is ready\nSecond line' })} fold={{ open: false, onOpenChange }} />);
  expect(screen.getByRole('button', { name: new RegExp(i18n.t('summaryBox.title'), 'u') })).toHaveTextContent('The review is ready');
  expect(screen.queryByText('Second line')).not.toBeInTheDocument();
});

it.each(['en', 'zh-CN'] as const)('draws a thread summary that has nothing yet as one quiet Summarize line that asks for it (%s)', async (locale) => {
  await setLocale(locale);
  const thread: SummaryTarget = { kind: 'thread', reference: '/thread/t1' };
  const onRefresh = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
  show(<SummaryBox readerKey="quiet-reader" target={thread} onRefresh={onRefresh} onAsk={vi.fn()} foldWhenEmpty askWhenEmpty
    summary={snapshot({ state: 'empty', text: null, producer: null })} fold={{ open: true, onOpenChange: vi.fn() }} />);
  // Nothing says "No summary yet": one line, and its act.
  expect(screen.queryByText(i18n.t('summaryBox.empty'))).not.toBeInTheDocument();
  expect(screen.queryByRole('button', { name: i18n.t('summaryBox.title') })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole('button', { name: i18n.t('summaryBox.summarize') }));
  expect(onRefresh).toHaveBeenCalledTimes(1);
});

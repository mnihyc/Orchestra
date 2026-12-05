/** Contract-wide, bilingual error coverage: no protocol token is a person's message. */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterAll, beforeAll, expect, it } from 'vitest';

import { ApiError } from '@/api/client';
import type { ErrorCode } from '@/generated/api-types';
import { i18n, setLocale, startI18n } from '@/i18n';
import { apiErrorSentence, hasErrorCode } from '@/i18n/errors';
import english from '@/i18n/en.json';
import chinese from '@/i18n/zh-CN.json';
import { errorText } from '@/ui/errorText';
import { NetworkError } from '@/lib/requests';

// A module-relative filesystem path also works in jsdom; Vite rewrites new URL assets to HTTP.
const source = readFileSync(resolve(import.meta.dirname, '../../../crates/contracts/api/src/common.rs'), 'utf8');
const codes = [...source.slice(source.indexOf('error_codes! {')).matchAll(/^\s+\w+\s*=\s*\d+,\s*"([^"]+)"/gmu)]
  .flatMap((match) => match[1] === undefined ? [] : [match[1]]);
const diagnostic = 'harness_unavailable: agent.harnesses: model_inputs_segment_id_fkey; threads_starting_step_check; store_unavailable';

function sentence(catalogue: unknown, code: string): string {
  let value: unknown = catalogue;
  for (const part of ['errors', ...code.split('.')]) {
    if (typeof value !== 'object' || value === null) throw new Error(`Missing error words for ${code}`);
    value = (value as Record<string, unknown>)[part];
  }
  if (typeof value !== 'string') throw new Error(`Missing error words for ${code}`);
  return value;
}

beforeAll(async () => { await startI18n('en'); });
afterAll(async () => { await setLocale('en'); });

for (const locale of ['en', 'zh-CN'] as const) {
  it(`keeps a concurrent operation distinct from an outdated edit revision in ${locale}`, async () => {
    await setLocale(locale);
    const error=new ApiError({type:'orch:error:conflict.concurrent_change',code:'conflict.concurrent_change',
      title:diagnostic,detail:diagnostic,status:409,request_id:'concurrent-request'},null);
    expect(error.message).toBe(locale==='en'
      ? 'A concurrent change interrupted this operation. Try again.'
      : '同时发生的更改中断了此操作，请重试。');
    expect(error.message).not.toBe(i18n.t('errors.conflict.stale_revision'));
    expect(error.is('conflict.stale_revision')).toBe(false);
  });
  it(`explains a web action's missing end in ${locale}`, async () => {
    await setLocale(locale);
    const t = i18n.getFixedT(locale);
    const result = errorText({ code: 'native_web_no_end', message: diagnostic }, t, { locale });
    expect(result.message).toBe(t('ui.error.nativeWebNoEnd'));
    expect(result.message).not.toBe(t('ui.error.nativeWebActionUnproven'));
    expect(hasErrorCode(result.message)).toBe(false);
  });

  it(`gives workspace attachment refusals a catalogued cause and recovery in ${locale}`, async () => {
    await setLocale(locale);
    const t = i18n.getFixedT(locale);
    const failures = {
      workspace_file_path: 'ui.error.workspaceFilePath',
      workspace_file_name: 'ui.error.workspaceFileName',
      workspace_file_store: 'ui.error.workspaceFileStore',
      workspace_file_away: 'ui.error.workspaceFileAway',
      workspace_file_environment: 'ui.error.workspaceFileEnvironment',
      workspace_file_read: 'ui.error.workspaceFileRead',
      workspace_file_too_large: 'ui.error.workspaceFileTooLarge',
      workspace_file_changed: 'ui.error.workspaceFileChanged',
      workspace_file_destination_changed: 'ui.error.workspaceFileDestinationChanged',
    } as const;
    for (const [code, key] of Object.entries(failures)) {
      const message = errorText({ code, message: diagnostic }, t, { locale }).message;
      expect(message).toBe(t(key));
      expect(message).not.toBe(t('ui.error.operationFailed'));
      expect(hasErrorCode(message)).toBe(false);
    }
  });

  it(`maps every real API code to its own sentence and act in ${locale}`, async () => {
    await setLocale(locale);
    expect(codes.length).toBeGreaterThan(100);
    const t = i18n.getFixedT(locale);
    for (const code of codes) {
      const expected = sentence(locale === 'en' ? english : chinese, code);
      const error = new ApiError({ type: `orch:error:${code}`, code: code as ErrorCode,
        title: diagnostic, detail: diagnostic, status: 503, request_id: 'keep-for-logs' }, null);
      expect(apiErrorSentence(error.code, error.status, t, locale)).toBe(expected);
      expect(errorText(error, t, { locale }).message).toBe(expected);
      expect(error.message).toBe(expected);
      expect(hasErrorCode(expected)).toBe(false);
      expect(error.problem.detail).toBe(diagnostic);
      expect(error.requestId).toBe('keep-for-logs');
    }
  });

  it(`withholds embedded native codes and columns while preserving a useful field reason in ${locale}`, async () => {
    await setLocale(locale);
    const t = i18n.getFixedT(locale);
    for (const code of ['harness_unavailable', 'store_unavailable', 'conflict.stale_preflight', 'model_inputs_segment_id_fkey', 'threads_starting_step_check', 'conflict', 'auth', 'request']) {
      const message = errorText({ code, message: `This failed: ${diagnostic}` }, t, { locale }).message;
      expect(hasErrorCode(message)).toBe(false);
      expect(message).not.toContain(code);
    }
    expect(errorText({code:'conflict.stale_preflight',message:"the file job's environment changed"},t,{locale}).message)
      .toBe(t('errors.conflict.stale_revision'));
    const error = new ApiError({ type: 'orch:error:request.value_refused', code: 'request.value_refused', title: 'Refused', detail: diagnostic,
      status: 422, request_id: '', errors: [{ path: 'home_node_id', message: diagnostic }, { path: 'name', message: 'Choose a different name.' }] }, null);
    expect(error.faults()[0]).toEqual({ path: 'home_node_id', message: t('errors.request.invalid') });
    expect(error.faults()[1]).toEqual({ path: 'name', message: 'Choose a different name.' });
  });
}


for(const locale of ['en','zh-CN'] as const)it(`keeps a named native MCP cause and its own diagnostic distinct (${locale})`,async()=>{
  await setLocale(locale);
  const result=errorText({code:'mcp_server_failed',message:'raw wrapper',details:{server:'Source catalog',message:'Credentials expired'}},i18n.getFixedT(locale),{locale});
  expect(result.message).toContain('Source catalog');expect(result.diagnostic).toBe('Credentials expired');
  expect(result.message).not.toContain('raw wrapper');
});


for(const locale of ['en','zh-CN'] as const)it(`shows both reported reroute model names from structure (${locale})`,async()=>{
  await setLocale(locale);
  const result=errorText({code:'model_rerouted',message:'Do not parse this sentence',details:{from_model:'Chosen model',to_model:'Effective model'}},i18n.getFixedT(locale),{locale});
  expect(result.message).toContain('Chosen model');expect(result.message).toContain('Effective model');expect(result.message).not.toContain('Do not parse');
});

for(const locale of ['en','zh-CN'] as const)it(`names provider display names from structured reroute evidence (${locale})`,async()=>{
  await setLocale(locale);
  const message=errorText({code:'model_rerouted',message:'native English words',details:{from_model:'requested-route',to_model:'safe-route',from_display:'Chosen model',to_display:'Safety model'}},i18n.getFixedT(locale),{locale}).message;
  expect(message).toContain('Chosen model');expect(message).toContain('Safety model');
  expect(message).not.toContain('native English words');expect(message).not.toContain('requested-route');
});

for (const locale of ['en', 'zh-CN'] as const) it(`names whose an outsider's environment would be when no host takes it for them, in ${locale}`, async () => {
  await setLocale(locale);
  const t = i18n.getFixedT(locale);
  const refused = (owner: object | undefined) => errorText(new ApiError({ type: 'orch:error:plan.blocked', code: 'plan.blocked', status: 409, title: '',
    detail: '', request_id: 'r', reason: 'owner_no_host', host_blockers: [], ...(owner === undefined ? {} : { owner }) }, null), t, { locale });
  expect(refused({ id: 'olga', display_name: 'Olga' }).diagnostic).toBe(t('errors.reason.owner_no_host', { owner: 'Olga' }));
  expect(refused({ id: 'olga', display_name: 'Olga' }).diagnostic).toContain('Olga');
  // One who goes by no name is still said to be its owner, not left out of the sentence.
  for (const owner of [{ id: 'nobody', display_name: '' }, undefined]) expect(refused(owner).diagnostic).toBe(t('errors.reason.owner_no_host', { owner: t('errors.reasonOwner') }));
});

for (const locale of ['en', 'zh-CN'] as const) it(`names the actual model upstream rule and captured amount in ${locale}`, async () => {
  await setLocale(locale);
  const t = i18n.getFixedT(locale);
  const failed = (upstream: object) => errorText({code:'timeout',details:{upstream}},t,{locale});
  expect(failed({rule:'response-header',seconds:420}).message).toContain(locale==='en'?'Upstream response-header deadline · 7':'上游响应头超时 · 7');
  expect(failed({rule:'silence',seconds:420}).message).toContain(locale==='en'?'Upstream silence deadline · 7':'上游静默超时 · 7');
  expect(failed({rule:'whole-reply-size',bytes:4194304}).message).toContain('4');
  expect(failed({rule:'response-header',seconds:420}).message).not.toContain('600');
});

it.each(['en', 'zh-CN'] as const)('names the exact local program policy and its recovery act when a binding probe is refused (%s)', async (locale) => {
  await setLocale(locale);
  for (const key of ['agent.programs', 'tools.fetch', 'agent.harnesses']) {
    const error = new ApiError({ type: 'orch:error:binding.incompatible', code: 'binding.incompatible', title: 'Incompatible', detail: 'The native start was refused', status: 409, request_id: 'controlled', reason: 'harness_error', policy: key }, null);
    expect(errorText(error, i18n.getFixedT(locale), { locale }).diagnostic)
      .toBe(i18n.getFixedT(locale)('ui.error.harnessBuildPolicy', { key }));
  }
});

it.each(['en', 'zh-CN'] as const)('explains why a thread cannot use an embedding-only model in %s', async (locale) => {
  await setLocale(locale);
  const t = i18n.getFixedT(locale);
  for (const [code, status] of [['model.not_allowed', 409], ['authz.denied', 403]] as const) {
    const error = new ApiError({
      type: `orch:error:${code}`, code, status,
      title: 'Model unavailable', detail: diagnostic, request_id: 'controlled', reason: 'generation_unsupported',
    }, null);
    expect(errorText(error, t, { locale }).message).toBe(t('errors.ask.generation_unsupported'));
  }
});

it.each([
  ['en', 'Pool access changed. The task stopped.'],
  ['zh-CN', '资源池访问权限已变化，任务已停止。'],
] as const)('explains a stopped pool task without private resource or giver names in %s', async (locale, expected) => {
  await setLocale(locale);
  const result = errorText({ code: 'pool_access_changed', message: 'Private pool and lender diagnostics', retryable: false }, i18n.getFixedT(locale), { locale });
  expect(result.message).toBe(expected);
  expect(result.message).not.toContain('Private');
  expect(result.retryable).toBe(false);
});

it.each([
  ['en', 'Server not answering', 'Unexpected server response'],
  ['zh-CN', '服务器没有响应', '服务器响应无法识别'],
] as const)('says a front\'s page for a server that does not answer as such, and any other unreadable answer as before, in %s', async (locale, down, unreadable) => {
  await setLocale(locale);
  const t = i18n.getFixedT(locale);
  for (const status of [502, 503, 504]) {
    const result = errorText(new NetworkError('malformed', status), t, { locale });
    expect(result.message).toBe(down);
    expect(result.retryable).toBe(true);
  }
  expect(errorText(new NetworkError('malformed', 200), t, { locale }).message).toBe(unreadable);
  expect(errorText(new NetworkError('malformed', 404), t, { locale }).message).toBe(unreadable);
});

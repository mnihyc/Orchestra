/** Named screen states use the same stored rows and authorized readers as the fake HTTP API. */
import { backgroundRoster, backgroundWake, backgroundWork, wakeCause } from './background-wake.ts';
import { ACME, id, RUNS_ON, userRef } from './fixtures.ts';
import { catalogue, connector, tunnel } from './gateways.ts';
import { agentMessage, change, command, fileChange, marker, threadInput, toolCall, turn, userMessage } from './thread-rows.ts';
import { Refusal, type World } from './world.ts';

export const SCREEN_FIXTURES = ['background-running', 'background-command', 'background-run-woken', 'background-finished', 'background-off', 'background-lost', 'background-held',
  'gateways-catalogue', 'gateways-edit', 'gateway-automatic', 'gateway-offline', 'gateway-unreported', 'tunnel-attached', 'tunnel-unavailable',
  'agent-share-ladders', 'agent-access-ladders', 'thread-options-allowed', 'thread-options-fixed', 'provider-search-models', 'provider-search-editor'] as const;
export type ScreenFixture = (typeof SCREEN_FIXTURES)[number];

export function installScreenFixture(world: World, name: unknown): void {
  if (!SCREEN_FIXTURES.includes(name as ScreenFixture)) throw new Refusal(400, 'request.invalid', 'Unknown screen fixture.');
  if (typeof name === 'string' && (name.startsWith('gateway') || name.startsWith('tunnel-'))) {
    world.admin.gatewayCatalogue = structuredClone(catalogue);
    let status = { ...structuredClone(connector), machine_id: RUNS_ON.laptop };
    if (name === 'gateway-offline') status = { ...status, selection: 'selected', selected_gateway_id: 'removed', primary_gateway_id: null, connected: false };
    if (name === 'gateway-unreported') status = { ...status, selection: null, primary_gateway_id: null, measured_at: null, measurements: [] };
    world.resources.gatewayStatuses.set(RUNS_ON.laptop, status);
    let carrier = { ...structuredClone(tunnel), thread_id: ACME.mainThread };
    if (name === 'tunnel-unavailable') carrier = { ...carrier, state: 'unavailable', attached_gateway_id: null,
      refusal: { code: 'tunnel.gateway_unreachable', detail: 'Europe gateway: source could not attach; Asia tools: peer could not attach.', attempted_gateways: ['eu', 'asia'] } };
    world.threads.gatewayStatuses.set(ACME.mainThread, carrier);
    return;
  }
  const person = world.people.get('ada');
  if (person === undefined) throw new Error('The screen fixture needs its ordinary thread owner.');
  if (name === 'agent-share-ladders' || name === 'agent-access-ladders') {
    const response = world.access.shares.handle(person, 'POST', '/share/agents', new URLSearchParams(), {
      client_id: 'screen-agent-management', what: { node_id: ACME.mainThread }, to: [{ node_id: ACME.web }], mode: 'live',
      parts: { timeline: 'manage', chat: 'manage', documents: 'manage', thread_fork: true, thread_archive: true }, download: false,
    });
    if (response?.status !== 201) throw new Error('The management ladder fixture needs its recorded ordinary-author contribution.');
    return;
  }
  if (typeof name === 'string' && (name.startsWith('thread-options-') || name.startsWith('provider-search-'))) {
    const binding = world.resources.bindingOf(ACME.mainThread);
    const agent = world.resources.agents.find((row) => row.id === binding.agent);
    if (agent === undefined) throw new Error('The native options fixture needs its declared agent.');
    const parameters = world.resources.declaredBy(agent.id).filter((def) => def.key !== 'web_search');
    agent.descriptor = { ...agent.descriptor, parameters: [...parameters, {
      key: 'web_search', title: 'Web search', description: 'Native public web search.', type: 'enum', group: 'behaviour', apply: 'new_session',
      scopes: ['org', 'project', 'topic', 'thread'], options: { from_model: 'web_search' }, default: { from_model: 'default_web_search' },
      eligible_when: { model_has: 'web_search' },
    }] };
    world.threads.setEntry('screen-model', 'Screen model', { context_window: 200_000, efforts: ['low', 'medium'], default_effort: 'medium',
      offered: { web_search: ['cached', 'live'] }, web_search: ['cached', 'live'], default_web_search: 'live',
      rate: { input_per_mtok: '2', cached_input_per_mtok: '0.2', output_per_mtok: '8', web_search_per_call: '0.01' },
      request_options: {
        native: { type: 'object', additionalProperties: false, properties: { verbosity: name === 'thread-options-fixed'
          ? { const: 'normal' } : { enum: ['terse', 'normal'], default: 'normal' } } },
        'openai-responses': { type: 'object', additionalProperties: false, properties: { service_tier: { enum: ['standard', 'fast'], default: 'standard' } } },
      },
    }, [], RUNS_ON.openAiKey);
    world.resources.bind(ACME.mainThread, { ...binding, provider: RUNS_ON.openAiKey, model: 'screen-model' });
    world.threads.configure(ACME.mainThread, { reset: true });
    world.threads.emit(ACME.mainThread, { thread: { state: 'idle', model: 'screen-model', model_display: 'Screen model', effort: 'medium' } });
    return;
  }
  if (name === 'background-run-woken') { installWokenRun(world, person); return; }
  const thread = ACME.mainThread, origin = id(0x84, 1), inputId = id(0x84, 2);
  const commandId = id(0x84, 3), childId = id(0x84, 4);
  const lost = name === 'background-lost', finished = name === 'background-finished', held = name === 'background-held', commandOnly = name === 'background-command';
  const buildLabel = 'Build web and check the authentication routes', reviewLabel = 'Authentication and session reviewer';
  const tasks = finished || held ? [] : [
    backgroundWork({ id: 'build-run', item_id: commandId, turn_id: origin, input_id: inputId, author: userRef(person.me),
      label: buildLabel, state: lost ? 'lost' : 'running', can_end: !lost, lost_at: lost ? '2026-11-06T10:00:00Z' : null }),
    backgroundWork({ id: 'review-run', item_id: childId, turn_id: origin, input_id: inputId, author: userRef(person.me), kind: 'subagent',
      label: reviewLabel, state: lost ? 'lost' : 'running', can_end: false, lost_at: lost ? '2026-11-06T10:00:00Z' : null }),
  ];
  const wake = backgroundWake({ tasks: commandOnly ? tasks.filter((task) => task.kind === 'command') : tasks, setting: name !== 'background-off', effective: name !== 'background-off', held_completions: held ? 2 : 0 });
  world.threads.configure(thread, { reset: true });
  const items = finished || held || lost ? [] : [{ id: 'native-build-review', item_id: commandId, turn_id: origin, segment_id: id(0x84, 9),
    command: buildLabel, command_truncated: false, cwd: null, cwd_redacted: false, place: 'environment' as const, since: null, cpu_percent: null, memory_bytes: null }];
  world.threads.emit(thread, { thread: { state: 'idle', background: wake }, background: backgroundRoster({ wake, can_end: !lost, total: items.length, items }),
    turns: [turn(origin, { ordinal: 1, state: 'completed', inputId, completedAt: '2026-11-06T10:00:00Z' })],
    items: [command(commandId, { turn: origin, command: buildLabel, output: '', exit: finished || held ? 0 : null, background: true }),
      ...(commandOnly ? [] : [toolCall(childId, { kind: 'subagent', name: reviewLabel, child_stream: 'sub:auth-review', role: 'review', prompt: 'Review authentication.', state: finished || held ? 'failed' : 'running' }, { turn: origin, title: reviewLabel, status: finished || held ? 'completed' : 'in_progress' })])] });
  if (finished || held) {
    const wakeInput = id(0x84, 5), wakeTurn = id(0x84, 6);
    world.threads.emit(thread, {
      inputs: [{ ...threadInput(wakeInput, 'Continue after background work.', { position: '1', source: 'system', author: userRef(person.me) }),
        state: held ? 'pending' : 'delivered', state_detail: held ? 'background_stopped' : null, turn_id: held ? null : wakeTurn }],
      turns: held ? [] : [turn(wakeTurn, { ordinal: 2, state: 'completed', inputId: wakeInput, completedAt: '2026-11-06T10:01:00Z' })],
      items: [marker(id(0x84, 7), { marker: 'background_wake', data: { admitted: !held, input_id: wakeInput,
        causes: [wakeCause({ label: buildLabel, origin_turn: origin, native_item_ref: commandId }), wakeCause({ id: 'auth-review', kind: 'subagent', label: reviewLabel, state: 'failed', exit_code: null, origin_turn: origin, native_item_ref: childId })] } }, { turn: held ? null : wakeTurn }),
        ...(held ? [] : [agentMessage(id(0x84, 8), 'The background work is ready to review.', { turn: wakeTurn })])],
    });
  }
}

/**
 * One message that started work, a turn that ended with two sub-agents still working, and the two turns their finishing woke:
 * the run of the order "background runs". Every turn changes a file; the wake turns say what woke them.
 */
function installWokenRun(world: World, person: NonNullable<ReturnType<World['people']['get']>>): void {
  const thread = ACME.mainThread;
  const ids = { first: id(0x85, 1), firstInput: id(0x85, 2), second: id(0x85, 3), secondInput: id(0x85, 4), third: id(0x85, 5), thirdInput: id(0x85, 6) };
  const slug = id(0x85, 10), word = id(0x85, 11);
  const at = (seconds: number) => new Date(Date.parse('2026-12-04T06:00:00Z') + seconds * 1000).toISOString();
  const cause = (label: string, native: string) => wakeCause({ id: native, kind: 'subagent', label, origin_turn: ids.first, native_item_ref: native });
  // What the environment records of each turn's edits: the Changes panel reads them by turn.
  const edits = (item: string, path: string, line: string, seconds: number) => ({ added: 2, at: at(seconds), binary: false, change: 'add' as const, diff: `@@ -0,0 +1,2 @@\n+${line}\n+export default 1;`,
    item_id: item, old_path: null, path, removed: 0, thread_id: thread, truncated: false });
  world.workspace.changes.set(RUNS_ON.workspace, [...(world.workspace.changes.get(RUNS_ON.workspace) ?? []),
    edits(id(0x85, 22), 'src/slugify.js', 'export const slug = 1;', 20), edits(id(0x85, 26), 'src/wordcount.js', 'export const words = 2;', 102)]);
  world.threads.configure(thread, { reset: true });
  world.threads.emit(thread, {
    thread: { state: 'idle', background: backgroundWake({ tasks: [], held_completions: 0 }), current_turn_id: null },
    background: backgroundRoster({ wake: backgroundWake({ tasks: [], held_completions: 0 }), total: 0, items: [] }),
    inputs: [
      { ...threadInput(ids.secondInput, 'Continue after background work.', { position: '2', source: 'system', author: userRef(person.me) }), state: 'delivered', turn_id: ids.second },
      { ...threadInput(ids.thirdInput, 'Continue after background work.', { position: '3', source: 'system', author: userRef(person.me) }), state: 'delivered', turn_id: ids.third },
    ],
    turns: [
      turn(ids.first, { ordinal: 1, state: 'completed', inputId: ids.firstInput, startedAt: at(0), completedAt: at(31) }),
      turn(ids.second, { ordinal: 2, state: 'completed', inputId: ids.secondInput, startedAt: at(100), completedAt: at(104) }),
      turn(ids.third, { ordinal: 3, state: 'completed', inputId: ids.thirdInput, startedAt: at(150), completedAt: at(155) }),
    ],
    items: [
      userMessage(id(0x85, 20), 'Build slugify and wordcount in parallel, then report.', { author: userRef(person.me), turn: ids.first, inputId: ids.firstInput }),
      toolCall(slug, { kind: 'subagent', name: 'Build slugify', child_stream: 'sub:slugify', role: 'general-purpose', prompt: 'Build slugify.', state: 'completed' }, { turn: ids.first, title: 'Build slugify', status: 'completed' }),
      toolCall(word, { kind: 'subagent', name: 'Build wordcount', child_stream: 'sub:wordcount', role: 'general-purpose', prompt: 'Build wordcount.', state: 'completed' }, { turn: ids.first, title: 'Build wordcount', status: 'completed' }),
      command(id(0x85, 21), { turn: ids.first, command: 'node --test', output: 'ok', exit: 0 }),
      fileChange(id(0x85, 22), { turn: ids.first, changes: [change('src/slugify.js', '@@ -0,0 +1,2 @@\n+export const slug = 1;\n+export default slug;', { change: 'add' })] }),
      agentMessage(id(0x85, 23), 'Both sub-agents are working; I will pick this up when they finish.', { turn: ids.first }),
      marker(id(0x85, 24), { marker: 'background_wake', data: { admitted: true, input_id: ids.secondInput, causes: [cause('Build slugify', 'slug')] } }, { turn: ids.second }),
      command(id(0x85, 25), { turn: ids.second, command: 'cat src/slugify.js', output: 'x', exit: 0 }),
      fileChange(id(0x85, 26), { turn: ids.second, changes: [change('src/wordcount.js', '@@ -0,0 +1,2 @@\n+export const words = 2;\n+export default words;', { change: 'add' })] }),
      agentMessage(id(0x85, 27), 'slugify is done; wordcount is still being checked.', { turn: ids.second }),
      marker(id(0x85, 28), { marker: 'background_wake', data: { admitted: true, input_id: ids.thirdInput, causes: [cause('Build wordcount', 'word')] } }, { turn: ids.third }),
      command(id(0x85, 29), { turn: ids.third, command: 'node --test src', output: '16 tests', exit: 0 }),
      agentMessage(id(0x85, 30), 'All three modules are written; 16 tests pass.', { turn: ids.third }),
    ],
  });
}

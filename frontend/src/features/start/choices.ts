/** What a thread would be bound to, worked out from what the server says it could be and what the person chose by hand: the one place that decides what is shown as chosen, what is missing and what is sent.
 *
 * Nothing here asks anything of the server and nothing here knows how a screen draws. The server lists, for the place,
 * every provider with the reason one cannot be used, its profiles and models, every arrangement of a profile on a
 * provider in an environment with whether it can be had, and the environments the person may use or request. This turns that
 * and the person's own picks into one answer: the provider, profile, model and effort in force, the environment, the
 * arrangement that is ticked and the one the server would take if none were named, and what is in the way. A pick
 * that cannot be had any more (the provider was changed under it) is not kept; an arrangement that cannot be had is
 * never swapped for another one behind the person's back: it stays listed as closed, with the server's reason.
 */
import { ApiError } from '@/api/client';
import type {
  Arrangement,
  ArrangementType,
  BindingAgent,
  BindingEnvironment,
  BindingPool,
  BindingProvider,
  ModelOption,
  NewEnvironment,
  NodeRef,
  ProviderStatus,
} from '@/generated/api-types';

import type { StartOptions } from '@/api/start';
import { modelDisplayName } from '@/features/models/names';
import { modelsForPurpose } from '@/features/models/purpose';

/** What stands for "a new environment, made from the defaults of the place" among the environments that exist. */
export const NEW_ENVIRONMENT = 'new';
/** Browsing existing placement is not a selected resource and is never sent as an environment id. */
export const CHOOSE_EXISTING_ENVIRONMENT = '\u0000existing-environment';

/** Permission alone cannot make a failed or removed workspace a valid start/default. */
/** The read of a dialog's choices and the act that followed it were refused for one reason: the dialog says it once, at the act. */
export function sameRefusal(read: unknown, act: unknown): boolean {
  return read instanceof ApiError && act instanceof ApiError && read.code === act.code;
}

export function canUseEnvironment(row: BindingEnvironment): boolean {
  return row.usable && !['failed', 'disabled', 'removed'].includes(row.environment.status);
}

/**
 * Whether the missing host is worth saying: when the person is making a NEW environment, or when no environment at all can be
 * chosen. Where one is chosen (or can be), what stands in the way of making another is not in the way of this thread.
 */
export function hostIsInTheWay(options: Pick<StartOptions, 'environments'>, chosen: string | null | undefined): boolean {
  return chosen === NEW_ENVIRONMENT || !options.environments.some(canUseEnvironment);
}

/** Creation authority does not supply a host for the place's default environment. */
export function canCreateEnvironment(options: Pick<StartOptions, 'can_create' | 'hosts'>): boolean {
  return options.can_create.allowed && options.hosts.some((host) => host.usable);
}

/** A new default without a host falls back to a reported usable workspace, never to a guessed one. */
export function noHostEnvironment(options: Pick<StartOptions, 'can_create' | 'hosts' | 'environments'>, viewer: string | null = null): BindingEnvironment | null {
  if (!options.can_create.allowed || options.hosts.some((host) => host.usable)) return null;
  const rows = options.environments.filter(canUseEnvironment);
  return rows.find((row) => row.is_default) ?? rows.find((row) => row.used === 'topic') ?? ownEnvironment(rows, viewer) ?? rows[0] ?? null;
}

/** The environment the person owns that was made last (identifiers are time-ordered), before any that others own and they may use. */
export function ownEnvironment(rows: readonly BindingEnvironment[], viewer: string | null): BindingEnvironment | null {
  if (viewer === null) return null;
  return rows.filter((row) => row.environment.owner.id === viewer).sort((one, other) => other.environment.id.localeCompare(one.environment.id))[0] ?? null;
}

/** What a person says of a new environment: who may use it, the files it starts with, and the host and template it is made from. */
export type NewPlacement = Pick<NewEnvironment, 'name' | 'access' | 'files' | 'host_id' | 'template_id'>;

/** An empty optional name keeps the server's default; an authored name is sent without incidental outer spaces. */
function namedEnvironment(values: NewPlacement): NewPlacement {
  const { name, ...others } = values;
  const chosen = name?.trim();
  return chosen === undefined || chosen === '' ? others : { ...others, name: chosen };
}

/** What the person chose by hand. Everything left `null` comes from the defaults, or, in a dialog, from a suggestion. */
export interface Picks {
  provider: string | null;
  agent: string | null;
  model: string | null;
  effort: string | null;
  /** The id of an environment that exists, or `NEW_ENVIRONMENT`. */
  environment: string | null;
  arrangement: ArrangementType | null;
  /** These creation choices belong to this draft, never to the remembered setup. */
  newEnvironment?: NewPlacement;
  /** A model pool chosen instead of one model: the provider and the model above are the member it begins on. */
  pool?: string | null;
}

export const NO_PICKS: Picks = { provider: null, agent: null, model: null, effort: null, environment: null, arrangement: null };

/** How an automatically settled value was chosen; null means an explicit current choice. */
export type ChoiceOrigin = 'topic_default' | 'shared_default' | 'last_used' | 'suggested' | null;

/** Why a provider cannot be chosen: the server says the caller may not use it, or it is not in a state to run work. */
export type ProviderWhy = { kind: 'reason'; reason: string } | { kind: 'status'; status: ProviderStatus };

export interface ProviderRow {
  id: string;
  entry: BindingProvider;
  /** It may be used and is ready to run work. */
  choosable: boolean;
  why: ProviderWhy | null;
  /** The place's default provider. */
  isDefault: boolean;
}

export interface AgentRow {
  id: string;
  entry: BindingAgent;
  /** It may be used and its harness has said what it is, so that it can be placed. */
  startable: boolean;
  /** Its harness has not reported yet: nothing is known of what it could be placed in. */
  unreported: boolean;
  isDefault: boolean;
}

export interface ArrangementRow {
  type: ArrangementType;
  entry: Arrangement;
  /** It can be had and it is allowed. */
  open: boolean;
}

/** No provider is chosen. */
export interface MissingProvider {
  kind: 'provider';
  /** The place's default provider, when it is set and cannot be used; or, where nothing can be started with any provider,
   * the provider the person used last, which is the one to say why of. */
  unusable: ProviderRow | null;
  /** `unusable` is the provider used last, not the place's default. */
  lastUsed: boolean;
  /** Whether the place names a default provider at all. */
  defaultSet: boolean;
  /** Whether there is no provider the person could choose. */
  none: boolean;
}

/** No profile is chosen. */
export interface MissingAgent {
  kind: 'agent';
  /** The profile the place defaults to has not reported what its harness is, or none that could be used has. */
  unreported: boolean;
  /** The profile that the place defaults to, when it cannot be used. */
  unusable: AgentRow | null;
  /** The provider offers no profile at all. */
  none: boolean;
}

/** No model is chosen. */
export interface MissingModel {
  kind: 'model';
  /** The provider lists no model the person may use. */
  none: boolean;
}

/** No environment is chosen, and none can be made. */
export interface MissingEnvironment {
  kind: 'environment';
}

/** Nothing can place the profile on the provider here. */
export interface MissingArrangement {
  kind: 'arrangement';
  /** The first of the arrangements in the server's order, with its reason. */
  first: ArrangementRow | null;
}

/** What is in the way of starting, in the order a person meets it: a provider, a profile, a model, an environment, an arrangement. */
export type Missing = MissingProvider | MissingAgent | MissingModel | MissingEnvironment | MissingArrangement;

/** What the person is told about the environment they did not choose by hand: the default that stands, or why it does not. */
export type EnvironmentNote =
  /** The dialog starts on the default environment that a place above the topic set. */
  | { kind: 'inherited'; from: NodeRef | null }
  /** A default is set and cannot be used by this person, so what stands instead is said with the reason. */
  | { kind: 'unusable'; name: string | null; reason: string; from: NodeRef | null }
  /** A default is set, and the place's New threads setting gives every thread its own environment, so it is not used. */
  | { kind: 'fresh'; name: string | null };

/** A profile the person wanted that the environment shut, and what stands in its place. */
export interface AgentHere {
  /** The profile that was picked, or the place's default, or the one last used. */
  wanted: AgentRow;
  /** The profile that is used instead, when another can run there. */
  instead: AgentRow | null;
}

export interface Resolved {
  origins: Record<keyof Omit<Picks, 'newEnvironment' | 'pool'>, ChoiceOrigin>;
  providers: ProviderRow[];
  provider: ProviderRow | null;
  agents: AgentRow[];
  agent: AgentRow | null;
  /** The models the person may use on the provider. */
  models: ModelOption[];
  /** The models the provider lists that the person may not use, each with its reason. */
  closedModels: ModelOption[];
  model: ModelOption | null;
  efforts: string[];
  effort: string | null;
  /** The model pool the thread keeps instead of one model, when one is chosen and still fits the agent. */
  pool: BindingPool | null;
  /** The environments the person may use, in the server's order. */
  environments: BindingEnvironment[];
  /** The environment that exists and is chosen. */
  environment: BindingEnvironment | null;
  /** A new environment is made for the thread, from the defaults of the place. */
  fresh: boolean;
  newEnvironment?: NewPlacement;
  /** The default environment, said where the person did not choose; null where they chose or none is set. */
  environmentNote: EnvironmentNote | null;
  /** The profile the person wanted is shut by the environment, when it is: said beside the environment, with what stands instead. */
  agentHere: AgentHere | null;
  /** The environment that was chosen is not in the answer yet: it was made a moment ago and the answer is being asked again. */
  settling: boolean;
  /** Every arrangement of the profile on the provider, the ones that can be had first, in the server's order. */
  arrangements: ArrangementRow[];
  /** The one that is ticked, and so the one that is sent. */
  arrangement: ArrangementType | null;
  /** The one the server takes when none is named: the open one it ranks first. */
  defaultArrangement: ArrangementType | null;
  missing: Missing[];
  /** A harness that has not reported yet is in the way, which the next report puts right: the answer is asked again until it has. */
  waiting: boolean;
}

/** How the choices are filled in where the person has said nothing. */
export interface Mode {
  /** Fill a first setup from the usable choices when neither defaults nor a previous setup settle it. */
  suggest: boolean;
  /** An unavailable configured default needs a deliberate replacement, rather than a silent suggestion. */
  respectDefaults?: boolean;
  /** The person asking: an environment they own is suggested before those of others where nothing else decides. */
  viewer?: string | null;
}

/** A routing name remains a request value even when the provider reported no display name. */
export const modelName = (model: ModelOption): string => modelDisplayName(model.display_name);

/** The providers of an answer, those that can be chosen first, each with why not where it cannot. */
function providerRows(options: StartOptions): ProviderRow[] {
  const rows = options.providers.map((entry): ProviderRow => {
    const status = entry.provider.status;
    const why: ProviderWhy | null = !entry.usable ? { kind: 'reason', reason: entry.reason ?? 'no_use' } : status !== 'ready' && status !== 'exhausted' ? { kind: 'status', status } : null;
    return { id: entry.provider.id, entry, choosable: why === null, why, isDefault: options.defaults.provider_id === entry.provider.id };
  });
  return [...rows.filter((row) => row.choosable), ...rows.filter((row) => !row.choosable)];
}

function agentRows(provider: ProviderRow | null, options: StartOptions): AgentRow[] {
  return (provider?.entry.agents ?? []).map((entry) => ({
    id: entry.agent.id,
    entry,
    // The server says an agent is usable only where one of its arrangements can be had in the environment in question, and
    // the choice form of its answer leaves the arrangements of every agent but the default's out: there its word is taken.
    startable: entry.usable && entry.reason === null && (entry.arrangements.length === 0 || entry.arrangements.some((choice) => choice.available && choice.permitted)),
    unreported: entry.reason === 'harness_unreported' && entry.program_report?.status !== 'error',
    isDefault: options.defaults.agent_id === entry.agent.id,
  }));
}

/** Every arrangement in the server's order: the rank it gave, which puts the ones that can be had before the others. */
function arrangementRows(agent: AgentRow | null): ArrangementRow[] {
  return [...(agent?.entry.arrangements ?? [])]
    .sort((one, other) => one.rank - other.rank)
    .map((entry) => ({ type: entry.type, entry, open: entry.available && entry.permitted }));
}

/** The agent can be started with this provider: the server lists it as usable and one of its arrangements can be had. */
export function agentWorksOn(options: StartOptions, provider: ProviderRow, agentId: string | null | undefined): boolean {
  return agentId !== null && agentId !== undefined && agentRows(provider, options).some((row) => row.id === agentId && row.startable);
}

/** The agent's program speaks the provider's model interface itself: the way it would be placed there translates nothing. */
export function speaksNatively(options: StartOptions, provider: ProviderRow, agentId: string): boolean {
  const agent = agentRows(provider, options).find((one) => one.id === agentId);
  const translation = arrangementRows(agent ?? null).find((one) => one.open)?.entry.isolation.translation;
  return translation === undefined || translation === null;
}

/** The providers an agent can be started with, the ones that can be chosen: those where its program speaks natively (no
 * translation of the model's interface) first, a subscription before an API, then the server's order. */
export function providersForAgent(options: StartOptions, agentId: string): ProviderRow[] {
  const works = providerRows(options).filter((row) => row.choosable && agentWorksOn(options, row, agentId));
  const rank = (row: ProviderRow): number => (speaksNatively(options, row, agentId) ? 0 : 2) + (row.entry.provider.kind === 'subscription' ? 0 : 1);
  return works.map((row, at) => ({ row, at })).sort((a, b) => rank(a.row) - rank(b.row) || a.at - b.at).map(({ row }) => row);
}

/** The ways of an arrangement that the environment, not the provider or the policy, is what shuts. */
export const ENVIRONMENT_SHUT: readonly string[] = ['executor_missing', 'agent_not_on_that_machine', 'handed_over_elsewhere', 'colocation_impossible'];

/** The default environment, said where the person did not choose one by hand and a default is set. */
function noteOf(options: StartOptions, picks: Picks, environment: BindingEnvironment | null, shared: BindingEnvironment | null): EnvironmentNote | null {
  const named = options.default_environment ?? null;
  if (picks.environment !== null || named === null) return null;
  const row = options.environments.find((candidate) => candidate.environment.id === named.environment) ?? null;
  const name = row?.environment.name ?? null;
  if (options.environment_default === 'fresh') return { kind: 'fresh', name };
  if (row === null || named.reason !== null || !canUseEnvironment(row)) {
    return { kind: 'unusable', name, reason: named.reason ?? (row === null ? 'environment_not_seen' : 'closed'), from: named.from };
  }
  return environment !== null && environment === shared && named.from !== null ? { kind: 'inherited', from: named.from } : null;
}

/** The machine the environment in view runs on, worked out before the profile and provider are: the environment the person
 * named, else the place's shared default, else the one last used there. Null where none of these is on a machine. */
function hereMachine(options: StartOptions, picks: Picks, last: Picks): string | null {
  const usable = options.environments.filter(canUseEnvironment);
  const row = picks.environment !== null
    ? usable.find((candidate) => candidate.environment.id === picks.environment)
    : options.environment_default === 'shared'
      ? usable.find((candidate) => candidate.is_default) ?? usable.find((candidate) => candidate.environment.id === last.environment)
      : undefined;
  return row?.machine?.id ?? null;
}

/** The profile that was made for the person on that machine and can be started with a provider that may be chosen, the
 * first in the server's order: the program that is installed where the thread works. */
function agentOnMachine(options: StartOptions, choosable: ProviderRow[], machine: string | null): string | null {
  if (machine === null) return null;
  for (const row of choosable) {
    const found = agentRows(row, options).find((one) => one.startable && one.entry.agent.machine?.id === machine);
    if (found !== undefined) return found.id;
  }
  return null;
}

/** Works out what a thread would be bound to. */
export function resolve(options: StartOptions, requested: Picks, mode: Mode, last: Picks = NO_PICKS): Resolved {
  const missing: Missing[] = [];
  const defaults = options.defaults;
  const picks = { ...requested,
    ...(defaults.locks.provider ? { provider: defaults.provider_id } : {}),
    ...(defaults.locks.agent ? { agent: defaults.agent_id } : {}),
    ...(defaults.locks.model ? { model: defaults.model_name } : {}),
    ...(defaults.locks.effort ? { effort: defaults.effort } : {}),
  };

  const providers = providerRows(options);
  const choosable = providers.filter((row) => row.choosable);
  // The agent leads where the person has not chosen the provider: the one they pick (or, where the place names no provider, the
  // place's default agent and the one they used last with a provider that can still be chosen) is the first that some provider
  // can run; the provider is then the one they last used it with, the place's default where that works with it, a provider whose
  // model its program speaks natively (a subscription first), then any that runs it. A provider the person or the place chose
  // is kept, and a default that cannot be used is never replaced behind the person's back.
  const environments = options.environments.filter(canUseEnvironment);
  const mayMake = canCreateEnvironment(options);
  const choosingExisting = picks.environment === CHOOSE_EXISTING_ENVIRONMENT;
  const named = picks.environment !== null && picks.environment !== NEW_ENVIRONMENT && !choosingExisting;
  const kept = named ? (environments.find((candidate) => candidate.environment.id === picks.environment) ?? null) : null;
  // An environment that was made a moment ago is the person's choice before the answer lists it.
  const settling = named && !options.environments.some((candidate) => candidate.environment.id === picks.environment);
  const unavailable = named && !settling && kept === null;
  const shared = options.environment_default === 'shared' ? (environments.find((candidate) => candidate.is_default) ?? null) : null;
  const previousEnvironment = picks.environment === null && shared === null && options.environment_default === 'shared' ? environments.find((candidate) => candidate.environment.id === last.environment) ?? null : null;
  const viewer = mode.viewer ?? null;
  const hostFallback = picks.environment === null ? noHostEnvironment(options, viewer) : null;
  // What is pre-selected follows the place's own rule: its default environment where the person may use it, otherwise a new one.
  const fresh = !choosingExisting && !settling && !unavailable && kept === null && previousEnvironment === null && (picks.environment === NEW_ENVIRONMENT ? options.can_create.allowed : shared === null && mayMake);
  const environment = unavailable || picks.environment === NEW_ENVIRONMENT && !options.can_create.allowed ? null : kept ?? previousEnvironment ?? (fresh || settling ? null : (shared ?? hostFallback ?? (mode.suggest && !mode.respectDefaults ? (ownEnvironment(environments, viewer) ?? environments[0] ?? null) : null)));
  // The machine in question is the machine of the environment the thread will run in: the one the person picked, the place's
  // default, the one used last there, or the one suggested (their own): its program and its sign-in then lead together, so
  // that a thread suggested on a person's own machine is not suggested with another machine's program.
  const here = (fresh || settling ? null : environment?.machine?.id) ?? hereMachine(options, picks, last);
  const onMachine = agentOnMachine(options, choosable, here);
  const lastUsable = choosable.some((row) => row.id === last.provider) ? last.agent : null;
  const leadingAgent = defaults.locks.provider || choosable.some((row) => row.id === picks.provider) ? null
    // An environment the person picked in this dialog decides before the last use: the program on that environment's own machine
    // leads, so that a thread put on a second computer does not run the first computer's program with its tools sent across.
    : (picks.agent !== null ? [picks.agent] : defaults.provider_id === null ? [defaults.agent_id, kept !== null ? onMachine : null, lastUsable, onMachine] : []).find((id) => choosable.some((row) => agentWorksOn(options, row, id))) ?? null;
  const ledProvider = leadingAgent === null ? undefined
    : (last.agent === leadingAgent ? choosable.find((row) => row.id === last.provider && agentWorksOn(options, row, leadingAgent)) : undefined)
      ?? (leadingAgent === onMachine ? choosable.find((row) => row.entry.origin_machine?.id === here && agentWorksOn(options, row, leadingAgent)) : undefined)
      ?? choosable.find((row) => row.id === defaults.provider_id && agentWorksOn(options, row, leadingAgent))
      ?? providersForAgent(options, leadingAgent)[0];
  // Where neither the person nor the place decides, what is suggested is a provider with which a thread can be started: a
  // profile that can be started with it and a model that may be used. Among those, the one whose profile is on the machine
  // in question comes first, then the server's order. The provider used last is such a suggestion too: it yields when nothing
  // can start with it now. A provider with which nothing can start is suggested only when no provider is better, and the form
  // then says what is missing.
  const starts = (row: ProviderRow): boolean => agentRows(row, options).some((one) => one.startable)
    && modelsForPurpose(row.entry.models, 'generation').some((candidate) => candidate.allowed);
  const suggesting = mode.suggest && (!mode.respectDefaults || defaults.provider_id === null);
  // Nothing can be started with any provider, and the one the person used last is listed but cannot be chosen now (its
  // sign-in is gone, say): the form says why of that one, and suggests no provider with which no agent can start.
  const lastRow = providers.find((row) => row.id === last.provider) ?? null;
  const lastIsWhy = suggesting && lastRow !== null && !lastRow.choosable && !choosable.some(starts);
  const startsHere = here === null ? undefined : choosable.find((row) => starts(row) && agentRows(row, options).some((one) => one.startable && one.entry.agent.machine?.id === here));
  const provider = defaults.locks.provider ? choosable.find((row) => row.id === defaults.provider_id) ?? null
    : ledProvider ?? choosable.find((row) => row.id === picks.provider) ?? choosable.find((row) => row.id === defaults.provider_id)
      ?? choosable.find((row) => row.id === last.provider && starts(row)) ?? (suggesting ? startsHere ?? choosable.find(starts) : undefined)
      ?? choosable.find((row) => row.id === last.provider) ?? (suggesting && !lastIsWhy ? choosable[0] : undefined) ?? null;
  // Do not borrow another provider's profile/model/consent when a place default wins.
  const previous = provider?.id === last.provider ? last : NO_PICKS;
  if (provider === null) {
    missing.push({
      kind: 'provider',
      unusable: providers.find((row) => row.isDefault && !row.choosable) ?? (lastIsWhy ? lastRow : null),
      lastUsed: lastIsWhy && !providers.some((row) => row.isDefault && !row.choosable),
      defaultSet: defaults.provider_id !== null,
      none: choosable.length === 0,
    });
  }

  const agents = agentRows(provider, options);
  const startable = agents.filter((row) => row.startable);
  // A profile the place defaults to that cannot be used is not swapped for another behind its back: the inline starter asks, and waits where it has not reported.
  const defaultBlocked = agents.some((row) => row.isDefault && !row.startable);
  // A provider that offers one profile only has nothing to choose: that profile is the one.
  const agent =
    provider === null
      ? null
      : defaults.locks.agent && defaults.agent_id !== null ? startable.find((row) => row.id === defaults.agent_id) ?? null : (startable.find((row) => row.id === picks.agent) ?? startable.find((row) => row.id === defaults.agent_id) ?? startable.find((row) => row.id === leadingAgent) ?? startable.find((row) => row.id === previous.agent) ?? startable.find((row) => row.id === onMachine) ?? ((startable.length === 1 && !defaultBlocked) || (mode.suggest && (!mode.respectDefaults || !defaultBlocked)) ? startable[0] : undefined) ?? null);
  if (provider !== null && agent === null) {
    const unusable = agents.find((row) => row.isDefault && !row.startable) ?? null;
    missing.push({
      kind: 'agent',
      // The profile the place defaults to has not reported, or none of them has: what is waited for, with nothing offered that cannot run.
      unreported: unusable?.unreported ?? (startable.length === 0 && agents.some((row) => row.unreported)),
      unusable,
      none: agents.length === 0,
    });
  }

  const models = modelsForPurpose(provider?.entry.models ?? [], 'generation').filter((candidate) => candidate.allowed);
  const closedModels = (provider?.entry.models ?? []).filter((candidate) => !candidate.allowed);
  // The same for the model: one the place names that cannot be had is not replaced by the only one that can.
  const modelBlocked = defaults.model_name !== null && !models.some((candidate) => candidate.model_name === defaults.model_name);
  const model =
    provider === null
      ? null
      : defaults.locks.model && defaults.model_name !== null ? models.find((candidate) => candidate.model_name === defaults.model_name) ?? null : (models.find((candidate) => candidate.model_name === picks.model) ?? models.find((candidate) => candidate.model_name === defaults.model_name) ?? models.find((candidate) => candidate.model_name === previous.model) ?? ((models.length === 1 && !modelBlocked) || (mode.suggest && (!mode.respectDefaults || !modelBlocked)) ? models[0] : undefined) ?? null);
  if (provider !== null && model === null) missing.push({ kind: 'model', none: models.length === 0 });

  const efforts = model?.parameters.efforts ?? [];
  const effort = defaults.locks.effort && defaults.effort !== null ? defaults.effort :
    efforts.length === 0
      ? null
      : efforts.includes(picks.effort ?? '')
        ? picks.effort
        : efforts.includes(defaults.effort ?? '')
          ? defaults.effort
          : model?.model_name === previous.model && efforts.includes(previous.effort ?? '') ? previous.effort : (model?.parameters.default_effort ?? efforts[0] ?? null);

  if (defaults.locks.effort && defaults.effort !== null && !efforts.includes(defaults.effort) && model !== null) missing.push({ kind: 'model', none: false });
  if (!fresh && !settling && environment === null) missing.push({ kind: 'environment' });
  if (fresh && !mayMake) missing.push({ kind: 'environment' });

  const arrangements = arrangementRows(agent);
  const open = arrangements.filter((row) => row.open);
  const defaultArrangement = open[0]?.type ?? null;
  // Optional placement follows the current place/provider preference; an old setup is not new credential consent.
  const arrangement = picks.arrangement ?? defaultArrangement;
  const selectedArrangement = arrangements.find((row) => row.type === arrangement);
  if (provider !== null && agent !== null && selectedArrangement?.open !== true) missing.push({ kind: 'arrangement', first: selectedArrangement ?? (picks.arrangement === null ? arrangements[0] ?? null : null) });

  const wantedAgent = agents.find((row) => row.id === (picks.agent ?? defaults.agent_id ?? previous.agent)) ?? null;
  const shutHere = wantedAgent !== null && !wantedAgent.startable
    && wantedAgent.entry.arrangements.some((choice) => !(choice.available && choice.permitted) && ENVIRONMENT_SHUT.includes(choice.reason ?? ''));
  const agentHere: AgentHere | null = wantedAgent === null || !shutHere ? null : { wanted: wantedAgent, instead: agent !== null && agent.id !== wantedAgent.id ? agent : null };
  const waiting = missing.some((entry) => entry.kind === 'agent' && entry.unreported);
  const origin = (value: string | null | undefined, picked: string | null, configured: string | null, remembered: string | null): ChoiceOrigin =>
    (value === null || value === undefined) ? null : value === picked ? null : value === configured ? 'topic_default' : value === remembered ? 'last_used' : 'suggested';
  const pool = picks.pool === undefined || picks.pool === null || provider === null || agent === null ? null
    : (options.pools ?? []).find((entry) => entry.pool.id === picks.pool && entry.fits.some((member) => member.provider_id === provider.id && member.agent_ids.includes(agent.id))) ?? null;
  const origins: Resolved['origins'] = {
    provider: origin(provider?.id, requested.provider, defaults.provider_id, defaults.locks.provider ? null : last.provider),
    agent: origin(agent?.id, requested.agent, defaults.agent_id, previous.agent),
    model: origin(model?.model_name, requested.model, defaults.model_name, previous.model),
    effort: origin(effort, requested.effort, defaults.effort, model?.model_name === previous.model ? previous.effort : null),
    environment: fresh ? picks.environment === NEW_ENVIRONMENT ? null : 'topic_default' : environment === null ? null
      : environment.environment.id === picks.environment ? null : environment === shared ? 'shared_default' : environment === previousEnvironment ? 'last_used' : 'suggested',
    arrangement: origin(arrangement, picks.arrangement, null, null),
  };
  return {
    origins,
    providers,
    provider,
    agents,
    agent,
    models,
    closedModels,
    model,
    efforts,
    effort,
    pool,
    environments,
    environment,
    fresh,
    ...(fresh && picks.newEnvironment !== undefined ? { newEnvironment: namedEnvironment(picks.newEnvironment) } : {}),
    environmentNote: noteOf(options, picks, environment, shared),
    agentHere,
    settling,
    arrangements,
    arrangement,
    defaultArrangement,
    missing,
    waiting,
  };
}

/** The settings a person's choice would write as the defaults of a place: those that differ from what the place has already. */
export function settingsToKeep(options: StartOptions, resolved: Resolved): { key: string; value: string }[] {
  const defaults = options.defaults;
  const wanted: { key: string; value: string | null; was: string | null }[] = [
    { key: 'agent.default_provider_id', value: resolved.provider?.id ?? null, was: defaults.provider_id },
    { key: 'agent.default_agent_id', value: resolved.agent?.id ?? null, was: defaults.agent_id },
    { key: 'agent.model', value: resolved.model?.model_name ?? null, was: defaults.model_name },
    { key: 'agent.effort', value: resolved.effort, was: defaults.effort },
  ];
  return wanted.flatMap((entry) => (entry.value === null || entry.value === entry.was ? [] : [{ key: entry.key, value: entry.value }]));
}

/** Whether something is yet to be chosen that the place could have decided: a provider, a profile or a model. */
export function missesDefault(resolved: Resolved): boolean {
  return resolved.missing.some((entry) => entry.kind === 'provider' || entry.kind === 'agent' || entry.kind === 'model');
}

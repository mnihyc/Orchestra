/** Provider, profile, model and effort the result runs on.
 *
 * What a thread runs on, chosen with the controls of the box of a thread: the models of every provider the person may
 * use, in groups under the providers' names (so that choosing a model chooses its provider; the providers that cannot be
 * used come last, with the reason), the agent profile that works with that provider, the effort of the model, and how
 * agent and provider are placed. A model and an effort alone are settings of the thread and need no change of what it
 * runs on. A model chosen on the current provider is saved as that setting; a fork carries it into the new thread.
 */
import { useQuery } from '@tanstack/react-query';
import type { TFunction } from 'i18next';
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { agentsQuery, providerModelsQuery, providersQuery } from '@/api/resources';
import { hostChoiceTarget } from '@/features/resources/pools/hostTarget';
import { startOptionsQuery, threadBindingOptionsQuery } from '@/api/start';
import type { Agent, BindingPool, ModelOption, Provider, ProviderModel, Thread } from '@/generated/api-types';
import { agentChoicesOf, type AgentChoice, AgentChip } from '@/features/composer/BindingLists';
import { effortGroups } from '@/features/composer/modelRows';
import { ChoiceChip } from '@/features/composer/PickList';
import { ProviderModelChip, providerModelsOf } from '@/features/composer/ProviderModelChip';
import { choiceOption } from '@/i18n/choices';
import { arrangementWhy } from '@/features/start/words';
import { RadioGroup } from '@/ui/RadioGroup';
import { ProviderArrangementChoice } from '@/features/start/Arrangement';
import { providerLabels } from '@/features/resources/providers/labels';
import { ResourceCreationActions } from '@/features/resources/ResourceCreation';
import type { AutomaticRuns, Choices } from '@/features/change/choices';
import { effortLabel, modelLabel } from '@/features/change/modelLabel';
import { useFocusFirst } from '@/features/change/Sentence';
import { ErrorState } from '@/ui/ErrorState';
import { StateLine } from '@/ui/StateLine';
import { InlineAlert } from '@/ui/InlineAlert';

/** Whether the harness of a profile has said what it is: until it has, no thread can be placed on it. */
export const hasReported = (agent: Agent): boolean => {
  const descriptor: unknown = agent.descriptor;
  return typeof descriptor === 'object' && descriptor !== null && Object.keys(descriptor).length > 0;
};

/** What the thread runs on after the choices: the same as now wherever nothing was chosen. */
export interface Runs {
  providerId: string;
  agentId: string;
  model: string | null;
  effort: string | null;
}

export function runsOf(choices: Choices, thread: Thread): Runs {
  return {
    providerId: choices.providerId ?? thread.binding?.provider.id ?? '',
    agentId: choices.agentId ?? thread.binding?.agent.id ?? '',
    model: choices.model ?? thread.model,
    effort: choices.effort === undefined ? thread.effort : choices.effort,
  };
}

/** Whether what the thread runs on is another provider or profile than now: the model and effort are then chosen again. */
export const movesRuns = (choices: Choices): boolean => choices.providerId !== null || choices.agentId !== null;

/**
 * Keep the currently selected profile when the provider offers it and it has reported its support;
 * otherwise choose the first available profile. `null` represents the thread's original profile.
 */
export function agentFor(provider: Provider | undefined, agents: readonly Agent[], thread: Thread, current = thread.binding?.agent.id): string | null {
  const chosen = chosenProfileFor(provider, agents, current);
  return chosen === undefined || chosen.id === thread.binding?.agent.id ? null : chosen.id;
}

function chosenProfileFor(provider: Provider | undefined, agents: readonly Agent[], current: string | undefined): Agent | undefined {
  const profiles = profilesFor(provider, agents).filter(hasReported);
  return profiles.find((agent) => agent.id === current) ?? profiles[0];
}

/** Facts about the profile default, recorded when the selector actually applies it. */
export function automaticProfileFor(provider: Provider | undefined, agents: readonly Agent[], thread: Thread, current = thread.binding?.agent.id): AutomaticRuns {
  const previous = agents.find((agent) => agent.id === current);
  const chosen = chosenProfileFor(provider, agents, current);
  if (provider === undefined || chosen === undefined) return {};
  const keeper = provider.protocols.length === 0 && provider.agent?.id === chosen.id;
  return { profile: { providerId: provider.id, agentId: chosen.id,
    by: keeper ? 'keeper' : chosen.id === current ? 'retained' : 'first',
    previous: chosen.id === current ? null : previous?.disabled === true ? 'disabled' : previous !== undefined && !hasReported(previous) ? 'unreported' : keeper ? 'keeper' : 'unavailable' } };
}

/** Refused readable profiles stay in the picker; this does not replace native compatibility review. */
function profileWhy(provider: Provider | undefined, agent: Agent, t: TFunction): string | null {
  if (agent.disabled) return t('change.runs.unavailable.profileDisabled');
  if (!hasReported(agent)) return t('start.agent.unreported');
  const keeper = provider?.protocols.length === 0 ? provider.agent?.id : undefined;
  if (keeper !== undefined && agent.id !== keeper) return t('change.runs.unavailable.keeper');
  return null;
}

/** The same fallback the selector uses, together with its actual origin. */
function effortFor(model: Pick<ProviderModel, 'model_name' | 'parameters'>, previous: string | null, providerId: string): { effort: string | null; origin: NonNullable<AutomaticRuns['effort']> } {
  const takes = model.parameters.efforts ?? [];
  const retained = previous !== null && takes.includes(previous);
  const effort = takes.length === 0 ? null : retained ? previous : (model.parameters.default_effort ?? takes[0] ?? null);
  return { effort, origin: { providerId, model: model.model_name, value: effort,
    by: model.parameters.efforts === null || model.parameters.efforts === undefined ? 'unreported' : takes.length === 0 ? 'none' : retained ? 'retained' : model.parameters.default_effort !== null && model.parameters.default_effort !== undefined ? 'default' : 'first', replaced: effort !== previous } };
}

/** One status beside the choice it explains, without repeating that control's label. */
function AutomaticChoice({ kind, origins, runs, caption = false }: { kind: keyof AutomaticRuns; origins: AutomaticRuns | undefined; runs: Runs; caption?: boolean }) {
  const { t } = useTranslation();
  let message;
  const profile = origins?.profile, model = origins?.model, effort = origins?.effort;
  if (kind === 'profile' && profile?.providerId === runs.providerId && profile.agentId === runs.agentId) {
    message = <>{t(`change.runs.automatic.profile.${profile.by}`)}{profile.previous !== null && <> · {t(`change.runs.automatic.previousProfile.${profile.previous}`)}</>}</>;
  } else if (kind === 'model' && model?.providerId === runs.providerId && model.model === runs.model) {
    message = <>{t(`change.runs.automatic.model.${model.by}`)}{model.replaced && <> · {t('change.runs.automatic.previousModel')}</>}</>;
  } else if (kind === 'effort' && effort?.providerId === runs.providerId && effort.model === runs.model && effort.value === runs.effort) {
    message = <>{t(`change.runs.automatic.effort.${effort.by}`)}{effort.replaced && <> · {t('change.runs.automatic.previousEffort')}</>}</>;
  } else return null;
  return <div data-automatic-runs={kind}><StateLine compact className="text-text-muted"
    title={caption ? t('change.runs.effort') : undefined} message={message} /></div>;
}

/** Why a provider cannot be chosen, in words; `null` for one that can. */
function providerWhy(provider: Provider, usable: boolean, t: TFunction): string | null {
  if (provider.status !== 'ready' && provider.status !== 'exhausted') return t(`start.provider.status.${provider.status}`);
  if (!usable) return t('start.provider.notYours', { owner: provider.owner.display_name });
  return null;
}

/** A native-only provider keeps its keeper profile; a forwarded declaration leaves compatibility to the ordinary arrangement review. */
export function profilesFor(provider: Provider | undefined, agents: readonly Agent[]): Agent[] {
  const live = agents.filter((agent) => !agent.disabled);
  const keeper = provider?.protocols.length === 0 ? provider.agent?.id : undefined;
  return keeper === undefined ? live : live.filter((agent) => agent.id === keeper);
}

/**
 * Another provider or profile takes a model of its own: the thread's where the provider lists it, else the first, and the effort
 * that goes with it. It is chosen here, in the dialog that holds the choices and not in the editor that shows them, so that a
 * provider that was chosen for the person (the next one, for a thread held back by its provider) has its model too while the
 * editor is closed.
 */
export function useModelFor(thread: Thread, choices: Choices, onChange: (patch: Partial<Choices>) => void, enabled = true, prefer: string | null = null): readonly ProviderModel[] {
  const runs = runsOf(choices, thread);
  const models = useQuery({ ...providerModelsQuery(runs.providerId), enabled: enabled && runs.providerId !== '' });
  useEffect(() => {
    if (!enabled || !movesRuns(choices) || models.isError) return;
    const listed = (models.data ?? []).filter((candidate) => candidate.enabled);
    if (listed.length === 0 || choices.model !== null && listed.some((candidate) => candidate.model_name === runs.model)) return;
    const wanted = prefer === null ? undefined : listed.find((candidate) => candidate.model_name === prefer);
    const keep = wanted ?? listed.find((candidate) => candidate.model_name === thread.model);
    const next = keep ?? listed[0];
    if (next === undefined) return;
    const { effort, origin } = effortFor(next, thread.effort, runs.providerId);
    // Materialize a retained routing name too; provenance stays local to this form.
    onChange({ model: next.model_name, effort, automaticRuns: { ...choices.automaticRuns,
      model: { providerId: runs.providerId, model: next.model_name, by: keep === undefined ? 'first' : 'retained', replaced: next.model_name !== runs.model },
      effort: origin } });
  }, [enabled, choices, models.data, models.isError, runs.model, runs.providerId, thread.model, thread.effort, onChange, prefer]);
  return models.data ?? [];
}

export interface RunsOnProps {
  thread: Thread;
  choices: Choices;
  destinationTopic?: string | undefined;
  onChange: (patch: Partial<Choices>) => void;
  focus?: boolean;
  /** A compact switch shows only the automatic profile explanation. */
  compact?: boolean;
}

export function RunsOn(props: RunsOnProps) {
  if (props.destinationTopic !== undefined) return <DestinationRuns {...props} topic={props.destinationTopic} />;
  return <CurrentRuns {...props} />;
}

/** A moved thread is created in its target topic. Its model and profile offers belong to that topic and placement. */
function DestinationRuns({ thread, topic, choices, onChange }: RunsOnProps & { topic: string }) {
  const { t } = useTranslation();
  const where = choices.where;
  const environment = where.kind === 'same' ? thread.environment?.id ?? null : where.kind === 'use' ? where.id || null : 'new';
  const options = useQuery(startOptionsQuery(topic, environment, undefined, where.kind === 'new' ? { host_id: where.hostId === null ? null : hostChoiceTarget(where.hostId) } : undefined));
  const runs = runsOf(choices, thread);
  const providers = options.data?.providers ?? [];
  const selected = providers.find((entry) => entry.provider.id === runs.providerId);
  const agentChoices = agentChoicesOf({ providers }, runs.providerId);
  const model = selected?.models.find((entry) => entry.model_name === runs.model);
  const arrangements = selected?.agents.find((entry) => entry.agent.id === runs.agentId)?.arrangements ?? [];
  if (options.isError) return <ErrorState compact error={options.error} onRetry={() => void options.refetch()} />;
  return <div className="flex flex-wrap items-center gap-2" data-change-runs>
    <ProviderModelChip what={t('composer.model.chip')} searchLabel={t('composer.model.find')}
      providers={providerModelsOf({ providers })} pending={options.isPending} current={{ provider: runs.providerId, model: runs.model }}
      name={modelLabel(runs.model, selected?.models ?? [], runs.providerId === thread.binding?.provider.id ? thread.model_display : null, t)}
      onModel={(provider, option, close) => {
        const offered = providers.find((row) => row.provider.id === provider.id && row.usable);
        if (offered === undefined || !option.allowed) return;
        const agent = offered.agents.find((row) => row.usable && row.agent.id === runs.agentId) ?? offered.agents.find((row) => row.usable);
        onChange({ providerId: provider.id, agentId: agent?.agent.id ?? choices.agentId, model: option.model_name,
          effort: effortFor(option, runs.effort, provider.id).effort, arrangement: null });
        close();
      }} />
    <AgentChip choices={agentChoices} value={runs.agentId} pending={options.isPending}
      provider={selected?.provider.name ?? thread.binding?.provider.name ?? ''}
      name={agentChoices.find((row) => row.id === runs.agentId)?.name ?? thread.binding?.agent.name ?? ''}
      onChoose={(agent) => onChange({ agentId: agent.id, model: runs.model })} />
    {model !== undefined && (model.parameters.efforts?.length ?? 0) > 0 && <ChoiceChip what={t('change.runs.effort')} value={effortLabel(runs.effort, t) ?? ''} control="effort"
      groups={effortGroups(model, runs.effort, t)} onChoose={(row, close) => { onChange({ effort: row.id, model: runs.model }); close(); }} />}
    {movesRuns(choices) && arrangements.length > 0 && <details className="basis-full text-sm">
      <summary className="cursor-default rounded-sm text-text-muted">{t('change.runs.arrangement')}</summary>
      <RadioGroup label={t('start.arrangement.label')} variant="list" presentation="compact" value={choices.arrangement ?? ''}
        onValueChange={(value) => onChange({ arrangement: value === '' ? null : value })}
        options={[{ value: '' as const, ...choiceOption(t, 'arrangement.default') }, ...arrangements.map((entry) => ({
          value: entry.type, ...choiceOption(t, `arrangement.${entry.type}`), disabled: entry.available && entry.permitted ? false : arrangementWhy(entry, t),
        }))]} />
    </details>}
  </div>;
}

function CurrentRuns({ thread, choices, onChange, focus = false, compact = false }: RunsOnProps) {
  const { t } = useTranslation();
  const usable = useQuery(providersQuery('usable'));
  const everything = useQuery(providersQuery('all'));
  const agents = useQuery(agentsQuery());
  const runs = runsOf(choices, thread);
  const moved = movesRuns(choices);
  const [arrangementOpen, setArrangementOpen] = useState(false);
  // The agent that went with a change of provider, said in one line under the controls.
  const [agentNotice, setAgentNotice] = useState<string | null>(null);
  // The models of every provider the person may choose, grouped under the providers' names: the choice of a model is the choice of its provider.
  const wide = useQuery(threadBindingOptionsQuery(thread.id));

  // The pool the thread is to keep: the one chosen here, else the one it is bound to while no model is chosen.
  const keptId = choices.poolId ?? (!moved && choices.model === null ? thread.binding?.model_pool?.id ?? null : null);
  const keptPool = keptId === null ? null : (wide.data?.pools ?? []).find((entry) => entry.pool.id === keptId) ?? null;

  const usableIds = new Set((usable.data ?? []).map((provider) => provider.id));
  const known = [...new Map([...(everything.data ?? []), ...(usable.data ?? [])].map((provider) => [provider.id, provider])).values()];
  const names = providerLabels([...new Map([
    ...(everything.isFetchedAfterMount && !everything.isError ? everything.data ?? [] : []),
    ...(usable.isFetchedAfterMount && !usable.isError ? usable.data ?? [] : []),
  ].map((candidate) => [candidate.id, candidate])).values()], new Map());
  const ready = known.filter((provider) => usableIds.has(provider.id) && (provider.status === 'ready' || provider.status === 'exhausted'));
  const provider = known.find((candidate) => candidate.id === runs.providerId);
  const offered = profilesFor(provider, agents.data ?? []);

  const models = useQuery({ ...providerModelsQuery(runs.providerId), enabled: runs.providerId !== '' });
  const listed = models.data ?? [];
  const model = listed.find((candidate) => candidate.model_name === runs.model);
  const efforts = model?.parameters.efforts ?? [];
  const waiting = everything.isPending || agents.isPending || (runs.providerId !== '' && models.isPending);
  const ref = useFocusFirst<HTMLDivElement>(focus && !everything.isPending && !agents.isPending);
  const agentName = (id: string): string => agents.data?.find((candidate) => candidate.id === id)?.name ?? (id === thread.binding?.agent.id ? thread.binding.agent.name : '');
  const providerName = provider === undefined ? thread.binding?.provider.name ?? '' : names.get(provider.id) ?? provider.name;
  const fitting = new Set(profilesFor(provider, agents.data ?? []).map((agent) => agent.id));
  const agentChoices: AgentChoice[] = (agents.data ?? []).map((agent) => ({ id: agent.id, name: agent.name, fits: fitting.has(agent.id), usable: profileWhy(provider, agent, t) === null,
    reason: agent.disabled ? 'disabled' : !hasReported(agent) ? 'harness_unreported' : null }));
  const chooseAgent = (agentId: string) => {
    const agent = agents.data?.find((candidate) => candidate.id === agentId);
    if (agent === undefined || profileWhy(provider, agent, t) !== null) return;
    const { profile: _profile, ...automaticRuns } = choices.automaticRuns ?? {};
    setAgentNotice(null);
    onChange({ agentId: agentId === thread.binding?.agent.id ? null : agentId, automaticRuns });
  };
  // A model chosen lets go of the pool chosen here; where none was, the request carries no pool and the server lets go of the one the thread had.
  const letGoOfPool = choices.poolId === null ? {} : { poolId: null };
  const chooseModel = (chosen: { id: string }, option: ModelOption, close: () => void) => {
    const compatible = offered.some((agent) => agent.id === runs.agentId && profileWhy(provider, agent, t) === null);
    const agentSettled = choices.agentId !== null || runs.providerId === thread.binding?.provider.id || compatible;
    if (chosen.id === runs.providerId && agentSettled) {
      // A deliberate profile stays selected; an automatic draft first needs a compatible profile.
      const { effort, origin } = effortFor(option, runs.effort, chosen.id);
      const { model: _model, effort: _effort, ...kept } = choices.automaticRuns ?? {};
      // The model that serves a pool-bound thread is not its choice: choosing it lets go of the pool.
      const unchanged = !moved && option.model_name === thread.model && (thread.binding?.model_pool ?? null) === null;
      onChange({ model: unchanged ? null : option.model_name, effort: unchanged ? undefined : effort, ...letGoOfPool, automaticRuns: unchanged ? kept : { ...kept, effort: origin } });
      close();
      return;
    }
    const next = known.find((candidate) => candidate.id === chosen.id);
    if (next === undefined || !usableIds.has(next.id) || providerWhy(next, true, t) !== null) return;
    const agentId = agentFor(next, agents.data ?? [], thread, runs.agentId);
    const same = next.id === thread.binding?.provider.id;
    if (same && agentId === null) {
      setAgentNotice(null);
      onChange({ providerId: null, agentId: null, model: null, effort: undefined, arrangement: null, ...letGoOfPool, automaticRuns: {} });
      close();
      return;
    }
    const selected = agentId ?? thread.binding?.agent.id ?? '';
    setAgentNotice(selected === runs.agentId ? null : t('composer.pick.agent.changed', { agent: agentName(selected), was: agentName(runs.agentId), provider: names.get(next.id) ?? next.name }));
    const { effort, origin } = effortFor(option, runs.effort, next.id);
    const { model: _model, effort: _effort, ...kept } = choices.automaticRuns ?? {};
    const automaticRuns = next.id === runs.providerId && selected === runs.agentId ? kept : automaticProfileFor(next, agents.data ?? [], thread, runs.agentId);
    onChange({ providerId: next.id === thread.binding?.provider.id ? null : next.id, agentId, model: option.model_name, effort, arrangement: next.id === runs.providerId ? choices.arrangement : null, ...letGoOfPool, automaticRuns: { ...automaticRuns, effort: origin } });
    close();
  };
  // A pool begins on one of its members: the first the chosen agent can run, which the policy replaces at each turn's start.
  const choosePool = (pool: BindingPool, close: () => void) => {
    const member = pool.fits.find((entry) => entry.agent_ids.includes(runs.agentId)) ?? pool.fits[0];
    const entry = member === undefined ? undefined : wide.data?.providers.find((row) => row.provider.id === member.provider_id);
    const option = entry?.models.find((candidate) => candidate.model_name === member?.model_name);
    if (member === undefined || entry === undefined || option === undefined) return;
    const agentId = member.agent_ids.includes(runs.agentId) ? runs.agentId : member.agent_ids[0] ?? runs.agentId;
    const { effort, origin } = effortFor(option, runs.effort, member.provider_id);
    setAgentNotice(null);
    onChange({ providerId: member.provider_id === thread.binding?.provider.id ? null : member.provider_id, agentId: agentId === thread.binding?.agent.id ? null : agentId, model: option.model_name, effort, arrangement: null, poolId: pool.pool.id, automaticRuns: { effort: origin } });
    close();
  };

  return (
    <div ref={ref} className="flex flex-col gap-3" data-change-runs>
      {waiting && <p className="text-sm text-text-muted">{t('changeCompact.loadingRuntime')}</p>}
      {everything.isError && <ErrorState compact error={everything.error} onRetry={() => { void everything.refetch(); }} retrying={everything.isFetching} />}
      {usable.isError && <ErrorState compact error={usable.error} onRetry={() => { void usable.refetch(); }} retrying={usable.isFetching} />}
      {agents.isError && <ErrorState compact error={agents.error} onRetry={() => { void agents.refetch(); }} retrying={agents.isFetching} />}
      {wide.isError && <ErrorState compact error={wide.error} onRetry={() => { void wide.refetch(); }} retrying={wide.isFetching} />}
      {everything.isPending || everything.isError && known.length === 0 ? null : known.length === 0 ? (
        <InlineAlert tone="warning">{t('start.provider.none')}</InlineAlert>
      ) : (
        <div className="flex min-w-0 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <ProviderModelChip what={t('composer.model.chip')} searchLabel={t('composer.model.find')} providers={wide.data === undefined ? [] : providerModelsOf(wide.data)} pending={wide.isPending} failed={wide.isError}
              current={{ provider: runs.providerId, model: runs.model }} name={keptPool === null ? modelLabel(runs.model, listed, runs.providerId === thread.binding?.provider.id ? thread.model_display : null, t) : keptPool.pool.name}
              onModel={chooseModel} pools={wide.data?.pools ?? []} agent={runs.agentId} currentPool={keptPool?.pool.id ?? null} onPool={choosePool} />
            {(moved || choices.model !== null) && efforts.length > 0 && <ChoiceChip what={t('change.runs.effort')} value={effortLabel(runs.effort, t) ?? ''} control="effort"
              groups={effortGroups(model, runs.effort, t)} onChoose={(row, close) => {
                const { effort: _effort, ...automaticRuns } = choices.automaticRuns ?? {};
                onChange({ effort: row.id, automaticRuns });
                close();
              }} />}
            <AgentChip choices={agentChoices} value={runs.agentId} name={agentName(runs.agentId)} provider={providerName} pending={agents.isPending} onChoose={(agent) => chooseAgent(agent.id)} />
          </div>
          {agentNotice !== null && <p role="status" className="text-sm text-text-muted" data-agent-notice>{agentNotice}</p>}
          {models.isError && <ErrorState compact error={models.error} onRetry={() => { void models.refetch(); }} retrying={models.isFetching} />}
          {!models.isPending && !models.isError && runs.providerId !== '' && listed.length === 0 && <StateLine compact message={t('start.model.none')} />}
          <AutomaticChoice kind="profile" origins={choices.automaticRuns} runs={runs} />
          {!compact && <AutomaticChoice kind="model" origins={choices.automaticRuns} runs={runs} />}
          {!compact && <AutomaticChoice kind="effort" origins={choices.automaticRuns} runs={runs} />}
        </div>
      )}
      {!waiting && (ready.length === 0 || !offered.some(hasReported)) && <ResourceCreationActions onReadChoices={(kind) => { if (kind === 'providers') void usable.refetch(); else void agents.refetch(); }} />}
      {moved && provider !== undefined && (
        <details className="text-sm" onToggle={(event) => setArrangementOpen(event.currentTarget.open)}>
          <summary className="cursor-default rounded-md text-text-muted select-none hover:text-text">{t('change.runs.arrangement')}</summary>
          <div className="mt-2">
            {arrangementOpen && <ProviderArrangementChoice provider={provider} value={choices.arrangement} onChange={(arrangement) => onChange({ arrangement })} />}
          </div>
        </details>
      )}
    </div>
  );
}

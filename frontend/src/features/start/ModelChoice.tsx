/** What a thread that is about to start runs with, chosen with the controls of the box of a thread: the models of every provider the person may use, in groups under the providers' names (so that a model is the choice of its provider), the effort of the chosen model, and the agent that works with that provider.
 *
 * A change of model to one of another provider keeps the agent where it still works with that provider and otherwise
 * takes the first that does, and one line says so. A list of more than eight rows has search, and its own scroll.
 */
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';

import type { StartOptions } from '@/api/start';
import { type AgentChoice, AgentChip, agentAfterProvider, agentChangedWords, agentChoicesOf, type ProviderChoice, refusalOf } from '@/features/composer/BindingLists';
import { effortGroups, optionName } from '@/features/composer/modelRows';
import { ChoiceChip } from '@/features/composer/PickList';
import { ProviderModelChip, providerModelsOf } from '@/features/composer/ProviderModelChip';
import { effortDisplayName } from '@/features/models/names';
import { FactDisclosureBody } from '@/ui/FactDisclosure';
import { offeredChoice } from '@/i18n/choices';
import { SourceSettingLink } from '@/features/settings/SourceSettingLink';
import type { ApprovalDefaultResolution, BindingPool, ModelOption } from '@/generated/api-types';

import { agentWorksOn, modelName, type Picks, providersForAgent, type Resolved, speaksNatively } from './choices';

/** The agents of one provider as the dialog may start them: what the server lists for it, those that cannot be started marked. */
function agentsOf(options: StartOptions, resolved: Resolved, providerId: string): AgentChoice[] {
  return agentChoicesOf(options, providerId).map((choice) => {
    const row = resolved.agents.find((one) => one.id === choice.id && resolved.provider?.id === providerId);
    return row === undefined || !choice.fits ? choice : { ...choice, usable: row.startable };
  });
}

/** The line under the choices that says what an earlier choice changed: said at once, or, where the model was changed with the
 * agent, in the name of the model that stands now. */
export type AgentNotice = string | { agent: string } | null;
export function agentNoticeWords(notice: AgentNotice, resolved: Resolved, t: TFunction): string | null {
  if (notice === null || typeof notice === 'string') return notice;
  return resolved.model === null ? null : t('start.agent.modelChanged', { model: modelName(resolved.model), agent: notice.agent });
}

/** Every agent a provider can run with, not only those of the provider that is chosen: the agent leads, so none is shut for
 * the sake of the model, and choosing one the provider does not run changes the provider and model to ones that do. */
export function leadingAgents(options: StartOptions, resolved: Resolved): AgentChoice[] {
  const current = resolved.provider === null ? [] : agentsOf(options, resolved, resolved.provider.id).filter((choice) => choice.fits);
  const known = new Set(current.map((choice) => choice.id));
  const elsewhere = new Map<string, AgentChoice>();
  for (const row of resolved.providers) {
    for (const entry of row.entry.agents) {
      if (known.has(entry.agent.id) || elsewhere.get(entry.agent.id)?.usable === true) continue;
      const works = agentWorksOn(options, row, entry.agent.id);
      const refusal = works ? undefined : refusalOf(entry);
      elsewhere.set(entry.agent.id, { id: entry.agent.id, name: entry.agent.name, fits: true, usable: works, reason: works ? null : entry.reason, ...(refusal === undefined ? {} : { refusal }) });
    }
  }
  return [...current, ...elsewhere.values()];
}

export function StartModelChoice({ options, resolved, names, disabled = false, onPick }: {
  options: StartOptions;
  resolved: Resolved;
  /** The providers' names as the person's lists show them. */
  names: ReadonlyMap<string, string>;
  disabled?: boolean;
  /** What the choice changes of the picks, and the line to say where it changed the agent. */
  onPick: (patch: Partial<Picks>, notice: AgentNotice) => void;
}) {
  const { t } = useTranslation();
  const providers = providerModelsOf(options).map((entry) => ({ ...entry, provider: { ...entry.provider, name: names.get(entry.provider.id) ?? entry.provider.name } }));
  const model = resolved.model;
  const defaults = options.defaults;
  const unavailable = (provider: ProviderChoice, option?: ModelOption): string | undefined => {
    if (defaults.locks.provider && provider.id !== defaults.provider_id) return t('start.provider.locked');
    const agents = agentChoicesOf(options, provider.id);
    if (defaults.locks.agent && defaults.agent_id !== null && agents.length > 0 && !agents.some((agent) => agent.id === defaults.agent_id && agent.fits && agent.usable)) return t('start.locks.agent');
    if (option !== undefined && defaults.locks.model && option.model_name !== defaults.model_name) return t('start.locks.model');
    if (option !== undefined && defaults.locks.effort && defaults.effort !== null && !(option.parameters.efforts ?? []).includes(defaults.effort)) return t('start.locks.effortValue', { effort: effortDisplayName(defaults.effort, t) });
    return undefined;
  };
  const chooseModel = (provider: ProviderChoice, option: ModelOption, close: () => void, pool: string | null = null) => {
    // A choice of one model lets go of a pool; where no pool is offered there is none to let go of.
    const kept = pool !== null || (options.pools ?? []).length > 0 ? { pool } : {};
    if (provider.id === resolved.provider?.id) onPick({ ...(defaults.locks.model ? {} : { model: option.model_name }), ...(defaults.locks.effort ? {} : { effort: null }), ...kept }, null);
    else {
      const was = resolved.agent?.id ?? '';
      const after = agentAfterProvider(agentChoicesOf(options, provider.id), was);
      onPick({ provider: provider.id, ...(defaults.locks.agent ? {} : { agent: after !== null && !after.changed ? after.agent.id : null }), ...(defaults.locks.model ? {} : { model: option.model_name }), ...(defaults.locks.effort ? {} : { effort: null }), arrangement: null, ...kept },
        after !== null && after.changed && resolved.agent !== null ? agentChangedWords(after.agent, resolved.agent.entry.agent.name, provider.name, t) : null);
    }
    close();
  };
  // A pool begins on one of its members: the first the chosen agent can run, which the policy replaces when the thread is made.
  const choosePool = (pool: BindingPool, close: () => void) => {
    const agent = resolved.agent?.id;
    const member = pool.fits.find((entry) => agent !== undefined && entry.agent_ids.includes(agent)) ?? pool.fits[0];
    const entry = member === undefined ? undefined : providers.find((row) => row.provider.id === member.provider_id);
    const option = entry?.models.find((candidate) => candidate.model_name === member?.model_name);
    if (entry !== undefined && option !== undefined) chooseModel(entry.provider, option, close, pool.pool.id);
  };
  return <>
    <ProviderModelChip what={t('start.model.model')} searchLabel={t('composer.model.find')} providers={providers}
      current={{ provider: resolved.provider?.id ?? '', model: model?.model_name ?? null }} name={resolved.pool !== null ? resolved.pool.pool.name : model === null ? '' : optionName(model)} disabled={disabled || defaults.locks.provider && defaults.locks.model}
      pools={options.pools ?? []} agent={resolved.agent?.id} currentPool={resolved.pool?.pool.id ?? null} onPool={choosePool}
      reason={defaults.locks.provider && defaults.locks.model ? t('start.locks.model') : undefined} unavailable={unavailable} onModel={(provider, option, close) => chooseModel(provider, option, close)} />
    {model !== null && resolved.efforts.length > 0 && <ChoiceChip what={t('composer.effort.title')} value={resolved.effort === null ? '' : effortDisplayName(resolved.effort, t)} control="effort" disabled={disabled || defaults.locks.effort} reason={defaults.locks.effort ? t('start.locks.effort') : undefined}
      groups={effortGroups(model, resolved.effort, t)} onChoose={(row, close) => { onPick({ effort: row.id }, null); close(); }} />}
  </>;
}

/** The agent of a thread that is about to start: every agent a provider can run, the one that leads. Choosing one the chosen
 * provider does not run takes the provider and model that do (the program's own model first), and says so. */
export function StartAgentChoice({ options, resolved, names, disabled = false, onPick }: {
  options: StartOptions;
  resolved: Resolved;
  names: ReadonlyMap<string, string>;
  disabled?: boolean;
  onPick: (patch: Partial<Picks>, notice: AgentNotice) => void;
}) {
  const { t } = useTranslation();
  const provider = resolved.provider;
  const approval = resolved.agent?.entry.approval_resolution;
  const facts = <ApprovalDefaultFacts approval={approval} />;
  if (provider === null) return null;
  const choose = (choice: AgentChoice) => {
    const best = providersForAgent(options, choice.id)[0];
    // The provider that stands is kept where it runs the agent and speaks its program as well as any does; else the best takes its place.
    const keep = best === undefined || options.defaults.locks.provider
      || agentWorksOn(options, provider, choice.id) && (speaksNatively(options, provider, choice.id) || !speaksNatively(options, best, choice.id));
    if (keep) onPick({ agent: choice.id, provider: provider.id, arrangement: null }, null);
    else onPick({ agent: choice.id, provider: best.id, model: null, effort: null, arrangement: null }, { agent: choice.name });
  };
  return <AgentChip choices={leadingAgents(options, resolved)} value={resolved.agent?.id ?? ''} name={resolved.agent?.entry.agent.name ?? ''}
    facts={facts} fragment={approval?.reason === undefined || approval.reason === null ? undefined : <span className="text-sm text-text-muted">{t('start.approvalFacts.replaced', { mode: approval.effective === null ? t('factDisclosure.notReported') : offeredChoice(t, 'approvalMode', approval.effective)?.name ?? approval.effective })}</span>}
    provider={names.get(provider.id) ?? provider.entry.provider.name} disabled={disabled || options.defaults.locks.agent} reason={options.defaults.locks.agent ? t('start.locks.agent') : undefined} onChoose={choose} />;
}

export function ApprovalDefaultFacts({ approval }: { approval?: ApprovalDefaultResolution | null }) {
  const { t } = useTranslation();
  const name = (value: string) => offeredChoice(t, 'approvalMode', value)?.name ?? value;
  return <FactDisclosureBody groups={[{ key: 'approval-default', kind: 'current_setting', facts: [
    { key: 'preferred', label: t('start.approvalFacts.preferred'), value: approval === undefined || approval === null ? undefined : name(approval.preferred) },
    { key: 'effective', label: t('start.approvalFacts.effective'), value: approval?.effective === undefined || approval.effective === null ? undefined : name(approval.effective) },
    ...(approval?.reason === undefined || approval.reason === null ? [] : [{ key: 'reason', label: t('start.approvalFacts.reason'), value: t(approval.reason === 'not_declared' ? 'start.approvalFacts.notDeclared' : 'start.approvalFacts.noOrdinary') }]),
    { key: 'source', label: t('start.approvalFacts.source'), value: approval === undefined || approval === null ? undefined : <SourceSettingLink source={approval.source} def={{ key: 'approval.mode', class: 'policy' }} fallback={t('factDisclosure.notReported')} /> },
  ] }]} />;
}

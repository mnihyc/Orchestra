/** A provider's models: the name that is sent and the name that is shown, suggestions from the endpoint's list, and for each the speeds and access programs it offers, enabled one by one.
 *
 * A table of the allowlist with the two names a model has in its first two columns: the display name,
 * which people see and choose and which is changed where it stands, and the routing name, the exact name
 * sent to the endpoint, which is fixed once the model is added. Then the groups the model is in, whether it
 * may be chosen, what it can be run with here at a glance (its efforts, its context, the speeds and access
 * programs that are switched on, and what is offered and not yet on) and where it came from. Above the list
 * stand the provider's groups with how many models each has. A model's row editor (`ModelEditor.tsx`) is
 * where a manager turns a speed, an access program or a larger context on. Suggestions are what the
 * endpoint's own list names that is not listed yet, taken one by one or all at once; what they offer is
 * kept as offered and nothing is switched on by taking them.
 */
import { useInfiniteQuery, useMutation, useQuery, type UseQueryResult } from '@tanstack/react-query';
import type { TFunction } from 'i18next';
import { ArrowRightLeft, Plus } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { acceptSuggestions, providerFactsModelsQuery, refreshProvider, updateModel, providerModelsPageQuery, providerSuggestionsPageQuery, RESOURCE_PAGE_SIZE } from '@/api/resources';
import { client } from '@/api/client';
import { libraryReader, sameLibraryReader } from '@/api/resourceLibrary';
import { useStore } from 'zustand';
import { useDebounced } from '@/lib/debounce';
import { useViewShown } from '@/features/workbench/viewOpening';
import { FilterBar } from '@/ui/FilterBar';
import { Pagination } from '@/ui/Pagination';
import { SkeletonRows } from '@/ui/Skeleton';
import { StateLine } from '@/ui/StateLine';
import { readData, useReadRecovery } from '@/api/reads';
import { formatContext } from '@/features/models/context';
import { AddModelDialog, ModelEditorDialog } from '@/features/resources/providers/ModelEditor';
import { ModelLifecycle } from '@/features/resources/providers/ModelLifecycle';
import { useResourceEnable } from '@/features/storage/Enable';
import { openChange } from '@/features/change/target';
import { GroupChip, GroupStrip } from '@/features/resources/providers/Groups';
import { modelUnavailableAt, privateProvider } from '@/features/resources/providers/plan';
import { detailState, modelsSource } from '@/features/resources/providers/details';
import { providerState } from '@/features/resources/providers/state';
import { SourceLine } from '@/features/resources/providers/ProviderUsageCard';
import { programNameIn } from '@/features/resources/programNames';
import type { ModelParameters, ModelSuggestion, Provider, ProviderModel } from '@/generated/api-types';
import { useAppearance } from '@/lib/appearance';
import { useNow } from '@/lib/time';
import { Section } from '@/shell/Page';
import { Badge } from '@/ui/Badge';
import { Button } from '@/ui/Button';
import { adminSpec } from '@/ui/AdminAct';
import { ActionIcon } from '@/ui/actions';
import { Checkbox } from '@/ui/Checkbox';
import { EmptyState } from '@/ui/EmptyState';
import { ErrorAlert } from '@/ui/ErrorState';
import { IconButton } from '@/ui/IconButton';
import { Input } from '@/ui/Input';
import { Menu } from '@/ui/Menu';
import { ReadFeedback } from '@/ui/ReadFeedback';
import { RelativeTime } from '@/ui/RelativeTime';
import { Switch } from '@/ui/Switch';
import { type Column, Table } from '@/ui/Table';
import { toast } from '@/ui/Toast';
import { accessProgramDisplayName, modelDisplayName } from '@/features/models/names';
import { ModelSources } from './ModelSources';
import { ModelGroupProposal } from './ModelGroupProposal';
import { ArticleGuideLink } from '@/features/help/ArticleGuideLink';

const shownName = (model: Pick<ProviderModel, 'display_name' | 'model_name'>,t:TFunction): string => modelDisplayName(model.display_name,t);

/** Source support is separate from an empty discovery and from the manager's enabled model list. */
export function ModelsSourceState({ provider,reading=false,busy=reading }: { provider:Provider;reading?:boolean;busy?:boolean }) {
  const { t, i18n }=useTranslation();
  const state=detailState(provider,'models');
  const error=modelsSource(provider).last_error;
  const harness = provider.harnesses.find((harness) => harness.machine.id === provider.machine?.id && harness.harness_version !== null);
  const buildReason = state === 'unsupported' && provider.harness_kind !== null && harness !== undefined
    ? t('programVersions.featureOff', { feature: t('programVersions.features.model_discovery'), name: programNameIn(provider, i18n.resolvedLanguage ?? i18n.language) ?? programNameIn(provider.agent, i18n.resolvedLanguage ?? i18n.language) ?? t('resources.harnessNameUnknown'), version: harness.harness_version }) : null;
  return <div className="flex flex-col gap-2" data-models-state={state}>
    <p role={reading && state === 'not_read_yet' ? 'status' : undefined} aria-busy={busy} className="text-sm text-text-muted">{buildReason ?? t(state === 'unsupported' ? 'providerDetails.models.unsupported' : state === 'not_read_yet' ? reading ? 'providerDetails.models.reading' : 'providerDetails.models.notRead' : state === 'empty' ? 'providerDetails.models.empty' : 'providerDetails.models.told')}</p>
    {(state === 'told' || state === 'empty') && <SourceLine provider={provider} field="models" />}
    {error !== null && (error.code === 'too_large'
      ? <p role="alert" className="text-sm text-warning">{t('providerSources.modelListingTooLarge')}</p>
      : <ErrorAlert error={error} />)}
  </div>;
}

/** Discovery reports an absence; the manager's existing enabled choice remains theirs. `listing` is what the upstream last listed, once it is read. */
export function ModelAvailability({ provider, name, listing }: { provider: Provider; name: string; listing: readonly ModelSuggestion[] | undefined }) {
  const { t } = useTranslation();
  const at = modelUnavailableAt(provider, name, listing);
  return at === null ? null : <p className="text-sm text-warning">{t('providerPlan.notOffered')} <RelativeTime at={at} /></p>;
}

/**
 * What a model offers that no manager has switched on yet, in words: the speeds, the access programs and a
 * larger context. A suggestion lists them as what it can do (the source's own list), and a model that is
 * listed keeps them as offered beside what its managers switched on.
 */
export function offeredOnly(parameters: ModelParameters, locale: string, t: TFunction, suggestion = false): string[] {
  const on = new Set(suggestion ? [] : (parameters.service_tiers ?? []).map((tier) => tier.id));
  const tiers = [...(parameters.offered?.service_tiers ?? []), ...(suggestion ? (parameters.service_tiers ?? []) : [])];
  const speeds = [...new Map(tiers.filter((tier) => !on.has(tier.id)).map((tier) => [tier.id, tier.label])).values()];
  const switched = suggestion ? [] : (parameters.access_programs ?? []);
  const programs = [...new Set([...(parameters.offered?.access_programs ?? []), ...(suggestion ? (parameters.access_programs ?? []) : [])])].filter((program) => !switched.includes(program));
  const largest = suggestion ? (parameters.offered?.context_max ?? parameters.context_max) : (parameters.context_max === undefined || parameters.context_max === null ? parameters.offered?.context_max : null);
  const bigger = largest !== undefined && largest !== null ? [t('models.list.contextUpTo', { largest: formatContext(largest, locale) })] : [];
  const search = (parameters.offered?.web_search ?? []).filter((mode) => !(suggestion ? [] : parameters.web_search ?? []).includes(mode)).map((mode) => t('webSearch.modeNamed', { mode }));
  return [...search, ...speeds, ...programs.map((program) => accessProgramDisplayName(program, t)), ...bigger];
}

/** What a model can be run with here, a line for each thing: efforts, context, images, the speeds and programs that are on and what is offered and not yet on, and the rate. */
export function Summary({ parameters }: { parameters: ModelParameters }) {
  const { t } = useTranslation();
  const locale = useAppearance((state) => state.locale);
  const lines: string[] = [];
  if ((parameters.web_search ?? []).length > 0) lines.push(t('webSearch.enabledModes', { modes: parameters.web_search?.join(', ') }));
  if (parameters.rate?.web_search_per_call !== undefined && parameters.rate.web_search_per_call !== null) lines.push(t('webSearch.priceNamed', { price: parameters.rate.web_search_per_call }));
  if ((parameters.efforts ?? []).length > 0) lines.push(t('providers.models.efforts', { list: (parameters.efforts ?? []).join(', ') }));
  const window = parameters.context_window;
  const largest = parameters.context_max;
  if (window !== null && window !== undefined && largest !== null && largest !== undefined) lines.push(t('models.list.contextBoth', { window: formatContext(window, locale), largest: formatContext(largest, locale) }));
  else if (largest !== null && largest !== undefined) lines.push(t('models.list.contextLargest', { largest: formatContext(largest, locale) }));
  else if (window !== null && window !== undefined) lines.push(t('providers.models.context', { size: formatContext(window, locale) }));
  if (parameters.input_images === true) lines.push(t('providers.models.images'));
  if ((parameters.service_tiers ?? []).length > 0) lines.push(t('providers.models.speeds', { list: (parameters.service_tiers ?? []).map((tier) => tier.label).join(', ') }));
  if ((parameters.access_programs ?? []).length > 0) lines.push(t('providers.models.programs', { list: (parameters.access_programs ?? []).map((program) => accessProgramDisplayName(program, t)).join(', ') }));
  if (parameters.rate !== null && parameters.rate !== undefined) {
    lines.push(t('providers.models.rate', { input: parameters.rate.input_per_mtok, cached: parameters.rate.cached_input_per_mtok, output: parameters.rate.output_per_mtok }));
  }
  const offered = offeredOnly(parameters, locale, t);
  if (lines.length === 0 && offered.length === 0) return <span className="text-text-subtle">{t('providers.models.nothingSaid')}</span>;
  return (
    <ul className="flex flex-col gap-1 text-sm wrap-anywhere">
      {lines.map((line) => (
        <li key={line} className="text-text-muted">
          {line}
        </li>
      ))}
      {offered.length > 0 && <li className="text-text-subtle">{t('models.list.offered', { list: offered.join(', ') })}</li>}
    </ul>
  );
}

// ---------------------------------------------------------------- the table

interface NameDraft { text: string; pending: boolean; error: unknown }

/** Row drafts and writes belong to the page, so a search or scroll cannot discard them. */
function useModelNames(provider: Provider) {
  const [drafts, setDrafts] = useState<ReadonlyMap<string, NameDraft>>(new Map());
  const busy = useRef(new Set<string>());
  const put = (id: string, draft: NameDraft | null) => setDrafts((before) => {
    const next = new Map(before); if (draft === null) next.delete(id); else next.set(id, draft); return next;
  });
  return {
    of: (model: ProviderModel) => drafts.get(model.id),
    begin: (model: ProviderModel) => put(model.id, { text: model.display_name, pending: false, error: null }),
    edit: (model: ProviderModel, text: string) => put(model.id, { text, pending: false, error: null }),
    cancel: (model: ProviderModel) => { if (!busy.current.has(model.id)) put(model.id, null); },
    save: (model: ProviderModel) => {
      const draft = drafts.get(model.id);
      if (draft === undefined || busy.current.has(model.id)) return;
      const reader = libraryReader(), saving = { ...draft, pending: true, error: null };
      busy.current.add(model.id); put(model.id, saving);
      const finish = (error: unknown) => {
        busy.current.delete(model.id);
        if (!sameLibraryReader(reader)) return;
        setDrafts((before) => {
          if (before.get(model.id) !== saving) return before;
          const next = new Map(before);
          if (error === null) next.delete(model.id); else next.set(model.id, { ...saving, pending: false, error });
          return next;
        });
      };
      void updateModel(provider.id, model.id, { display_name: draft.text.trim() }).then(() => finish(null), finish);
    },
  };
}

function DisplayName({ provider, model, manage, names }: { provider: Provider; model: ProviderModel; manage: boolean; names: ReturnType<typeof useModelNames> }) {
  const { t } = useTranslation();
  const draft = names.of(model), shown = shownName(model,t);
  if (!manage) return <span className="font-medium wrap-anywhere text-text">{shown}</span>;
  if (draft === undefined) return <button type="button" aria-label={t('providers.models.editName', { name: shown })} title={t('providers.models.editName', { name: shown })}
    className="focus-inset group inline-flex max-w-full items-center gap-2 rounded-md text-left font-medium text-text hover:underline" onClick={() => names.begin(model)}>
    <span className="min-w-0 wrap-anywhere">{shown}</span><ActionIcon action="edit" className="text-text-subtle" />
  </button>;
  return <form className="flex flex-col gap-1" onSubmit={(event) => { event.preventDefault(); names.save(model); }}>
    <div className="flex flex-wrap items-center gap-2">
      <Input label={t('providers.models.displayName')} hideLabel value={draft.text} placeholder={model.model_name} autoFocus disabled={draft.pending}
        fieldClassName="min-w-0 flex-1 basis-[10rem]" onChange={(event) => names.edit(model,event.target.value)} onKeyDown={(event) => { if (event.key === 'Escape') names.cancel(model); }} autoComplete="off" />
      <Button admin={adminSpec(provider,'provider.manage')} size="sm" variant="primary" type="submit" pending={draft.pending}>{t('providers.models.save')}</Button>
      <Button size="sm" disabled={draft.pending} onClick={() => names.cancel(model)}>{t('common.cancel')}</Button>
    </div>
    {draft.error !== null && <ErrorAlert error={draft.error} />}
  </form>;
}

function EnabledSwitch({ provider, model, manage, onEnable, onDisable }: {
  provider: Provider; model: ProviderModel; manage: boolean; onEnable: () => void; onDisable: () => void;
}) {
  const { t } = useTranslation();
  const name = shownName(model,t);
  if (!manage) return <Badge tone={model.enabled ? 'accent' : 'neutral'}>{model.enabled ? t('providers.models.on') : t('providers.models.off')}</Badge>;
  return <Switch admin={adminSpec(provider,'provider.manage')} label={<span className="sr-only">{t('providers.models.enabledLabel',{name})}</span>}
    checked={model.enabled} onCheckedChange={(on) => { if (on) onEnable(); else onDisable(); }} />;
}

/** How long the Models tab goes on saying that the list is being read after the server took the request: the server's
 * own wait for a provider to come up (sixty seconds) and a long catalogue's read (twelve to nineteen seconds measured),
 * rounded up. The list or the source's error ends it at once. */
const READ_WAIT_MS = 90_000;

function Suggestions({ provider, listing }: { provider: Provider; listing: UseQueryResult<ModelSuggestion[]> }) {
  const { t } = useTranslation();
  const locale = useAppearance((state) => state.locale);
  const state = detailState(provider,'models');
  const shown = useViewShown();
  // The request for a read answers as soon as the provider's facts are read; the list is read on at the server and
  // arrives by itself, twelve to nineteen seconds later for a long catalogue. Until the list's time or the source's
  // error changes, or the wait passes, this page goes on saying that the list is being read: it said "not read yet"
  // for those seconds. Refresh itself is busy only while the request is, so that it can be pressed again.
  const listAt = provider.facts.field_times.models ?? null;
  const sourceError = JSON.stringify(modelsSource(provider).last_error ?? null);
  const [awaited, setAwaited] = useState<{ listAt: string | null; error: string } | null>(null);
  const refresh = useMutation({ mutationFn: () => refreshProvider(provider.id), onMutate: () => { setAwaited({ listAt, error: sourceError }); }, onError: () => { setAwaited(null); } });
  const awaiting = awaited !== null && awaited.listAt === listAt && awaited.error === sourceError;
  useEffect(() => {
    if (!awaiting) return undefined;
    const timer = setTimeout(() => { setAwaited(null); }, READ_WAIT_MS);
    return () => { clearTimeout(timer); };
  }, [awaiting]);
  const reading = refresh.isPending || awaiting;
  // A list that was never read is read once when its manager first looks at it: the same read as Refresh, and only
  // where the provider's own state says "Needs a model" (a key, a sign-in or a container that is not up cannot be read
  // through, and a provider that already has its models needs nothing read for it). A new provider's Models tab opened
  // on "not read yet" and waited for that press.
  const { mutate: read } = refresh;
  const asked = useRef(false);
  const timeZone = useAppearance((appearance) => appearance.timeZone);
  const now = useNow();
  const needsAModel = provider.status === 'needs_setup' && providerState(provider, t, { locale, timeZone }, now).next === 'models';
  const readable = needsAModel && (provider.runtime === null || provider.runtime.state === 'running');
  useEffect(() => {
    if (asked.current || !shown || state !== 'not_read_yet' || !readable) return;
    asked.current = true;
    read();
  }, [shown, state, readable, read]);
  const [text, setText] = useState('');
  const q = useDebounced(text.trim());
  const [chosen, setChosen] = useState<readonly string[]>([]);
  // Which of the two buttons asked is kept with the request: that one shows the wait, the other only stands still.
  const accept = useMutation({
    mutationFn: ({ names }: { names: string[]; all: boolean }) => acceptSuggestions(provider.id,names),
    onSuccess: (added) => { setChosen([]); toast({ tone: 'success', title: t('providers.models.suggestionsAdded',{count:added.length}) }); },
  });
  // A provider's read carries a page of a longer list: then what it lists is not told by what it carries, and the
  // server's pages of the suggestions that are not listed are read instead.
  const listedAll = provider.models.length >= provider.models_count;
  const listed = new Set(provider.models.map((model) => model.model_name));
  const observed = readData(listing);
  const all = (observed ?? []).filter((proposal) => !listedAll || !listed.has(proposal.model_name));
  const complete = observed !== undefined && q === '' && listedAll && all.length <= RESOURCE_PAGE_SIZE;
  const list = useInfiniteQuery({ ...providerSuggestionsPageQuery(provider.id,q,provider.facts.field_times.models ?? null), enabled: shown && state === 'told' && observed !== undefined && !complete });
  const suggestions = complete ? all : list.data?.pages.flatMap((page) => page.items) ?? [];
  const proposal = (suggestion: ModelSuggestion) => {
    const rate = suggestion.parameters.rate;
    const offered = offeredOnly(suggestion.parameters, locale, t, true);
                  return <div className="flex flex-col gap-1">
                  <Checkbox
                    label={
                      <span className="flex flex-wrap items-baseline gap-x-2">
                        <span className="font-medium">{modelDisplayName(suggestion.display_name,t)}</span>
                        {suggestion.display_name !== suggestion.model_name && <span className="text-sm text-text-muted">{t('providers.models.routingName')}: <code>{suggestion.model_name}</code></span>}
                        {rate !== undefined && rate !== null && (
                          <span className="text-sm text-text-muted">{t('providers.models.rate', { input: rate.input_per_mtok, cached: rate.cached_input_per_mtok, output: rate.output_per_mtok })}</span>
                        )}
                        {suggestion.parameters.context_window !== undefined && suggestion.parameters.context_window !== null && (
                          <span className="text-sm text-text-muted">{t('providers.models.context', { size: formatContext(suggestion.parameters.context_window, locale) })}</span>
                        )}
                        {offered.length > 0 && <span className="text-sm text-text-subtle">{t('models.list.offers', { list: offered.join(', ') })}</span>}
                      </span>
                    }
                    checked={chosen.includes(suggestion.model_name)}
                    disabled={accept.isPending}
                    onCheckedChange={(on) => setChosen((before) => (on ? [...before, suggestion.model_name] : before.filter((name) => name !== suggestion.model_name)))}
                  />
                  <ModelSources observed={suggestion} at={provider.facts.field_times.models ?? null} />
                </div>;
  };
  const addAll = [...new Set([...all,...suggestions].map((suggestion) => suggestion.model_name))];
  return <Section id="provider-suggestions" title={t('providers.models.suggestions')} lead={t('providers.models.suggestionsNote')}>
    {/* Busy only while the request is: the words carry the server's read, and a screen is not held unsettled by it. */}
    <ModelsSourceState provider={provider} reading={reading} busy={refresh.isPending} />
    {state !== 'unsupported' && <Button admin={adminSpec(provider,'provider.manage')} size="sm" className="self-start" pending={refresh.isPending} onClick={() => refresh.mutate()}>{t('providers.overview.refresh')}</Button>}
    {refresh.error !== null && <ErrorAlert error={refresh.error} />}
    {(all.length > 10 || text !== '') && <FilterBar search={<Input type="search" hideLabel label={t('providers.models.findSuggestions')} placeholder={t('ui.combobox.search')} value={text} onChange={(event) => setText(event.target.value)} />} />}
    {state !== 'told' || observed === undefined ? null : !complete && list.isPending ? <SkeletonRows rows={3} /> : suggestions.length === 0
      ? <StateLine compact title={t(q === '' ? 'providers.models.noSuggestions' : 'providers.models.noMatches')} />
      : <Table key={q} virtual boundedIdentity label={t('providers.models.suggestions')} rows={suggestions} rowKey={(suggestion) => suggestion.model_name}
          columns={[{ id:'name', header:t('providers.models.displayName'), cell:proposal }]} />}
    {!complete && list.isError && <ErrorAlert error={list.error} />}
    {!complete && <Pagination hasMore={list.hasNextPage} loading={list.isFetchingNextPage} onMore={() => { void list.fetchNextPage(); }} />}
    {addAll.length > 0 && <div className="flex flex-wrap gap-2">
      <Button admin={adminSpec(provider,'provider.manage')} variant="primary" pending={accept.isPending && !accept.variables.all} disabled={accept.isPending && accept.variables.all} blocked={chosen.length === 0} onClick={() => accept.mutate({ names: [...chosen], all: false })}>{t('providers.models.addSelected')}</Button>
      <Button admin={adminSpec(provider,'provider.manage')} pending={accept.isPending && accept.variables.all} disabled={accept.isPending && !accept.variables.all} onClick={() => accept.mutate({ names: addAll, all: true })}>{t('providers.models.addAll')}</Button>
    </div>}
    {addAll.length > 0 && <p className="text-sm text-text-muted">{t('models.list.suggestionsOffer')}</p>}
    {accept.error !== null && <ErrorAlert error={accept.error} />}
  </Section>;
}

export function ProviderModels(props: { provider: Provider; manage: boolean }) {
  const reader = useStore(client.session, (state) => state.readerVersion ?? 0);
  return <ProviderModelRows key={String(reader) + ':' + props.provider.id} {...props} />;
}

function ProviderModelRows({ provider, manage }: { provider: Provider; manage: boolean }) {
  const { t } = useTranslation();
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<{ model: ProviderModel; group?: string } | null>(null);
  const [removing, setRemoving] = useState<ProviderModel | null>(null);
  const [pausing, setPausing] = useState<ProviderModel | null>(null);
  const names = useModelNames(provider);
  const enable = useResourceEnable();
  const shown = useViewShown();
  const [text, setText] = useState('');
  const q = useDebounced(text.trim());
  // A provider's read that carries all its models, a page or less, is already the server's one-page result.
  const complete = q === '' && provider.models.length >= provider.models_count && provider.models.length <= RESOURCE_PAGE_SIZE;
  const list = useInfiniteQuery({ ...providerModelsPageQuery(provider.id,q), enabled: shown && !complete });
  const rows = complete ? provider.models : list.data?.pages.flatMap((page) => page.items) ?? [];

  // What the upstream listed is no part of the provider's view: it is read here, where there is a list to read.
  const listingOptions = providerFactsModelsQuery(provider.id, provider.facts.field_times.models ?? null);
  const wantsListing = detailState(provider, 'models') === 'told' && !privateProvider(provider) && shown;
  const listing = useQuery({ ...listingOptions, enabled: wantsListing });
  useReadRecovery(listing, wantsListing, listingOptions.queryKey);
  const observedModels = detailState(provider, 'models') === 'told' ? readData(listing) : undefined;
  const observationsByName = new Map((observedModels ?? []).map((observed) => [observed.model_name, observed]));
  const columns: Column<ProviderModel>[] = [
    {
      id: 'display',
      grow: true,
      header: t('providers.models.displayName'),
      className: 'min-w-[10rem]',
      cell: (model, shown) => {
        // What a column that is left out of a narrow place would have said is said under the name instead.
        const withoutRouting = !shown.has('routing');
        const withoutParameters = !shown.has('parameters');
        return (
          <div className="flex min-w-0 flex-col gap-1">
            <DisplayName provider={provider} model={model} manage={manage} names={names} />
            <ModelAvailability provider={provider} name={model.model_name} listing={observedModels} />
            <ModelSources current={model} observed={observationsByName.get(model.model_name)} at={provider.facts.field_times.models ?? null} />
            <ModelGroupProposal provider={provider} model={model} observed={observationsByName.get(model.model_name)} manage={manage} onReview={(group) => setEditing({model,group})} />
            {withoutRouting && model.display_name !== model.model_name && <code className="text-sm wrap-anywhere text-text-muted">{model.model_name}</code>}
            {model.groups.length > 0 && (
              <ul aria-label={t('models.groups.of')} className="flex flex-wrap gap-1">
                {model.groups.map((name) => (
                  <li key={name}>
                    <GroupChip name={name} />
                  </li>
                ))}
              </ul>
            )}
            {withoutParameters && <Summary parameters={model.parameters} />}
          </div>
        );
      },
    },
    { id: 'routing', header: t('providers.models.routingName'), from: 'md', cell: (model) => model.display_name === model.model_name ? null : <code className="text-sm wrap-anywhere">{model.model_name}</code> },
    { id: 'enabled', header: t('providers.models.enabled'), cell: (model) => <EnabledSwitch provider={provider} model={model} manage={manage} onDisable={() => setPausing(model)}
      onEnable={() => enable.ask({ target: { object: {kind:'provider',id:provider.id},model_id:model.id }, name: shownName(model,t), admin: adminSpec(provider,'provider.manage'),
        enable: (runWaiting) => updateModel(provider.id,model.id,{enabled:true},undefined,runWaiting) })} /> },
    { id: 'parameters', header: t('providers.models.parameters'), from: 'lg', cell: (model) => <Summary parameters={model.parameters} /> },
    { id: 'source', header: t('providers.models.source'), from: 'lg', className: 'text-text-muted', cell: (model) => t(`providers.models.sources.${model.source}`) },
    { id:'menu',header:t('providers.models.actions'),hideHeader:true,align:'end',cell:(model)=><Menu
      label={t('providers.models.menuOf',{name:shownName(model,t)})} align="end"
      entries={[
        ...(manage?[{id:'edit',label:t('models.list.edit'),icon:<ActionIcon action="edit" />,onSelect:()=>setEditing({model})}]:[]),
        {id:'switch-threads',label:t('resources.act.switchThreads'),icon:<ArrowRightLeft aria-hidden />,onSelect:()=>openChange({kind:'model',providerId:provider.id,id:model.id,name:shownName(model,t)},{kind:'switch'})},
        ...(manage?[{type:'separator' as const,id:'apart'},{id:'remove',label:t('resources.act.delete'),icon:<ActionIcon action="delete" />,danger:true,onSelect:()=>setRemoving(model)}]:[]),
      ]} trigger={<IconButton action="actions" size="sm" label={t('providers.models.menuOf',{name:shownName(model,t)})} />} />},
  ];

  return (
    <div className="flex flex-col gap-6">
      <Section
        id="provider-models"
        title={t('providerRecovery.savedModels')}
        action={
          <div className="flex flex-wrap items-center gap-2"><ArticleGuideLink article="provider-details" heading="confirmed-values" title={t('providerFill.sourceGuide')} />{manage ? (
            <Button variant="primary" icon={<Plus aria-hidden />} onClick={() => setAdding(true)}>
              {t('providers.models.add')}
            </Button>
          ) : null}</div>
        }
      >
        <div className="flex flex-col gap-4">
          {wantsListing && <ReadFeedback read={listing} pending={listing.isPending} title={t('providers.models.suggestionsReadFailure')} />}
          <GroupStrip provider={provider} models={provider.models} manage={manage} options={provider.model_group_options} revision={provider.revision} counts={provider.model_groups} total={provider.models_count} />
          {(provider.models.length > 10 || text !== '') && <FilterBar search={<Input type="search" hideLabel label={t('providers.models.find')} placeholder={t('ui.combobox.search')} value={text} onChange={(event) => setText(event.target.value)} />} />}
          {!complete && list.isPending ? <SkeletonRows rows={3} /> : rows.length === 0
            ? q !== '' ? <StateLine compact title={t('providers.models.noMatches')} /> : <EmptyState compact icon={<Plus aria-hidden />} title={t('providers.models.none')} description={manage ? t('providers.models.noneLead') : undefined} />
            : <Table key={q} virtual boundedIdentity label={t('providers.models.title')} columns={columns} rows={rows} rowKey={(model) => model.id} />}
          {!complete && list.isError && <ErrorAlert error={list.error} />}
          {!complete && <Pagination hasMore={list.hasNextPage} loading={list.isFetchingNextPage} onMore={() => { void list.fetchNextPage(); }} />}
        </div>
      </Section>
      {manage && <Suggestions provider={provider} listing={listing} />}
      {adding && <AddModelDialog provider={provider} onClose={() => setAdding(false)} />}
      {editing !== null && <ModelEditorDialog provider={provider} model={editing.model} {...(editing.group === undefined ? {} : { proposedGroup: editing.group })} onClose={() => setEditing(null)} />}
      {enable.dialogs}
      {pausing !== null && <ModelLifecycle provider={provider} model={pausing} kind="disable" onClose={() => setPausing(null)} />}
      {removing!==null && <ModelLifecycle key={removing.id} provider={provider} model={removing} kind="delete" onClose={()=>setRemoving(null)} />}
    </div>
  );
}

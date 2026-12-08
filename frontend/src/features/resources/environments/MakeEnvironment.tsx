import { ResourcePicker, ResourcePickerLookup } from '@/ui/ResourcePicker';
/** The dialog that makes an environment from a template on a host: its name, the template, the host or the one with the most room, and who may use it; the job that makes it is followed from the page it opens on.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { choiceOption } from '@/i18n/choices';

import { createEnvironment, environmentKey } from '@/api/environments';
import { ApiError } from '@/api/client';
import { hostsQuery, templatesQuery } from '@/api/resources';
import { settingsQuery } from '@/api/settings';
import { poolQuery } from '@/api/pools';
import { usePoolTargetChoices } from '@/features/resources/pools/targetChoices';
import { HOST_POOL_PREFIX, hostChoiceTarget } from '@/features/resources/pools/hostTarget';
import { borrowsData, DataSourcesEditor, madeDataSources } from '@/features/resources/environments/DataSources';
import { NewAccess } from '@/features/resources/NewAccess';
import { HomePicker } from '@/features/resources/HomePicker';
import { NoHostLine } from '@/features/resources/hosts/NoHostLine';
import { Hint } from '@/features/help/Hint';
import type { NodeKind, Environment, NewEnvironmentAccess, NewResourceAccess } from '@/generated/api-types';
import { useActKey, useForm } from '@/lib/forms';
import { Button } from '@/ui/Button';
import { Dialog } from '@/ui/Dialog';
import { ErrorAlert, ErrorState } from '@/ui/ErrorState';
import { useErrorText } from '@/ui/errorText';
import { InlineAlert } from '@/ui/InlineAlert';
import { Input } from '@/ui/Input';
import { hostChoice, hostUnavailable, mayUseAnyHost, templateChoice, templateUnavailable } from '@/features/resources/choiceAvailability';
import { RuntimeChoice, defaultRuntime, runtimeOffer } from '@/features/resources/isolation/RuntimeChoice';
import { classNamed, useIsolationWords } from '@/features/resources/isolation/runtimes';
import { SkeletonRows } from '@/ui/Skeleton';
import { planHostBlockers } from '@/ui/PlanHostBlockers';
import { toast } from '@/ui/Toast';
import { TemporaryChoice } from './Temporary';

/** The choice of a host that stands for "the one with the most room": a menu cannot hold an empty value. */
const MOST_ROOM = '\u0000most-room';

export interface MakeEnvironmentProps {
  onClose: () => void;
  /** The place the environment is made for, which gives it its settings; left out, it is made in the person's own place and its page is opened. */
  home?: { id: string; name: string;kind?: NodeKind };
  /** Presets from the template and host pages never silently fall back to another resource. */
  templateId?: string;
  hostId?: string;
  /** A newly made thread becomes this temporary environment's creating thread. */
  forThread?: boolean;
  /** Told which environment was made, where the person is to stay where they are: the dialog then does not open the new environment's page. */
  onMade?: (environment: Environment) => void;
}

export function MakeEnvironmentDialog({ onClose, home, templateId, hostId, forThread = false, onMade }: MakeEnvironmentProps) {
  const { t } = useTranslation();
  const describe = useErrorText();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const key = useActKey();
  const templates = useQuery(templatesQuery('environment', null));
  const hosts = useQuery(hostsQuery(null));
  const [hostOpen, setHostOpen] = useState(false), [hostTyped, setHostTyped] = useState('');
  const pools = usePoolTargetChoices('host', hostOpen, hostTyped);
  const [dataSources, setDataSources] = useState(madeDataSources);
  const [sourcesReady, setSourcesReady] = useState(true);
  const [access, setAccess] = useState<NewResourceAccess>('only_me');
  const [placed, setPlaced] = useState(false);
  const [temporary, setTemporary] = useState(false);
  // The runtime chosen for this environment; empty takes the template's own.
  const [runtime, setRuntime] = useState('');
  const isolation = useIsolationWords();
  const form = useForm({ home_node_id: home?.id ?? '', name: '', template_id: templateId ?? '', host_id: hostId ?? MOST_ROOM }, {
    home_node_id: (value) => value === '' ? t('environments.make.homeEmpty') : null,
  });
  // What the place allows of runtimes (`environments.runtimes`), where the environment will be made.
  const placeSettings = useQuery({ ...settingsQuery(form.values.home_node_id), enabled: form.values.home_node_id !== '', retry: false });
  const runtimePolicy = placeSettings.data?.find((setting) => setting.key === 'environments.runtimes')?.value;
  const formElement = useRef<HTMLFormElement>(null);
  const errorElement = useRef<HTMLDivElement>(null);

  const usable = (templates.data ?? []).filter((entry) => templateUnavailable(entry, t) === null);
  const template = form.values.template_id === '' ? usable[0] ?? null : templates.data?.find((entry) => entry.id === form.values.template_id) ?? null;
  const templateAvailable = template !== null && templateUnavailable(template, t) === null;
  const individualHosts = hosts.isError ? [] : hosts.data ?? [];
  const open = individualHosts.filter((host) => hostUnavailable(host, t, 'environment', template?.driver) === null);
  const host = individualHosts.find((entry) => entry.id === form.values.host_id) ?? null;
  const poolId = form.values.host_id.startsWith(HOST_POOL_PREFIX) ? form.values.host_id.slice(HOST_POOL_PREFIX.length) : undefined;
  const selectedPool = useQuery({ ...poolQuery(poolId ?? ''), enabled: poolId !== undefined, retry:false });
  const pool = pools.rows.find((row) => row.id === poolId) ?? selectedPool.data;
  // "Automatic" stays a choice the server decides; with no listed host this person may use for the template, the field says it will not work.
  const noneOpen = hosts.isSuccess && open.length === 0 && poolId === undefined;
  const hostAvailable = form.values.host_id === MOST_ROOM || (poolId !== undefined ? pool?.enabled === true && pool.policy !== null : host !== null && open.some((entry) => entry.id === host.id));

  const make = useMutation({
    mutationFn: (name: string) => {
      if (template === null) throw new Error('there is no template to make it from');
      // An environment is shared as its place decides, or with nobody: the third choice of other resources is not one of its.
      const asked: NewEnvironmentAccess = access === 'only_me' ? 'only_me' : 'defaults';
      if (!sourcesReady) throw new Error(t('environmentData.chooseAllowed'));
      const config = { ...(temporary ? { 'env.lifetime': forThread ? 'thread' : 'temporary' } : {}), ...(runtime === '' ? {} : { 'env.runtime': runtime }) };
      const body = { ...(name.trim() === '' ? {} : { name: name.trim() }), home_node_id: form.values.home_node_id, template_id: template.id, host_id: form.values.host_id === MOST_ROOM ? null : hostChoiceTarget(form.values.host_id), access: asked, ...(Object.keys(config).length === 0 ? {} : { config }), ...(borrowsData(dataSources) ? { data_sources: dataSources } : {}) };
      return createEnvironment(body, key(body));
    },
    onSuccess: (environment) => {
      queryClient.setQueryData(environmentKey(environment.id), environment);
      toast({ tone: 'success', title: t('environments.make.done', { name: environment.name }) });
      onClose();
      if (onMade === undefined) void navigate({ to: '/resources/environments/$id', params: { id: environment.id } });
      else onMade(environment);
    },
    onError: (error) => setPlaced(form.refuse(error)),
  });

  useEffect(() => {
    if (make.error === null) return;
    const element = formElement.current?.querySelector<HTMLElement>('[aria-invalid="true"]') ?? errorElement.current;
    element?.scrollIntoView({ block: 'center' });
    element?.focus();
  }, [make.error, placed]);
  const unplaced = make.error instanceof ApiError && make.error.faults().some((fault) => !Object.hasOwn(form.values, fault.path));
  // The person may use no host: none is listed to them (a host is its owner's, the system's own host included), or none of
  // those listed gives them Use, and the server names none that blocked it. Said in one line under Host with what fixes it,
  // not as blockers to look at that are not there; once refused, the refusal says it in that line's place.
  const noneToUse = hosts.isSuccess && poolId === undefined && !mayUseAnyHost(individualHosts, 'environment');
  const noHostRefused = make.error instanceof ApiError && make.error.is('plan.blocked') && make.error.problem.reason === 'no_host' && planHostBlockers(make.error).length === 0;
  // What is made here would be its org's first owner's, who may use no host: the refusal names them, as its message.
  const ownerRefused = make.error instanceof ApiError && make.error.is('plan.blocked') && make.error.problem.reason === 'owner_no_host';
  const noHostLine = <NoHostLine kind="environment" hosts={individualHosts} />;

  const waitingForHost = hosts.isPending && poolId === undefined && form.values.host_id !== MOST_ROOM;

  return (
    <Dialog
      open
      onOpenChange={(next) => !next && !make.isPending && onClose()}
      title={t('environments.make.title')}
      dismissible={!make.isPending}
      footer={
        <>
          <Button disabled={make.isPending} onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" type="submit" form="make-environment" pending={make.isPending} blocked={!templateAvailable || form.values.home_node_id === '' || !hostAvailable || !sourcesReady}>
            {t('environments.make.submit')}
          </Button>
        </>
      }
    >
      <form ref={formElement} id="make-environment" className="flex flex-col gap-4 py-2" noValidate onSubmit={form.submit((values) => templateAvailable && hostAvailable && make.mutate(values.name))}>
        {/* As in a new thread's "Where it runs": a name left out is chosen by the server (Main, Main 2, …), and the empty field says so. */}
        <Input label={t('environments.make.name')} placeholder={t('start.where.environmentNameDefault')} {...form.field('name')} autoComplete="off" />
        {make.error !== null && (!placed || unplaced) && <div ref={errorElement} tabIndex={-1}>
          {noHostRefused && noneToUse ? <div role="alert">{noHostLine}</div>
            : <ErrorAlert error={make.error} {...(noHostRefused ? { message: t('environments.make.noHostShared') } : ownerRefused ? { message: describe(make.error).diagnostic } : {})} />}
        </div>}
        {templates.isPending ? (
          <SkeletonRows read={templates} rows={3} />
        ) : templates.isError ? (
          <ErrorState compact error={templates.error} retrying={templates.isRefetching} onRetry={() => void templates.refetch()} />
        ) : templates.data.length === 0 ? (
          <InlineAlert tone="warning" title={t('environments.make.noTemplate')}>
            {t('environments.make.noTemplateLead')}
          </InlineAlert>
        ) : (
          <>
            <HomePicker value={form.values.home_node_id} onChange={(value) => form.set('home_node_id', value)} error={form.field('home_node_id').error}
              places={home === undefined ? [] : [home]} disabled={make.isPending} />
            <ResourcePicker pickerKey="resources.environments.MakeEnvironment.environments.make.template"
              label={t('environments.make.template')}
              help={<Hint id="env-template" />}
              value={template?.id ?? form.values.template_id}
              error={form.field('template_id').error ?? (!templateAvailable ? template === null ? t('environments.make.templateUnavailable') : templateUnavailable(template, t) ?? undefined : undefined)}
              onValueChange={(next) => {
                form.set('template_id', next);
                setDataSources(madeDataSources());
                setRuntime('');
              }}
              options={templates.data.map((entry) => {
                // Each template says what it runs on and under, from what the hosts report of it.
                const choice = templateChoice(entry, t);
                const reporters = individualHosts.filter((candidate) => hostUnavailable(candidate, t, 'environment', entry.driver) === null);
                const offer = runtimeOffer(entry, reporters);
                const runtimeName = defaultRuntime(offer);
                const driverTitle = individualHosts.flatMap((candidate) => candidate.drivers).find((driver) => driver.name === entry.driver)?.title ?? entry.driver;
                const title = classNamed(offer.classes, runtimeName)?.title ?? runtimeName;
                return { ...choiceOption(t, 'dynamic.resource', { name: entry.name }), ...choice, description: <>{choice.description}<span className="text-text-muted"> · {isolation.pair(driverTitle, title)}</span></> };
              })}
            />
            <ResourcePickerLookup pickerKey="resources.environments.MakeEnvironment.environments.make.host"
              label={t('environments.make.host')}
              help={<Hint id="env-host" />}
              initialActiveValue={form.values.host_id}
              displayValue={form.values.host_id === MOST_ROOM ? t('choiceCatalog.placement.automatic.name') : poolId !== undefined ? pool?.name ?? t('resourceGroups.selectionUnavailable') : host?.name ?? t(waitingForHost ? 'common.loading' : 'environments.make.hostUnavailable')}
              query={hostTyped} onQueryChange={setHostTyped} open={hostOpen} onOpenChange={(open) => { setHostOpen(open); if (!open) setHostTyped(''); }}
              error={form.field('host_id').error ?? (noneOpen && form.values.host_id === MOST_ROOM ? noHostRefused || noneToUse ? undefined : t('environments.make.noHost') : !hostAvailable && !waitingForHost ? t('environments.make.hostUnavailable') : undefined)}
              disabled={make.isPending}
              onSelect={(option) => { form.set('host_id', option.value); setHostOpen(false); setHostTyped(''); setDataSources(madeDataSources()); setRuntime(''); }}
              groups={[{ id:'hosts', label:'', options:[
                { value: MOST_ROOM, ...choiceOption(t, 'placement.automatic'), text:t('choiceCatalog.placement.automatic.name'), description: noneOpen ? t(noneToUse ? 'resourceChoices.hostUse' : 'environments.make.noHost') : t('environments.make.mostRoom') },
                ...individualHosts.map((entry) => ({ ...hostChoice(entry, t, 'environment', template?.driver), value:entry.id, label:entry.name, text:entry.name })),
              ] }, { id:'pools', label:t('screens.pools.title'), options:pools.options }]}
              footer={<>{hosts.isPending && <SkeletonRows read={hosts} rows={1} />}{pools.footer}</>}
            />
            {noneToUse && form.values.host_id === MOST_ROOM && !noHostRefused && noHostLine}
            {hosts.isError && <ErrorState compact error={hosts.error} retrying={hosts.isRefetching} onRetry={() => void hosts.refetch()} />}
            {templateAvailable && <RuntimeChoice template={template} hosts={host !== null && hostAvailable ? [host] : open} value={runtime} onChange={setRuntime} policy={runtimePolicy} disabled={make.isPending} />}
            {templateAvailable && <DataSourcesEditor machine={host?.machine.id} driver={template.driver} value={dataSources} onChange={setDataSources} onReady={setSourcesReady} disabled={make.isPending} />}
            <NewAccess value={access} onChange={setAccess} home={t('environments.make.yourPlace')} allowHome={false} />
            <TemporaryChoice checked={temporary} onChange={setTemporary} disabled={make.isPending} forThread={forThread} />
          </>
        )}
      </form>
    </Dialog>
  );
}

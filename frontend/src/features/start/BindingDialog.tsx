import { BindingPickerScope } from '@/features/resources/PickerContext';
/** Four ordinary choices; optional setup stays under Options. The native answer still decides every permission and value. */
import { SetupChoiceFacts } from './SetupChoiceFacts';
import { useQuery } from '@tanstack/react-query';
import { useStore } from 'zustand';
import { client } from '@/api/client';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { EmptyState } from '@/ui/EmptyState';

import { providersQuery } from '@/api/resources';
import { ResourceCreationActions } from '@/features/resources/ResourceCreation';
import { providerPickerLabels } from '@/features/resources/providers/labels';
import { useKnownPlaces } from '@/features/navigation/placeLabels';
import { RepositoryChoice } from '@/features/source/RepositoryChoice';
import { nodeQuery } from '@/api/nodes';
import { permissionsQuery } from '@/api/access';
import { generalAccessChange, indexCatalogue } from '@/features/access/model';
import { NewPage, type NewPagePreset } from '@/features/access/NewPage';
import type { PlaceRef } from '@/features/navigation/places';
import { Button } from '@/ui/Button';
import { Dialog } from '@/ui/Dialog';
import { ErrorAlert, ErrorState } from '@/ui/ErrorState';
import { InlineAlert } from '@/ui/InlineAlert';
import { Input } from '@/ui/Input';
import { PromptScope, usePrompt } from '@/ui/PromptScope';
import { Textarea } from '@/ui/Textarea';

import { ArrangementSection } from './Arrangement';
import { ChoiceOriginMark } from './ChoiceOrigin';
import { useViewerDefault } from './viewerDefault';
import { type Mode, NEW_ENVIRONMENT, NO_PICKS, type Picks, sameRefusal } from './choices';
import { type AgentNotice, agentNoticeWords, StartAgentChoice, StartModelChoice } from './ModelChoice';
import { useStartOptions } from './options';
import { useStart } from './start';
import { DirectorySign } from './DirectorySign';
import { Where, WhereOptions } from './Where';
import { CreationAgentAccess } from './AgentAccess';
import { useOfferedAgentAccess } from './agentAccessOffer';
import { TemporaryChoice } from '@/features/resources/environments/Temporary';
import type { AgentAccessChoice, BindingEnvironment, CreateThread, CreateThreadProgram,WorkspaceFileEdit } from '@/generated/api-types';
import { bindingReason } from './words';
import { ModelTranslation } from '@/features/models/ModelTranslation';
import { ProgramThread } from './ProgramThread';
import { ProgramPlaceLine } from './ProgramPlace';
import { useStartStops } from './StartStops';
import { WorkspaceInstructions,StagedWorkspaceInstructions } from './WorkspaceInstructions';

/** What the person typed and chose in the inline starter, which the dialog opens with. */
export interface StartDraft {
  picks: Picks;
  message: string;
  agentAccess?: AgentAccessChoice;
  agentAccessPreset?: AgentAccessChoice;
  generalAccess?: NewPagePreset;
  letIntoEnvironment?: boolean;
  name?: string;
  program?: CreateThreadProgram;
  directory?: string;
  prepareSource?: boolean;
  workspaceEdits?: readonly (readonly [string,WorkspaceFileEdit])[];
}

/** A dialog suggests the first of each choice where the place has no default: the person is there to choose. */
const SUGGEST: Mode = { suggest: true };

function Step({ title, mark, children }: { title: string; mark?: ReactNode; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-2 border-t border-border pt-3 first:border-t-0 first:pt-0">
      <div className="flex flex-col">
        <h3 className="flex items-center gap-1 text-base font-semibold text-text">
          {title}
          {mark}
        </h3>
      </div>
      {children}
    </section>
  );
}

export interface ThreadPreparation { initial?: CreateThread; onChoose: (config: CreateThread) => void }
interface NewThreadDialogProps { parent: PlaceRef; open: boolean; onClose: () => void; draft?: StartDraft; prepare?: ThreadPreparation;
  /** An environment the dialog opens with chosen, where nothing else was drafted. */
  environment?: string;
  /** The agent profile and provider it opens with chosen, with that environment. */
  agent?: string; provider?: string;
  /** The place's own default environment, where the page that opens the dialog has read it (a topic's start box): what the dialog's
   * choices start from until the person chooses, as they did in that start box. Without it the dialog starts from what it can read itself. */
  knownEnvironment?: string | null }

export function NewThreadDialog(props: NewThreadDialogProps) {
  const layer = usePrompt(props.open, 'scope');
  return <PromptScope layer={layer}><ThreadSetup {...props} /></PromptScope>;
}

function ThreadSetup(props: NewThreadDialogProps) {
  const initialProgram = props.prepare?.initial?.program;
  const [program, setProgram] = useState(initialProgram !== undefined && initialProgram !== null);
  const [draft, setDraft] = useState<StartDraft | undefined>(props.draft ?? (props.environment === undefined ? undefined : { picks: { ...NO_PICKS, environment: props.environment, agent: props.agent ?? null, provider: props.provider ?? null }, message: '' }));
  return program ? <ProgramThread {...props} draft={draft ?? { picks: NO_PICKS, message: '' }} onNative={(next) => { setDraft(next); setProgram(false); }} />
    : <NativeThreadSetup {...props} {...(draft === undefined ? {} : { draft })} onProgram={(next) => { setDraft(next); setProgram(true); }} />;
}

function NativeThreadSetup({ parent, open, onClose, draft, prepare, knownEnvironment, onProgram }: NewThreadDialogProps & { onProgram: (draft: StartDraft) => void }) {
  const { t } = useTranslation();
  const optionsId = useId();
  const initialEnvironment = prepare?.initial?.environment;
  const initialNew = initialEnvironment !== undefined && initialEnvironment !== null && 'new' in initialEnvironment ? initialEnvironment.new : undefined;
  const [picks, setPicks] = useState<Picks>(draft?.picks ?? {
    ...NO_PICKS, provider: prepare?.initial?.binding?.provider_id ?? null, agent: prepare?.initial?.binding?.agent_id ?? null,
    model: prepare?.initial?.model ?? null, effort: prepare?.initial?.effort ?? null, arrangement: prepare?.initial?.binding?.arrangement ?? null,
    environment: initialNew === undefined ? initialEnvironment !== undefined && initialEnvironment !== null && 'use' in initialEnvironment ? initialEnvironment.use : null : NEW_ENVIRONMENT,
    ...(initialNew === undefined ? {} : { newEnvironment: {
      host_id: initialNew.host_id, template_id: initialNew.template_id, access: initialNew.access, files: initialNew.files,
    } }),
  });
  const [requesting, setRequesting] = useState<BindingEnvironment | null>(null);
  // Another directory of a machine stands open under "Where it runs": until it is used or cancelled, the environment
  // that stood before is not what the person means, and no thread is made in it.
  const [choosingDirectory, setChoosingDirectory] = useState(false);
  const [access, setAccess] = useState<NewPagePreset>(draft?.generalAccess ?? 'defaults');
  const [name, setName] = useState(draft?.name ?? prepare?.initial?.name ?? '');
  const [directory, setDirectory] = useState(draft?.directory ?? prepare?.initial?.directory ?? '');
  const [prepareSource, setPrepareSource] = useState(draft?.prepareSource ?? true);
  const [temporary, setTemporary] = useState(false);
  const [message, setMessage] = useState(draft?.message ?? '');
  const [advanced, setAdvanced] = useState(false);
  const reader=useStore(client.session,(state)=>JSON.stringify([state.userId,state.readerVersion]));
  const firstReader=useRef(reader);
  const initialFileEdit=prepare?.initial?.workspace_edits?.find((edit)=>edit.path==='AGENTS.md')??null;
  const initialFileAdopted=useRef(false);
  const [fileEdits,setFileEdits]=useState<ReadonlyMap<string,WorkspaceFileEdit>>(()=>new Map(draft?.workspaceEdits));
  // The line that says where a choice of model changed the agent.
  const [agentNotice, setAgentNotice] = useState<AgentNotice>(null);
  const making = parent.kind !== 'topic';
  const simpleAudience = access === 'defaults' || access === 'private';
  const catalogue = useQuery({ ...permissionsQuery, enabled: open && !simpleAudience });
  const audienceReady = simpleAudience || catalogue.data !== undefined;
  const threadAccess = access === 'defaults' ? undefined : access === 'private' ? 'private' as const
    : catalogue.data === undefined ? undefined : generalAccessChange(indexCatalogue(catalogue.data), 'thread', parent.kind === 'topic' ? parent.id : null, access);
  const { setupObservation, options, resolved: checked, preview, loading, failed, refreshing, retry } = useStartOptions(parent.id, picks, SUGGEST, open && audienceReady,
    threadAccess === undefined ? undefined : { threadAccess }, knownEnvironment, false, true);
  const resolved = checked ?? (picks.environment === NEW_ENVIRONMENT ? preview : null);
  const viewers = useViewerDefault(parent.id, options, draft?.letIntoEnvironment ?? prepare?.initial?.let_into_environment ?? undefined);
  const agentAccess = useOfferedAgentAccess({ at: parent.id, enabled: open, initial: draft?.agentAccess,
    initialPreset:draft?.agentAccessPreset,
    offer: options?.agent_access, pending: loading || refreshing || !audienceReady,
    error: options === null || checked === null ? null : failed, retry });
  const extraOpen = advanced || resolved?.missing.some((row) => row.kind === 'arrangement') === true;
  // Drawn beside a choice and never the choice: what a provider is, where it runs and how much of it is used.
  const providers = useQuery({ ...providersQuery('all'), enabled: open });
  const places = useKnownPlaces({ trees: false });
  const place = useQuery({ ...nodeQuery(parent.id), enabled: open });
  const providerNames=providerPickerLabels(resolved?.providers.map((row)=>row.entry.provider) ?? [],providers.data ?? [],places);

  const make = useStart(() => onClose());
  const stops = useStartStops({ parentId: parent.id, resolved, directory, onDirectory: setDirectory, onLeave: onClose, enabled: open && prepare === undefined && requesting === null });
  const refusal = useRef<HTMLDivElement>(null);
  const refused = make.error;
  // A refusal stands at the end of a form that scrolls: it is brought into view.
  useEffect(() => {
    if (refused !== null) refusal.current?.scrollIntoView({ block: 'nearest' });
  }, [refused]);

  const pick = (patch: Partial<Picks>) => setPicks((before) => ({ ...before, ...patch }));

  const why: string | null =
    !audienceReady ? t(catalogue.isError ? 'start.why.failed' : 'start.why.checking') : options === null || resolved === null
      ? loading
        ? t('start.why.loading')
        : t('start.why.failed')
      : failed !== null ? t('start.why.failed') : !viewers.ready ? t('startImplicit.checkingViewerDefault') : !agentAccess.ready ? t('agentAccess.checking')
      : requesting !== null
        ? t('start.why.environment')
      : choosingDirectory
        ? t('start.why.directory')
      : refreshing || resolved.settling
        ? t('start.why.checking')
        : resolved.missing[0] === undefined
          ? stops.blocking
          : t(`start.why.${resolved.missing[0].kind === 'agent' && resolved.missing[0].unreported ? 'agentUnreported' : resolved.missing[0].kind}`);

  const create = () => {
    if (options === null || resolved === null || checked === null || why !== null || requesting !== null || !agentAccess.ready || !audienceReady || viewers.value === undefined) return;
    if (prepare !== undefined) {
      if (resolved.agent === null || resolved.provider === null || resolved.model === null || resolved.arrangement === null) return;
      const { first_input: _input, program: _program,workspace_edits:_edits, ...kept } = prepare.initial ?? {};
      const config: CreateThread = {
        ...kept,
        ...(name.trim() === '' ? {} : { name: name.trim() }),
        binding: { agent_id: resolved.agent.id, provider_id: resolved.provider.id, arrangement: resolved.arrangement },
        model: resolved.model.model_name, ...(resolved.effort === null ? {} : { effort: resolved.effort }),
        environment: resolved.fresh ? { new: { ...resolved.newEnvironment, ...(temporary ? { config: { 'env.lifetime': 'thread' } } : {}) } }
          : resolved.environment === null ? null : { use: resolved.environment.environment.id },
        ...(directory.trim() === '' ? {} : { directory: directory.trim() }), prepare_source: prepareSource,
        ...(fileEdit===null?{}:{workspace_edits:[fileEdit]}),
        ...(threadAccess === undefined ? {} : { access: threadAccess }), agent_access: agentAccess.value,
        let_into_environment: viewers.value,
      };
      prepare.onChoose(config); onClose(); return;
    }
    make.start({
      place: parent,
      options,
      resolved,
      name: name.trim(),
      directory: directory.trim(),
      prepareSource,
      ...(fileEdit===null?{}:{workspaceEdits:[fileEdit]}),
      temporary,
      privately: access === 'private',
      generalAccess: access,
      agentAccess: agentAccess.value,
      letIntoEnvironment: viewers.value,
      ...(stops.toolAccess === null ? {} : { toolAccess: stops.toolAccess }),
      message: message.trim(),
    });
  };

  const whereValue = resolved === null ? null : resolved.fresh ? NEW_ENVIRONMENT : (resolved.environment?.environment.id ?? picks.environment);
  // Left empty a thread works in the environment's own folder; the folder the server would name for this topic is only offered.
  const suggestedDirectory = requesting === null && resolved?.environment !== null && resolved?.environment !== undefined ? resolved.environment.directory : '';
  const fileSourceKey=JSON.stringify([reader,parent.id,directory.trim(),resolved?.newEnvironment?.files,resolved?.newEnvironment?.template_id,options?.source]);
  const fileEdit=resolved?.fresh===true?fileEdits.get(fileSourceKey)??null:null;
  useEffect(()=>{
    if(initialFileAdopted.current||initialFileEdit===null||resolved===null||reader!==firstReader.current)return;
    initialFileAdopted.current=true;
    setFileEdits((before)=>before.has(fileSourceKey)?before:new Map(before).set(fileSourceKey,initialFileEdit));
  },[fileSourceKey,initialFileEdit,reader,resolved]);
  const optionsSummary = [
    (resolved?.arrangement === null || resolved?.arrangement === undefined) ? null : t(`choiceCatalog.arrangement.${resolved.arrangement}.name`),
    directory.trim() === '' ? null : directory.trim(),
    message.trim() === '' ? null : t('startImplicit.message', { value: message.trim() }),
    fileEdit===null?null:`AGENTS.md · ${t('start.instructions.edited')}`,
  ].filter((value): value is string => value !== null).join(t('startFlow.separator'));
  const footerReason = make.pending && make.step !== null ? t(`start.making.${make.step}`) : !loading && (options === null || resolved === null) ? null : why;
  return <BindingPickerScope options={options} screen="new-thread" currentHomes={[parent.id,...(parent.parentId===null?[]:[parent.parentId])]}>{(
    <Dialog
      open={open}
      onOpenChange={(next) => !next && !make.pending && onClose()}
      size="lg"
      title={t(making ? 'start.titleTopic' : 'start.title', { parent: parent.name })}
      dismissible={!make.pending}
      footer={
        <>
          {stops.view}
          {footerReason !== null && footerReason !== stops.blocking && <span className="basis-full text-sm text-text-muted">{footerReason}</span>}
          <div role="group" aria-label={t('changeCompact.startActions')} className="flex basis-full flex-wrap justify-end gap-2" data-start-actions><span className="mr-auto inline-flex items-center"><SetupChoiceFacts options={options} resolved={resolved} observation={setupObservation} /></span>
            <Button disabled={make.pending} onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button variant="primary" pending={make.pending} disabled={why !== null} title={why ?? undefined} onClick={create}>
              {t(prepare === undefined ? 'start.create' : 'sendLater.useSetup')}
            </Button>
          </div>
        </>
      }
    >
      <div className="flex flex-col gap-4 py-2 outline-none" data-new-thread data-autofocus tabIndex={-1}>
        <Input label={t('start.options.name')} optional placeholder={t('start.options.nameDefault')} value={name} disabled={make.pending} onChange={(event) => setName(event.target.value)} autoComplete="off" />
        {parent.kind === 'topic' && <Button size="sm" variant="ghost" className="self-start" disabled={make.pending}
          onClick={() => onProgram({ ...draft, picks, message, name, generalAccess: access, directory, prepareSource, workspaceEdits:[...fileEdits] })}>{t('ask.startProgram')}</Button>}
        {options === null || resolved === null ? (
          loading ? null : (
            <>{!sameRefusal(failed, make.error) && <ErrorState compact error={failed} onRetry={retry} />}
              {picks.environment !== null && !sameRefusal(failed, make.error) && <Button size="sm" className="self-start" onClick={() => pick({ environment: null, arrangement: null })}>{t('startRecovery.elsewhere')}</Button>}
            </>
          )
        ) : (
          <>
            {resolved.providers.length === 0 && <InlineAlert tone="warning">{t('start.provider.none')}</InlineAlert>}
            {options.defaults.locks.provider && <p className="text-sm text-text-muted">{t('start.provider.locked')}</p>}

            {(resolved.providers.every((row) => !row.choosable) || resolved.agents.every((row) => !row.startable)) && <ResourceCreationActions onReadChoices={retry} />}
            <Step title={t('start.agent.title')} mark={<ChoiceOriginMark origin={resolved.origins.agent} />}>
              {resolved.agents.length === 0 ? (
                <EmptyState compact title={t('start.agent.none')} />
              ) : (
                <div className="flex flex-col gap-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <StartAgentChoice options={options} resolved={resolved} names={providerNames} disabled={make.pending} onPick={(patch, notice) => { setAgentNotice(notice); pick(patch); }} />
                  </div>
                  {agentNoticeWords(agentNotice, resolved, t) !== null && <p role="status" className="text-sm text-text-muted" data-agent-notice>{agentNoticeWords(agentNotice, resolved, t)}</p>}
                </div>
              )}
            </Step>

            <Step title={t('start.model.model')} mark={<ChoiceOriginMark origin={resolved.origins.model} />}>
              {resolved.provider !== null && resolved.models.length === 0 && <InlineAlert tone="warning">{t('start.model.none')}</InlineAlert>}
              <div className="flex flex-wrap items-center gap-2">
                <StartModelChoice options={options} resolved={resolved} names={providerNames} disabled={make.pending} onPick={(patch, notice) => { setAgentNotice(notice); pick(patch); }} />
                <ChoiceOriginMark origin={resolved.origins.effort} />
              </div>
              <ModelTranslation value={resolved.arrangements.find((row) => row.type === resolved.arrangement)?.entry.isolation.translation} />
            </Step>

            <Step title={t('start.where.title')} mark={<ChoiceOriginMark origin={resolved.origins.environment} />}>
              <Where compact assessed place={parent} options={options} value={whereValue} onChange={(next) => pick({ environment: next })} homeId={place.data?.org_id ?? ''} requesting={requesting} onRequestingChange={setRequesting} onRefresh={retry}
                newEnvironment={picks.newEnvironment} onNewEnvironmentChange={(newEnvironment) => pick({ environment: NEW_ENVIRONMENT, newEnvironment })}
                note={resolved.environmentNote} agentHere={resolved.agentHere} onLeave={onClose} onChoosingDirectoryChange={setChoosingDirectory} />
              {failed !== null && <ErrorAlert error={failed} action={<Button size="sm" onClick={retry}>{t('common.tryAgain')}</Button>} />}
              {requesting === null && <ProgramPlaceLine resolved={resolved} />}
              {requesting === null && resolved.fresh && <TemporaryChoice checked={temporary} onChange={setTemporary} disabled={make.pending} />}
            </Step>
          </>
        )}

        {resolved !== null && options !== null && viewers.value !== undefined && <>
          <NewPage place={parent} placement={requesting?.environment.placement ?? resolved.environment?.environment.placement ?? 'managed'} preset={access} onPresetChange={setAccess}
            letIntoEnvironment={viewers.value} onLetIntoEnvironmentChange={viewers.onChange} letIntoEnvironmentTooltip={viewers.tooltip}
            summary={(requesting?.environment.placement ?? resolved.environment?.environment.placement) === 'connected' ? options.access.connected : options.access.managed}
            {...(making ? { audienceName: t('places.project.newTopic') } : {})} />
        </>}
        <CreationAgentAccess access={agentAccess} disabled={make.pending} />

        <div className="flex min-w-0 items-center gap-2">
          <Button variant="ghost" className="shrink-0" aria-expanded={extraOpen} aria-controls={extraOpen ? optionsId : undefined} onClick={() => setAdvanced((value) => !value)}>{t('start.options.title')}</Button>
          {!extraOpen && optionsSummary !== '' && <span className="min-w-0 truncate text-sm text-text-muted" data-start-options-summary>{optionsSummary}</span>}
        </div>
        {extraOpen && <div id={optionsId} role="region" aria-label={t('start.options.title')} className="flex flex-col gap-3">
          {resolved !== null && options !== null && <>
              <WhereOptions place={parent} options={options} onChange={(next) => { setRequesting(null); pick({ environment: next }); }} />
              <div className="flex min-w-0 flex-col gap-1"><Input
                label={t('start.where.directory')}
                optional
                hint={t('start.where.directoryHint')}
                value={directory}
                onChange={(event) => setDirectory(event.target.value)}
                autoComplete="off"
              />
                {directory.trim() === '' && suggestedDirectory !== '' && <Button size="sm" variant="ghost" className="self-start" data-directory-suggestion
                  onClick={() => setDirectory(suggestedDirectory)}>{t(resolved.environment?.used === 'topic' ? 'start.where.directorySuggestTopic' : 'start.where.directorySuggestNew', { directory: suggestedDirectory })}</Button>}
                <DirectorySign environmentId={requesting !== null || resolved.fresh ? null : (resolved.environment?.environment.id ?? null)} directory={directory.trim()} />
              </div>
              {requesting === null && !resolved.fresh && resolved.environment !== null && <WorkspaceInstructions environmentId={resolved.environment.environment.id} directory={directory.trim()} />}
              {requesting===null&&resolved.fresh&&<StagedWorkspaceInstructions key={fileSourceKey} sourceKey={fileSourceKey} directory={directory.trim()} files={resolved.newEnvironment?.files} value={fileEdit} onChange={(edit)=>setFileEdits((before)=>new Map(before).set(fileSourceKey,edit))}/>}
              <RepositoryChoice source={options.source} checked={prepareSource} onChange={setPrepareSource} />
              {requesting === null && <ArrangementSection resolved={resolved} refreshing={refreshing} onChange={(type) => pick({ arrangement: type })} />}

          </>}
          {prepare === undefined && <Textarea label={t('start.message.title')} rows={3} value={message} onChange={(event) => setMessage(event.target.value)} />}
        </div>}

        {make.error !== null && (
          <div ref={refusal} className="flex flex-col gap-2">
            <ErrorAlert error={make.error} message={bindingReason(make.error, t) ?? undefined} />
            {(make.standing.topic !== null || make.standing.environment !== null) && (
              <InlineAlert tone="info">
                {[make.standing.topic === null ? null : t('start.made.topic', { name: make.standing.topic.name }), make.standing.environment === null ? null : t('start.made.environment', { name: make.standing.environment.name })]
                  .filter((line): line is string => line !== null)
                  .join(' ')}
              </InlineAlert>
            )}
          </div>
        )}
      </div>
    </Dialog>
  )}</BindingPickerScope>;
}

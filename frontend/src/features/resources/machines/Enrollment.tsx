/** Platform installer command and enrollment progress.
 *
 * Each command belongs to one role/handover selection. Changing a choice replaces the token;
 * the dialog never appends permissions to an already issued command.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link, useNavigate } from '@tanstack/react-router';
import { LoaderCircle } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { Trans, useTranslation } from 'react-i18next';

import { createHostToken, createMachineToken, hostKey, machineEnrollmentInfoQuery, machineKey } from '@/api/resources';
import { ENROLLMENT_READ_AGAIN_MS, enrollmentProgressQuery } from '@/api/enrollment';
import { InstallationGateway } from '@/features/gateways/InstallationGateway';
import { applyRow } from '@/api/cache';
import { onUserEvent } from '@/realtime/stores/user';
import type { EnrollmentToken, MachineOs,NewResourceAccess } from '@/generated/api-types';
import { CommandBox } from '@/features/resources/Facts';
import { TaskGuideLink } from '@/features/help/TaskGuideLink';
import { HomePicker,useHomeChoices } from '@/features/resources/HomePicker';
import { NewAccess } from '@/features/resources/NewAccess';
import { CONNECTOR_ROLES, EnrollmentRoles, type ConnectorRole } from '@/features/resources/machines/EnrollmentRoles';
import { defaultFolder, useFirstEnvironment } from '@/features/resources/machines/FirstFolder';
import { useNewProjectPlace, useNewThreadPlace } from '@/features/resources/machines/useNewThreadPlace';
import { openNodeDialog } from '@/features/navigation/NodeDialogs';
import { FirstProgramsLines, useFirstPrograms } from '@/features/resources/machines/FirstPrograms';
import { Hint } from '@/features/help/Hint';
import { OS_NAMES } from '@/features/resources/machines/facts';
import { newActKey } from '@/lib/requests';
import { MINUTE_MS, useNow } from '@/lib/time';
import { Button } from '@/ui/Button';
import { Dialog } from '@/ui/Dialog';
import { ErrorAlert,ErrorState } from '@/ui/ErrorState';
import { InlineAlert } from '@/ui/InlineAlert';
import { SkeletonRows } from '@/ui/Skeleton';
import { Switch } from '@/ui/Switch';
import { Input } from '@/ui/Input';
import { Select } from '@/ui/Select';
import { Tabs } from '@/ui/Tabs';
import { toast } from '@/ui/Toast';

/** The browser's platform is the initial connector command; a node's command starts on Linux. */
export function guessOs(agent: string): MachineOs {
  const text = agent.toLowerCase();
  if (text.includes('win')) return 'windows';
  if (text.includes('mac') || text.includes('iphone') || text.includes('ipad')) return 'macos';
  return 'linux';
}

/** The server's literal argument rules, including every single-quote delimiter PowerShell accepts. */
function installerWord(value: string, os: MachineOs): string {
  return "'" + (os === 'windows' ? value.replace(/['\u2018-\u201b]/gu, (quote) => quote + quote) : value.replaceAll("'", "'\\''")) + "'";
}

/** How wide the machine's own ceiling for an agent's tools is set: as strict as the computer can keep, or one of the two ends. */
export type ToolAccess = 'keep' | 'workspace' | 'full';
const TOOL_ACCESS: readonly ToolAccess[] = ['keep', 'workspace', 'full'];

/** Commands already contain the exact choices authenticated by their token. */
export interface InstallOptions {foreground:boolean;instance:string;node:boolean;gateway?:string;name?:string;folder?:string;programs?:boolean;toolAccess?:ToolAccess;doors?:{files:boolean;terminal:boolean};home?:boolean}

/** The connector's data directory as the installer places it, as one word of the system's shell. */
function dataDirectory(os: MachineOs, options: Pick<InstallOptions, 'instance'>): string {
  const instance=/^[a-zA-Z0-9_-]+$/u.test(options.instance)?options.instance:'';
  const root=os==='macos'?'$HOME/Library/Application Support/Orch/connector':'${XDG_DATA_HOME:-$HOME/.local/share}/orch-connector';
  return os==='windows'?`(Join-Path $env:LOCALAPPDATA 'Orch/connector${instance===''?'':`/instances/${instance}`}')`
    :'"'+root+(instance===''?'':'/instances/'+instance)+'"';
}

/** What starts an installed and enrolled connector (or Node) in the foreground: the installer's own last line when it placed
 * no service, and the end of the install command when Foreground is chosen. */
export function startCommand(os: MachineOs, options: Pick<InstallOptions, 'instance' | 'node'>): string {
  if (options.node) return '/usr/local/bin/orch-node --config /etc/orch/orch.toml run';
  const data = dataDirectory(os, options);
  return os === 'windows' ? `& (Join-Path $env:LOCALAPPDATA 'Orch/orch-connector.exe') --data-dir ${data} run`
    : `"$HOME/.local/bin/orch-connector" --data-dir ${data} run`;
}

export function commandFor(token: EnrollmentToken, os: MachineOs,options?:InstallOptions): string {
  let command=token.commands[os];
  if(options===undefined) return command;
  if(options.node && os!=='linux') return command;
  const instance=/^[a-zA-Z0-9_-]+$/u.test(options.instance)?options.instance:'';
  const data=dataDirectory(os, options);
  if(options.foreground) command+=os==='windows'?' -NoService':' --no-service';
  if(!options.node && instance!=='') command+=(os==='windows'?' -DataDir ':' --data-dir ')+data;
  if(options.gateway!==undefined) {
    // Catalogue IDs are data even when an operator uses shell metacharacters in one.
    const gateway=/^[a-zA-Z0-9_-]+$/u.test(options.gateway)?options.gateway
      : installerWord(options.gateway, os);
    command+=(os==='windows'?' -Gateway ':' --gateway ')+gateway;
  }
  const name = options.name?.trim() ?? '';
  if (name !== '') {
    const quoted = installerWord(name, os);
    command += (os === 'windows' ? ' -Name ' : ' --name ') + quoted;
  }
  // The folder to work in is made and offered as the machine's directory for environments by the installer itself.
  const folder = options.folder?.trim() ?? '';
  if (!options.node && folder !== '') command += (os === 'windows' ? ' -Folder ' : ' --folder ') + installerWord(folder, os);
  // The installer lists the agent programs it finds on that computer in the machine's own limits.
  if (!options.node && options.programs===true) command += os === 'windows' ? ' -Programs found' : ' --programs found';
  // The installer sets the machine's own ceiling for the agents' tools after it has listed the programs.
  if (!options.node && options.toolAccess !== undefined) command += (os === 'windows' ? ' -ToolAccess ' : ' --tool-access ') + options.toolAccess;
  // The doors Orch may use on that computer are shut in its own policy as shipped; the installer's own default is none, so only
  // an opened door is named.
  const doors=[...(options.doors?.files===true?['files']:[]),...(options.doors?.terminal===true?['terminal']:[])];
  if (!options.node && doors.length>0) command += (os === 'windows' ? ' -Doors ' : ' --doors ') + doors.join(',');
  // The directories environments may use are the folder alone as shipped; the installer's own default is that, so only the home is named.
  if (!options.node && options.home===true) command += os === 'windows' ? ' -Folders home' : ' --folders home';
  // --no-service remains an install-only switch for scripts. The screen's Foreground choice
  // completes the workflow in this same command, without requiring a second manual step.
  if(options.foreground) command+=os==='windows' && !options.node?`; if ($?) { ${startCommand(os, options)} }`:` && ${startCommand(os, options)}`;
  return command;
}

/** The help mark of a switch of the first screen: one slot of one width for each, so that the switches share a right edge whether the mark is drawn (a guide entry shows its "?" once) or not. */
function HelpSlot({ id }: { id: Parameters<typeof Hint>[0]['id'] }) {
  return <span className="inline-flex size-6 shrink-0 items-center justify-center"><Hint id={id} /></span>;
}

type Selection = { name: string } & (
  | { kind: 'connector'; home: string; roles: ConnectorRole[]; delegate: ConnectorRole[]; dedicated: boolean }
  | { kind: 'node'; home: string; access:NewResourceAccess; delegate_policy: boolean });

interface Made {
  name: string;
  kind: Selection['kind'];
  stamp: string;
  token: EnrollmentToken;
}

/** One open dialog owns its choices, command and progress; closing it retains no token in application state. */
export function AddMachineDialog({ onClose,initialKind='connector' }: { onClose: () => void;initialKind?:'connector'|'node' }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const opened = useRef(false);
  const left = useRef(false);
  const now = useNow();
  const [name, setName] = useState('');
  const [roles, setRoles] = useState<ConnectorRole[]>(['environment', 'agent', 'provider']);
  const [delegated, setDelegated] = useState<ConnectorRole[]>([]);
  const [node, setNode] = useState(initialKind==='node');
  // Whether the installer lists the agent programs it finds there; on wherever the machine offers the agent role.
  const [programsChoice,setProgramsChoice]=useState(true);
  const [toolAccess,setToolAccess]=useState<ToolAccess>('keep');
  // What the person chose for the two doors; until one is chosen, the door follows whose computer this is.
  const [doorChoice,setDoorChoice]=useState<{files:boolean|null;terminal:boolean|null;home:boolean|null}>({files:null,terminal:null,home:null});
  // Everything past the first screen of a computer's own setup: how it is kept running, its gateway, instance, roles and home.
  const [optionsOpen,setOptionsOpen]=useState(initialKind==='node');
  const [nodeDelegated, setNodeDelegated] = useState(false);
  const [dedicated, setDedicated] = useState(false);
  const [home, setHome] = useState('');
  const [access,setAccess]=useState<NewResourceAccess>('defaults');
  const homeChoices=useHomeChoices(home).choices;
  const homeName=homeChoices.find((choice)=>choice.id===home)?.label ?? '';
  const [os, setOs] = useState<MachineOs>(() => guessOs(typeof navigator === 'undefined' ? '' : navigator.userAgent));
  const [foreground,setForeground]=useState(false);
  const [instance,setInstance]=useState('');
  const [gateway,setGateway]=useState('automatic');
  // What is typed there; until something is, the machine's own way of writing its home.
  const [typedFolder,setTypedFolder]=useState<string|null>(null);
  const info=useQuery(machineEnrollmentInfoQuery);
  const instanceValid=node || instance==='' || /^[a-zA-Z0-9_-]+$/u.test(instance);
  const chosenName = name.trim();
  const selection = useMemo<Selection>(() => node
    ? { kind: 'node', name: chosenName, home, access,delegate_policy: nodeDelegated }
    : { kind: 'connector', name: chosenName, home, roles: CONNECTOR_ROLES.filter((role) => roles.includes(role)),
        delegate: CONNECTOR_ROLES.filter((role) => roles.includes(role) && delegated.includes(role)), dedicated },
  [node, chosenName, home, access, nodeDelegated, roles, delegated, dedicated]);
  const stamp = JSON.stringify(selection);
  const valid = selection.kind === 'node' ? selection.home !== '' : selection.roles.length > 0;

  const make = useMutation({
    gcTime:0,
    mutationFn: async (selected: Selection): Promise<Made> => {
      const requestedName = selected.name === '' ? {} : { name_hint: selected.name };
      const token = selected.kind === 'node'
        ? await createHostToken({ ...requestedName, home_id: selected.home, access:selected.access, delegate_policy: selected.delegate_policy }, newActKey())
        : await createMachineToken(newActKey(), { ...requestedName, roles: selected.roles, delegate: selected.delegate, dedicated: selected.dedicated,
            ...(selected.home === '' ? {} : { home_id: selected.home }) });
      return { kind: selected.kind, name: selected.name, stamp: JSON.stringify(selected), token };
    },
  });
  const { mutate } = make;
  // An unnamed token accepts the name reported by the installer. A named token keeps its issued name.
  const issued = make.data;
  const commandStamp = issued?.name === '' ? JSON.stringify({ ...selection, name: '' }) : stamp;
  const made = issued?.stamp === commandStamp ? issued : undefined;
  const receipt = made?.token.receipt ?? undefined;
  const progress = useQuery({ ...enrollmentProgressQuery(receipt ?? ''), enabled: receipt !== undefined });
  const refetchProgress = progress.refetch;
  useEffect(() => {
    if (receipt === undefined) return;
    // A new connection or a new join of the person's feed may have missed the one notice: read the progress again.
    const again = () => { void refetchProgress({ cancelRefetch: false }); };
    const stopConnected = onUserEvent('connected', again);
    const stopRejoined = onUserEvent('rejoined', again);
    return () => { stopConnected(); stopRejoined(); };
  }, [receipt, refetchProgress]);
  const status = !progress.isError && progress.data?.receipt === receipt ? progress.data : undefined;
  const machine = made?.kind === 'connector' ? status?.machine ?? undefined : undefined;
  const host = made?.kind === 'node' ? status?.host ?? undefined : undefined;
  useEffect(() => {
    if (machine !== undefined) applyRow(queryClient, { kind: 'machine', id: machine.id, value: { ...machine }, insert: true });
    if (host !== undefined) applyRow(queryClient, { kind: 'host', id: host.id, value: { ...host }, insert: true });
  }, [machine, host, queryClient]);
  const expiresAt = made === undefined ? null : Date.parse(made.token.expires_at);
  const expired = expiresAt !== null && expiresAt <= now;
  const arrived = host ?? machine;
  const connected = host?.machine.online ?? machine?.online ?? false;
  const minutesLeft = expiresAt === null || expiresAt <= now ? 0 : Math.max(1, Math.floor((expiresAt - now) / MINUTE_MS));
  const failure = make.isError && JSON.stringify(make.variables) === stamp ? make.error : undefined;
  // Until its machine is online the dialog reads its progress again a few seconds apart, on a clock of its own: the one
  // live notice can be lost (see ENROLLMENT_READ_AGAIN_MS), and a query's own interval starts over at every change of the
  // progress, each row of the machine it follows included, so it could put the read off for as long as they keep coming.
  useEffect(() => {
    if (receipt === undefined || connected || expired) return;
    const timer = setInterval(() => { void refetchProgress({ cancelRefetch: false }); }, ENROLLMENT_READ_AGAIN_MS);
    return () => clearInterval(timer);
  }, [receipt, connected, expired, refetchProgress]);

  const folder = node || !roles.includes('environment') ? '' : (typedFolder ?? defaultFolder(os)).trim();
  // The first environment is made for a person who connects a machine to work on, in the folder they named.
  const firstWanted = made?.kind === 'connector' && folder !== '' && machine !== undefined;
  const first = useFirstEnvironment(machine?.id, connected, folder, firstWanted);
  const environmentShown = firstWanted && !first.missing;
  // Its agent programs, as the installer listed them: a profile for each, and the sign-in on the person's press.
  const programs = !node && roles.includes('agent') && programsChoice;
  const programsWanted = made?.kind === 'connector' && programs && machine !== undefined;
  const firstPrograms = useFirstPrograms(machine?.id, connected, programsWanted, home !== '' ? home : homeChoices.find((choice) => choice.personal)?.id ?? '');
  const stays = environmentShown || programsWanted;
  const firstProgram = firstPrograms.programs.find((one) => one.agent !== null);
  const ownHome = home !== '' ? home : homeChoices.find((choice) => choice.personal)?.id ?? '';
  const place = useNewThreadPlace(first.environmentId !== null, ownHome);
  // A first day has no place to start a thread in: the act is a first project, in the person's own home.
  const homePlace = useNewProjectPlace(first.environmentId !== null && place === null, ownHome);
  useEffect(() => {
    if (arrived === undefined || !connected || left.current) return;
    if (!opened.current) {
      opened.current = true;
      if (host !== undefined) queryClient.setQueryData(hostKey(host.id), host);
      else if (machine !== undefined) queryClient.setQueryData(machineKey(machine.id), machine);
      toast({ tone: 'success', title: t(host === undefined ? 'machines.add.connected' : 'hosts.add.connected') });
    }
    // A machine that was given a folder to work in stays in view until its first environment is there or cannot be made.
    if (stays) return;
    left.current = true;
    onClose();
    if (host !== undefined) void navigate({ to: '/resources/hosts/$id', params: { id: host.id } });
    else if (machine !== undefined) void navigate({ to: '/resources/machines/$id', params: { id: machine.id },
      ...(machine.roles.includes('agent') ? { search: { tab: 'programs' } } : {}) });
  }, [arrived, connected, host, machine, navigate, onClose, queryClient, t, stays]);

  const mayShow=info.data?.secure===true && !info.isError && valid && instanceValid;
  // A machine whose home is a person's own home is that person's computer: Orch may change files and open terminals on it.
  // A machine added to a team's or an organisation's home is for others' use: both doors stay as the machine ships them.
  const ownComputer=homeChoices.find((choice)=>choice.id===ownHome)?.personal===true;
  const doorsShown=!node && roles.includes('environment');
  const doors={files:doorsShown && (doorChoice.files ?? ownComputer),terminal:doorsShown && (doorChoice.terminal ?? ownComputer)};
  // The directories environments may use follow the same: the home on a person's own computer, only the folder for work elsewhere.
  const wholeHome=doorsShown && (doorChoice.home ?? ownComputer);
  const install={foreground,instance,node,gateway,name,folder,programs,doors,home:wholeHome,...(programs?{toolAccess}:{})};
  const directory=node?'/var/lib/orch-node':os==='windows'?'%LOCALAPPDATA%\\Orch\\connector':os==='macos'?'~/Library/Application Support/Orch/connector':'~/.local/share/orch-connector';
  const data=instance!=='' && !node?`${directory}/instances/${instance}`:directory;
  const bin=os==='windows'?'%LOCALAPPDATA%\\Orch':'~/.local/bin';
  // Keep the act that opened the dialog; role choices change the installer, not its name.
  const title = t(initialKind === 'node' ? 'hosts.add.title' : 'machines.add.title');
  return <Dialog open onOpenChange={(next) => !next && !make.isPending && onClose()} size="lg"
    title={title}
    footer={<><TaskGuideLink guide="connect-a-machine" heading={t('machineInstallation.connectHeading')} /><Button variant="secondary" onClick={onClose}>
      {t('common.close')}
    </Button>{first.environmentId!==null && place!==null && !firstPrograms.registering && <Button variant="primary" onClick={()=>{ onClose(); openNodeDialog({ type: 'new-thread', parent: place, environment: first.environmentId ?? '',
      ...(firstProgram?.agent?.id === undefined ? {} : { agent: firstProgram.agent.id }),
      ...(firstProgram?.provider?.status === 'ready' ? { provider: firstProgram.provider.id } : {}) }); }}>{t('machines.add.newThreadHere')}</Button>}{first.environmentId!==null && place===null && homePlace!==null && <Button variant="primary" onClick={()=>{ onClose(); openNodeDialog({ type: 'new-project', parent: homePlace }); }}>{t('machines.add.newProject')}</Button>}{arrived===undefined && (made===undefined || expired) && <Button action="show" variant="primary" pending={make.isPending} disabled={!mayShow} onClick={()=>mutate(selection)}>{t('machineInstallation.showCommand')}</Button>}</>}>
    <div className="flex flex-col gap-4 py-2" data-tutorial-target="machine-enrollment">
      {arrived === undefined && <Input label={t('resources.edit.name')} optional placeholder={t('machines.add.nameDefault')} value={name} disabled={make.isPending}
        onChange={(event) => setName(event.target.value)} autoComplete="off" />}
      {arrived === undefined && !node && roles.includes('environment') && <Input label={t('machines.add.folder')} hint={t('machines.add.folderHint')}
        value={typedFolder ?? defaultFolder(os)} onChange={(event) => setTypedFolder(event.target.value)} autoComplete="off" spellCheck={false} />}
      {arrived === undefined && !node && roles.includes('agent') && <Switch name={t('machines.add.programs')} help={<HelpSlot id="machine-programs" />}
        checked={programsChoice} onCheckedChange={setProgramsChoice} />}
      {arrived === undefined && programs && <Select label={t('machines.add.toolAccess')} value={toolAccess} onValueChange={(value)=>setToolAccess(TOOL_ACCESS.find((one)=>one===value) ?? 'keep')}
        options={TOOL_ACCESS.map((value)=>({value,label:t(`machines.add.toolAccessChoices.${value}`)}))}/>}
      {arrived === undefined && doorsShown && <div className="flex flex-col gap-2" data-machine-doors>
        <Switch name={t('machines.add.doorFiles')} help={<HelpSlot id="machine-doors-files" />} checked={doors.files}
          onCheckedChange={(checked)=>setDoorChoice((current)=>({...current,files:checked}))} />
        <Switch name={t('machines.add.doorTerminal')} help={<HelpSlot id="machine-doors-terminal" />} checked={doors.terminal}
          onCheckedChange={(checked)=>setDoorChoice((current)=>({...current,terminal:checked}))} />
        <Switch name={t(wholeHome?'machines.add.foldersHome':'machines.add.foldersFolder')} help={<HelpSlot id="machine-folders" />} checked={wholeHome}
          onCheckedChange={(checked)=>setDoorChoice((current)=>({...current,home:checked}))} />
      </div>}
      {info.isPending && <SkeletonRows read={info} rows={1}/>}
      {info.isError && <ErrorState compact error={info.error} retrying={info.isRefetching} onRetry={()=>void info.refetch()}/>}
      {progress.isError && <ErrorState compact error={progress.error} retrying={progress.isRefetching} onRetry={()=>void progress.refetch()}/>}
      {info.data?.secure===false && <InlineAlert tone="warning" action={<Button size="sm" onClick={()=>void info.refetch()}>{t('machineInstallation.retry')}</Button>}>{t('machineInstallation.configureAddress',{setting:info.data.configure ?? 'public_url'})}</InlineAlert>}
      {failure!==undefined && <ErrorAlert error={failure}/>}
      {made!==undefined && expired && <p className="text-sm text-text-muted">{t('machines.add.expired')}</p>}
      {made!==undefined && !expired && mayShow && !progress.isError && arrived===undefined && <>
        {node?<CommandBox command={commandFor(made.token,'linux',install)} label={t('machines.add.copy')}/>:<Tabs label={t('machines.add.systems')} value={os} onValueChange={setOs}
          tabs={(['linux','macos','windows'] as const).map((value)=>({value,label:OS_NAMES[value],panel:<CommandBox command={commandFor(made.token,value,install)} label={t('machines.add.copy')}/>}))}/>}
        <p className="text-sm text-text-muted">{t('machines.add.validFor',{count:minutesLeft})}</p>
        <p role="status" className="flex items-center gap-2 text-sm text-text-muted"><LoaderCircle className="animate-spin" aria-hidden/>{t('machines.add.waiting')}</p>
      </>}
      {arrived === undefined && !node && <div className="flex items-center gap-2">
        <Button variant="ghost" className="shrink-0" aria-expanded={optionsOpen} aria-controls="add-machine-options" onClick={()=>setOptionsOpen((value)=>!value)}>{t('start.options.title')}</Button>
      </div>}
      {arrived === undefined && (optionsOpen || node) && <div id="add-machine-options" role="region" aria-label={t('start.options.title')} className="flex flex-col gap-4">
        <p className="text-sm wrap-anywhere text-text-muted">{t(node?'machineInstallation.nodeSummary':'machineInstallation.connectorSummary',{data,bin})}</p>
        <Select label={t('machineInstallation.runMode')} value={foreground?'foreground':'service'} onValueChange={(value)=>setForeground(value==='foreground')}
          options={[{value:'service',name:t(node?'machineInstallation.systemService.name':'machineInstallation.userService.name'),description:t(node?'machineInstallation.systemService.description':'machineInstallation.userService.description')},
            {value:'foreground',name:t('machineInstallation.foreground.name'),description:t('machineInstallation.foreground.description')}]}/>
        <InstallationGateway value={gateway} onChange={setGateway} disabled={make.isPending}/>
        {!node && <Input label={t('machineInstallation.instance')} optional error={!instanceValid?t('machineInstallation.instanceInvalid'):undefined}
          value={instance} onChange={(event)=>setInstance(event.target.value)} autoComplete="off"/>}
        <EnrollmentRoles roles={roles} delegated={delegated} node={node} nodeDelegated={nodeDelegated}
          onRole={(role, checked) => {
            if (node && checked) { setNode(false); setRoles([role]); }
            else setRoles((current) => checked ? [...current.filter((entry) => entry !== role), role] : current.filter((entry) => entry !== role));
            if (!checked) setDelegated((current) => current.filter((entry) => entry !== role));
          }}
          onDelegate={(role, checked) => setDelegated((current) => checked ? [...current.filter((entry) => entry !== role), role] : current.filter((entry) => entry !== role))}
          onNode={(checked) => { setNode(checked); if (checked) setOs('linux'); }}
          onNodeDelegate={setNodeDelegated} />
        <HomePicker value={home} onChange={setHome} preferPersonal={!node} hint={t(node ? 'hosts.add.homeHint' : 'machines.add.homeHint')} />
        {node && <NewAccess value={access} onChange={setAccess} home={homeName} disabled={make.isPending}/>}
        {!node && <Switch name={t('machines.policy.fullControl')}
          description={t('machines.policy.fullControlDescription')}
          checked={dedicated} onCheckedChange={setDedicated} />}
      </div>}
      {!valid && <p className="text-sm text-text-muted">{t(node?'machines.add.chooseHome':'machines.add.chooseRole')}</p>}
      {machine !== undefined && connected && environmentShown && <FirstEnvironmentLine machineId={machine.id} machineName={machine.name} folder={folder} first={first} />}
      {machine !== undefined && connected && programsWanted && <FirstProgramsLines machineName={machine.name} first={firstPrograms} />}
      {arrived !== undefined && !connected && <InlineAlert tone="info" title={t('machines.add.arrived', { name: arrived.name })}>
        {t('machines.add.waiting')}
        {/* A service starts it by itself; where the installer could place none, it says to start it, and so does this. */}
        {!foreground && <span className="mt-2 flex flex-col gap-1">{t('machines.add.startIt')}
          <CommandBox command={startCommand(node ? 'linux' : os, install)} label={t('machines.add.copy')} /></span>}
      </InlineAlert>}
    </div>
  </Dialog>;
}

/** What became of the machine's first environment, in one line: waiting for the folder, being registered, ready, or refused and why. */
function FirstEnvironmentLine({ machineId, machineName, folder, first }: { machineId: string; machineName: string; folder: string; first: ReturnType<typeof useFirstEnvironment> }) {
  const { t } = useTranslation();
  if (first.environmentId !== null) return <InlineAlert tone="success"><span role="status"><Trans i18nKey="machines.add.folderReady" values={{ name: first.name }}
    components={{ env: <Link to="/resources/environments/$id" params={{ id: first.environmentId }} className="font-medium text-accent-text hover:underline" /> }} /></span></InlineAlert>;
  if (first.error !== null && first.error !== undefined) return <ErrorAlert error={first.error}
    action={<Link to="/resources/machines/$id" params={{ id: machineId }} className="text-sm text-accent-text hover:underline">{t('machines.add.open', { name: machineName })}</Link>} />;
  return <p role="status" className="flex items-center gap-2 text-sm text-text-muted"><LoaderCircle className="animate-spin" aria-hidden />
    {first.checking ? t('machines.add.folderChecking') : t('machines.add.folderRegistering', { folder })}</p>;
}

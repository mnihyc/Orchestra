/** One explanation of actual sandbox capability, limits and permitted recovery acts, before and after binding. */
import { Link } from '@tanstack/react-router';
import type { TFunction } from 'i18next';
import { X } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { Environment, EnvironmentSandboxReadiness, SandboxReadiness } from '@/generated/api-types';
import { openChange } from '@/features/change/target';
import { holds } from '@/lib/permissions';
import { executorTitle } from '@/features/resources/executorNames';
import { currentLocale } from '@/i18n';
import { InlineAlert } from '@/ui/InlineAlert';
import { HelpHint } from '@/ui/HelpHint';
import { IconButton } from '@/ui/IconButton';
import { Button } from '@/ui/Button';

type Mode=SandboxReadiness['requested'];
const ORDER:Record<Mode,number>={read_only:0,workspace:1,open:2};

function needed(value:EnvironmentSandboxReadiness) {
  const report=value.sandbox;
  const usable=report.enforceable.filter((mode)=>report.agent_modes.length===0 || report.agent_modes.includes(mode));
  return usable.reduce<Mode|null>((lowest,mode)=>lowest===null || ORDER[mode]<ORDER[lowest]?mode:lowest,null);
}

/** What the tools that carry out a turn's commands can enforce on `name`, the machine or the environment, in one
 * sentence: the agent's own tools, or the executor's that run them instead. */
export function sandboxCapability(report:SandboxReadiness,name:string,t:TFunction):string {
  const reference='executor_ref' in report?report.executor_ref:null;
  const executor=report.executor===null?t('sandboxReadiness.nativeTools'):executorTitle(reference,currentLocale()) ?? t('sandboxReadiness.executorUnknown');
  const mode=(mode:Mode)=>t(`sandboxReadiness.modes.${mode}.name`);
  return report.enforceable.length===0?t('sandboxReadiness.unreported',{name,executor}):
    report.enforceable.length===1 && report.enforceable[0]==='open'?t('sandboxReadiness.unconfined',{name,executor}):
      t('sandboxReadiness.enforces',{name,executor,modes:report.enforceable.map(mode).join(', ')});
}

/** Why a level cannot be had, as a clause: the program's own sentence, or what the tools that carry out the commands report. */
export function sandboxCause(report:SandboxReadiness,name:string,t:TFunction):string {
  const own=report.reason?.trim();
  return (own!==undefined && own!=='' ? own : sandboxCapability(report,name,t)).replace(/\.$/,'');
}

/** The same words appear in the machine's readiness and the blocked thread's status: where the level cannot be had, two short
 * sentences, what cannot be had and why as a fact, then the one act. */
export function sandboxWords(value:EnvironmentSandboxReadiness,t:TFunction):string {
  const report=value.sandbox;
  const name=value.machine?.name ?? value.environment.name;
  const mode=(mode:Mode)=>t(`sandboxReadiness.modes.${mode}.name`);
  if (report.ready) {
    const capability=sandboxCapability(report,name,t);
    const limit=t('sandboxReadiness.limit',{requested:mode(report.requested),widest:mode(report.widest),source:t(`sandboxReadiness.sources.${report.source}.name`)});
    const templateLimit=report.template_limit;
    const template=templateLimit===null?'':t('sandboxReadiness.templateLimit',{mode:mode(templateLimit)});
    return `${capability} ${limit} ${template}`.trim();
  }
  const said=t('sandboxReadiness.cannot',{mode:mode(report.requested),place:value.environment.name,machine:name,cause:sandboxCause(report,name,t)});
  const target=needed(value);
  const templateLimit=report.template_limit;
  const act=target===null?t(report.enforceable.length===0?'sandboxReadiness.probe':'sandboxReadiness.changeAgent')
    :ORDER[report.requested]<ORDER[target]?t('sandboxReadiness.changePlace',{mode:mode(target)})
      :ORDER[report.machine_limit]<ORDER[target]?t('sandboxReadiness.changeMachine',{mode:mode(target)})
        :templateLimit!==null && ORDER[templateLimit]<ORDER[target]?t('sandboxReadiness.changeTemplate',{mode:mode(target)})
          :t('sandboxReadiness.alternative',{mode:mode(report.requested)});
  return `${said} ${act}`;
}

/** Links only offer machine management when the server grants that authority. */
export function SandboxActions({value,here=false}:{value:EnvironmentSandboxReadiness;here?:boolean}) {
  const {t}=useTranslation();
  if (value.sandbox.ready) return null;
  const target=needed(value);
  const machine=value.machine;
  const policy=target!==null && ORDER[value.sandbox.machine_limit]<ORDER[target] && value.policy_manage && machine!==null;
  return <div className="flex flex-wrap items-center gap-3 text-sm">
    {policy && <Link to="/resources/machines/$id" params={{id:machine.id}} search={{tab:'policy'}} className="min-w-0 wrap-anywhere text-accent underline">{t('sandboxReadiness.openPolicy',{name:machine.name})}</Link>}
    {!here && <Link to="/resources/environments/$id" params={{id:value.environment.id}} className="min-w-0 wrap-anywhere text-accent underline">{t('sandboxReadiness.openEnvironment')}</Link>}
  </div>;
}

export function SandboxReadinessNotice({value,here=false,onRecover}:{value:EnvironmentSandboxReadiness;here?:boolean;onRecover?:()=>void}) {
  const {t}=useTranslation();
  const title=t(value.sandbox.ready?'sandboxReadiness.ready':'sandboxReadiness.blocked',{name:value.environment.name});
  return <InlineAlert tone={value.sandbox.ready?'success':'warning'} title={t(value.sandbox.ready?'sandboxReadiness.ready':'sandboxReadiness.blocked',{name:value.environment.name})}
    action={<div className="flex flex-wrap items-center gap-2"><HelpHint term={title} what={<>{sandboxWords(value,t)}{value.sandbox.reason===null||!value.sandbox.ready?null:<p>{value.sandbox.reason}</p>}</>} />
      <SandboxActions value={value} here={here} />{onRecover!==undefined && <Button size="sm" onClick={onRecover}>{t('change.env.menu.move')}</Button>}</div>} />;
}

/** The individual environment uses the native comparison, without another read or a self-link. While the environment is
 * still being made nothing in it could have reported its tools yet, so nothing is said to need attention (it said so,
 * with "Move to another machine", for the seconds a new environment takes). */
export function EnvironmentReadinessNotice({environment}:{environment:Environment}) {
  const value=environment.sandbox_readiness;
  if(value===undefined || value===null || value.sandbox.ready || environment.status==='provisioning') return null;
  const manage=holds(environment.access,'environment.manage');
  return <SandboxReadinessNotice value={value} here {...(manage ? {
    onRecover:()=>openChange({kind:'environment',id:environment.id,name:environment.name},{kind:'move'}),
  }:{})} />;
}

/** One line per environment, outside the machine's tabs. A changed boundary can be shown again;
 * repeated observations of the same boundary do not undo the reader's dismissal.
 */
export function MachineSandboxReadiness({ values }: { values: EnvironmentSandboxReadiness[] }) {
  const { t } = useTranslation();
  const [dismissed, setDismissed] = useState<Record<string, string>>({});
  const environments = new Map<string, EnvironmentSandboxReadiness>();
  for (const value of values) {
    const previous = environments.get(value.environment.id);
    if (previous === undefined || !value.sandbox.ready) environments.set(value.environment.id, value);
  }
  const visible = [...environments.values()].map((value) => ({ value, signature: JSON.stringify({ ...value.sandbox,
    enforceable: [...value.sandbox.enforceable].sort(), agent_modes: [...value.sandbox.agent_modes].sort(), policy_manage: value.policy_manage }) }))
    .filter(({ value, signature }) => dismissed[value.environment.id] !== signature);
  if (visible.length === 0) return null;
  return <ul className="flex flex-col gap-1 text-sm" aria-label={t('sandboxReadiness.summary')}>
    {visible.map(({ value, signature }) => <li key={value.environment.id} className="flex items-center gap-2">
      <Link to="/resources/environments/$id" params={{ id: value.environment.id }} className="min-w-0 flex-1 truncate text-accent underline">{value.environment.name}</Link>
      <span className={value.sandbox.ready ? 'shrink-0 whitespace-nowrap text-text-muted' : 'shrink-0 whitespace-nowrap text-warning-text'}>{t(value.sandbox.ready ? 'sandboxReadiness.modeReady' : 'sandboxReadiness.modeBlocked', { mode: t(`sandboxReadiness.modes.${value.sandbox.requested}.name`) })}</span>
      <HelpHint term={value.environment.name} what={<>{sandboxWords(value, t)}{value.sandbox.reason === null || !value.sandbox.ready ? null : <p>{value.sandbox.reason}</p>}</>} where={value.sandbox.ready ? undefined : <SandboxActions value={value} />} />
      <IconButton size="sm" icon={<X aria-hidden />} label={t('sandboxReadiness.dismiss', { name: value.environment.name })} onClick={() => setDismissed((previous) => ({ ...previous, [value.environment.id]: signature }))} />
    </li>)}
  </ul>;
}

/** A plan's counts retain the service's units and one bounded list of visible dependent names. */
import { useTranslation } from 'react-i18next';
import { useState } from 'react';
import { useQuery, type UseQueryResult } from '@tanstack/react-query';
import type { ResourceFacts,ActivityGroup,DependentGroup,FactTarget,ResourceApplicationGroup,ResourceImpact } from '@/generated/api-types';
import { resourceImpactQuery } from '@/api/resource-impact';
import { LibraryCounts } from '@/features/resources/Library';
import { openChange } from '@/features/change/target';
import { useViewShown } from '@/features/workbench/viewOpening';
import { DependentName } from './Storage';
import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { DetailCard } from '@/ui/DetailCard';
import { RelativeTime } from '@/ui/RelativeTime';
import { Input } from '@/ui/Input';
import { Button } from '@/ui/Button';
import { ErrorState } from '@/ui/ErrorState';
import { SkeletonRows } from '@/ui/Skeleton';

export function ImpactNames({ group, more = false, blocked, inline = false, mount = false }: {
  group: Pick<ActivityGroup, 'visible' | 'hidden'>; more?: boolean; blocked?: DependentGroup | null | undefined; inline?: boolean; mount?: boolean;
}) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const [search, setSearch] = useState('');
  const needle = search.trim().toLocaleLowerCase(locale);
  const visible = group.visible.filter((row) => row.name.toLocaleLowerCase(locale).includes(needle));
  const denied = new Set(blocked?.visible.map((row) => row.object?.id));
  return <div className={inline ? 'flex max-h-64 min-w-0 flex-col gap-1' : 'flex max-h-[min(22rem,var(--radix-popper-available-height,22rem))] w-[18rem] max-w-full flex-col gap-2 p-3'}>
    {(group.visible.length > 10 || search !== '') && <Input label={t(mount ? 'resourceImpact.findNames' : 'resourceImpact.search')} value={search} onChange={(event) => setSearch(event.target.value)} />}
    <ul className="flex min-h-0 min-w-0 flex-col gap-1 overflow-y-auto">{visible.map((row, index) => <li key={`${row.object?.id ?? 'hidden'}:${index}`} className="flex min-h-(--control-sm) min-w-0 items-center">{denied.has(row.object?.id)
      ? <span className="text-sm text-warning">{t('resourceDetails.mount.cannotSwitchOff', { name: row.name })}</span>
      : <DependentName row={row} />}</li>)}</ul>
    {visible.length === 0 && needle !== '' && <span className="text-sm text-text-muted">{t('resourceImpact.noNames')}</span>}
    {group.hidden > 0 && <p className="text-sm text-text-muted">{more ? t('resourceImpact.moreThreads', { count: group.hidden, number: formatNumber(group.hidden, locale) }) : t('storage.hidden', { number: formatNumber(group.hidden, locale) })}</p>}
    {blocked && blocked.hidden > 0 && <p className="text-sm text-warning">{t('resourceDetails.mount.cannotSwitchOffHidden', { count: blocked.hidden, number: formatNumber(blocked.hidden, locale) })}</p>}
  </div>;
}

/** These are the service's complete consequence groups, already restricted to this act by its producer. */
export function MountEffects({ facts, blocked }: { facts: ResourceFacts; blocked?: DependentGroup | null | undefined }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  return <div className="flex flex-wrap items-center gap-2">{facts.dependents.filter((group) => group.count > 0).map((group) => {
    const label = group.relation === 'attachment' ? t('resourceDetails.mount.detachNextStart', { count: group.count, number: formatNumber(group.count, locale) }) : t('resourceDetails.mount.withdrawNow', { count: group.count, number: formatNumber(group.count, locale) });
    if (group.relation === 'explicit_giving') return <div key={group.relation} className="flex w-full min-w-0 flex-col gap-1">
      <span className="text-sm font-medium">{label}</span>
      <ImpactNames group={group} blocked={blocked} inline mount />
    </div>;
    return <DetailCard key={group.relation} label={label} content={() => <ImpactNames group={group} mount />}><span className="text-sm text-text-muted underline decoration-dotted underline-offset-4">{label}</span></DetailCard>;
  })}</div>;
}

export function ActivityCount({group,kind}:{group:ActivityGroup;kind:'running'|'waiting'|'stopped'}) {
  const { t }=useTranslation();
  const { locale }=useFormatContext();
  if(group.count===0)return null;
  const label=t(`resourceImpact.${kind}`,{count:group.count,number:formatNumber(group.count,locale),threads:t('resourceImpact.threadCount',{count:group.threads,number:formatNumber(group.threads,locale)})});
  return <span className="flex min-w-0 flex-wrap items-center gap-x-1 text-sm text-text-muted tabular-nums"><DetailCard label={label} content={() => <ImpactNames group={group} more={kind==='waiting'} />}><span className="underline decoration-dotted underline-offset-4">{label}</span></DetailCard>{kind==='waiting' && group.since!==null && <span>· {t('resourceImpact.since')} <RelativeTime at={group.since} /></span>}</span>;
}

export function BindingCount({group}:{group:DependentGroup|undefined}) {
  const { t }=useTranslation();const { locale }=useFormatContext();
  if(group===undefined || group.count===0)return null;
  const label=t('resourceImpact.bound',{count:group.count,number:formatNumber(group.count,locale)});
  return <DetailCard label={label} content={() => <ImpactNames group={group} />}><span className="text-sm text-text-muted underline decoration-dotted underline-offset-4">{label}</span></DetailCard>;
}

export function ImpactCounts({impact,kind}:{impact:ResourceImpact;kind:'disable'|'enable'|'delete'}) {
  return <div className="flex min-w-0 flex-col gap-2">{kind==='enable'?<><ActivityCount group={impact.activity.waiting} kind="waiting" /><ActivityCount group={impact.activity.stopped} kind="stopped" /></>:<ActivityCount group={impact.activity.running} kind="running" />}<BindingCount group={impact.facts.dependents.find((group)=>group.relation==='binding')} /><ApplicationCounts impact={impact} kind={kind} /></div>;
}

function ApplicationCount({group,complete}:{group:ResourceApplicationGroup;complete:boolean}) {
  const {t}=useTranslation(); const {locale}=useFormatContext();
  const value=formatNumber(group.count,locale), number=complete?value:`≥${value}`;
  const values={count:group.count,number};
  const label=group.when==='now'&&group.object_kind==='thread'?t('resourceImpact.application.nowThreads',values)
    :group.when==='before_next_turn'&&group.object_kind==='thread'?t('resourceImpact.application.nextTurnThreads',values)
    :group.when==='updated'&&group.object_kind==='environment'?t('resourceImpact.application.updatedEnvironments',values)
    :group.when==='updated'&&group.object_kind==='provider'?t('resourceImpact.application.updatedProviders',values)
    :group.when==='when_made'&&group.object_kind==='environment'?t('resourceImpact.application.madeEnvironments',values):null;
  if(label===null||group.count===0)return null;
  const ids=group.apply_targets.filter((target)=>target.kind===group.object_kind).map((target)=>target.id);
  const apply=()=>{
    if(ids.length===0)return;
    if(group.object_kind==='environment')openChange({kind:'environments',ids},{kind:'update'});
    else if(group.object_kind==='provider')openChange({kind:'providers',ids},{kind:'update'});
  };
  return <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm text-text-muted tabular-nums">
    {group.visible.length===0 ? <span>{label}</span>
      : <DetailCard label={label} content={()=><ImpactNames group={group}/>}><span className="underline decoration-dotted underline-offset-4">{label}</span></DetailCard>}
    {group.apply!==null&&<Button size="sm" variant="ghost" blocked={ids.length===0} reason={ids.length===0?t('resources.act.manageRequired'):undefined} onClick={apply}>{t('change.env.menu.update')}</Button>}
  </span>;
}

/** The groups of one read, by when each reaches the work: a resource's impact and a setting's reach give the same ones. `inline` sets them side by side, as the line beside a saved value does. */
export function ApplicationGroups({applications,complete,kind='change',inline=false}:{applications:ResourceApplicationGroup[];complete:boolean;kind?:'change'|'disable'|'enable'|'delete';inline?:boolean}) {
  const {t}=useTranslation();
  return <div className={inline?'flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1':'flex min-w-0 flex-col gap-1'}>
    {!complete&&<span role="status" className="text-sm text-text-muted">{t('resourceImpact.applicationIncomplete')}</span>}
    {applications.filter((group)=>group.when!=='now'||kind==='disable'||kind==='delete').map((group)=><ApplicationCount key={`${group.when}:${group.object_kind}`} group={group} complete={complete}/>)}
  </div>;
}

export function ApplicationCounts({impact,kind='change'}:{impact:ResourceImpact;kind?:'change'|'disable'|'enable'|'delete'}) {
  return <ApplicationGroups applications={impact.applications} complete={impact.application_complete} kind={kind}/>;
}

export function ApplicationPreview({read,kind='change'}:{read:UseQueryResult<ResourceImpact>;kind?:'change'|'disable'|'enable'|'delete'}) {
  if(read.isError)return <ErrorState compact error={read.error} onRetry={()=>void read.refetch()}/>;
  if(read.data===undefined)return <SkeletonRows read={read} rows={2}/>;
  return <ApplicationCounts impact={read.data} kind={kind}/>;
}

/**
 * Where a change reaches is opened on Show. An act that refuses work in progress now (`interrupts`: an MCP server switched
 * off refuses the calls of the threads using it) also says at once, in the same line, how many threads that is, so an
 * operator always knows; nothing waits for that count.
 */
export function ApplicationTip({ target, publication = false, kind = 'change', interrupts = false }: {
  target: FactTarget; publication?: boolean; kind?: 'change' | 'disable' | 'enable' | 'delete'; interrupts?: boolean;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const shown = useViewShown();
  const read = useQuery({ ...resourceImpactQuery(target, publication ? { skill_publication: true } : {}), enabled: (open || interrupts) && shown });
  const now = interrupts && read.data !== undefined ? read.data.applications.filter((group) => group.when === 'now') : [];
  return <div>
    <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
      {now.map((group) => <ApplicationCount key={group.object_kind} group={group} complete={read.data?.application_complete ?? true} />)}
      <Button size="sm" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>{t('resourceImpact.showUses')}</Button>
    </div>
    {open && <>
      {read.isSuccess && <LibraryCounts facts={read.data.facts} />}
      {/* What it refuses now is already said in the line above. */}
      <ApplicationPreview read={read} kind={interrupts ? 'change' : kind} />
    </>}
  </div>;
}

export function StopTip({read, kind}: {read: UseQueryResult<ResourceImpact>; kind: 'disable' | 'delete'}) {
  const {t} = useTranslation();
  const [open, setOpen] = useState(false);
  return <div>
    <div className="flex flex-wrap items-baseline gap-2">
      {read.isSuccess ? <ActivityCount group={read.data.activity.running} kind="running" />
        : <span className="text-sm text-warning-text">{t('resourceImpact.stopTip')}</span>}
      <Button size="sm" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>{t('resourceImpact.showUses')}</Button>
    </div>
    {open && <>
      {read.isSuccess && <BindingCount group={read.data.facts.dependents.find(group => group.relation === 'binding')} />}
      <ApplicationPreview read={read} kind={kind} />
    </>}
  </div>;
}

/** What would stop the first message of a thread, said before Create, each with its one act.
 *
 * Nothing is asked of the server that the first message does not meet: the stops are the ones the composer, the environment's
 * preparation and the turn name today, read from the same facts (the environment's tool access report, the place's Tool access
 * setting, the folder the environment says is there, the environment's writes and its manager). A stop that cannot be mended
 * from here is not shown without whom to ask, and one that has an act keeps Create from starting a thread that could not go on.
 *
 * Tool access the environment cannot enforce is mended by one choice, kept for the person's next threads in that
 * environment (in their interface state, beside the other things the interface remembers for them).
 */
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ShieldAlert } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { environmentQuery } from '@/api/environments';
import { meStateKey, meStateQuery, setMeState } from '@/api/personal';
import { settingsQuery } from '@/api/settings';
import { runsAs } from '@/features/composer/SandboxShortfall';
import type { SandboxMode } from '@/generated/api-types';
import { offeredChoice } from '@/i18n/choices';
import { denial, holds } from '@/lib/permissions';
import { Button } from '@/ui/Button';

import type { Resolved } from './choices';
import { useDirectoryFound } from './DirectorySign';

const MODES: readonly string[] = ['read_only', 'workspace', 'open'];
const KEPT = 'tool_access';

/** The tool access a person chose to run with in an environment where its enforcement was not there, by environment. */
function keptOf(state: Record<string, unknown> | undefined, environment: string | null): SandboxMode | null {
  const held = typeof state?.interface === 'object' && state.interface !== null ? Reflect.get(state.interface, KEPT) as unknown : null;
  const mode = environment === null || typeof held !== 'object' || held === null ? null : Reflect.get(held, environment) as unknown;
  return typeof mode === 'string' && MODES.includes(mode) ? mode as SandboxMode : null;
}

export interface Stops {
  /** The words of the first stop that keeps Create from starting a thread that could not go on; null when none. */
  blocking: string | null;
  /** The tool access the thread is started with, where the person chose it for a stop. */
  toolAccess: SandboxMode | null;
  view: ReactNode;
}

export function useStartStops({ parentId, resolved, directory, onDirectory, onLeave, enabled }: {
  parentId: string; resolved: Resolved | null; directory: string; onDirectory: (directory: string) => void; onLeave: () => void; enabled: boolean;
}): Stops {
  const { t } = useTranslation();
  const cache = useQueryClient();
  const environmentRow = resolved === null || resolved.fresh ? null : resolved.environment;
  const environmentId = environmentRow?.environment.id ?? null;
  const typed = directory.trim();
  const executor = resolved?.arrangements.find((row) => row.type === resolved.arrangement)?.entry.executor;
  const throughExecutor = executor !== undefined && executor !== null;
  const read = useQuery({ ...environmentQuery(environmentId ?? ''), enabled: enabled && environmentId !== null && (throughExecutor || typed !== '') });
  const settings = useQuery({ ...settingsQuery(parentId), enabled: enabled && environmentId !== null && throughExecutor });
  const kept = keptOf(useQuery({ ...meStateQuery, enabled, staleTime: Infinity }).data, environmentId);
  const [chosen, setChosen] = useState<{ environment: string; mode: SandboxMode | null } | null>(null);
  const folder = useDirectoryFound(environmentId, typed);
  const environment = read.data;
  const lines: ReactNode[] = [];
  let blocking: string | null = null;
  let toolAccess: SandboxMode | null = null;

  // Tool access the environment cannot enforce: the cause as the machine reports it, and the one choice that runs as it allows.
  const report = environment?.sandbox_readiness?.sandbox;
  const entry = settings.data?.find((entry) => entry.key === 'sandbox.mode');
  const asked = entry?.value;
  // A level somebody set (a person, a place, the organization or the system) stops a thread that cannot enforce it; the
  // built-in default does not: the thread takes the strictest level the machine can enforce.
  const set = entry !== undefined && entry.source.scope !== 'default' && entry.source.scope !== 'environment';
  const requested: SandboxMode | null = typeof asked === 'string' && MODES.includes(asked) ? asked as SandboxMode : null;
  if (set && throughExecutor && environment !== undefined && report !== undefined && requested !== null && !report.enforceable.includes(requested)) {
    const short = { ...report, requested };
    const target = runsAs(short);
    if (target !== null) {
      const mode = offeredChoice(t, 'sandboxLevel', requested)?.name ?? requested;
      const name = offeredChoice(t, 'sandboxLevel', target)?.name ?? target;
      const machine = environment.machine?.name ?? environment.name;
      // The machine's own report where it gives one; otherwise what is known, that no tool set offered there enforces it.
      const why = (report.reason ?? t('start.stops.noneEnforces', { machine })).replace(/\.$/, '');
      const own = chosen?.environment === environmentId ? chosen.mode : undefined;
      const mine = own === undefined ? kept === target ? target : null : own;
      const remember = (next: SandboxMode | null) => {
        if (environmentId === null) return;
        setChosen({ environment: environmentId, mode: next });
        const state = cache.getQueryData<Record<string, unknown>>(meStateKey) ?? {};
        const own = typeof state.interface === 'object' && state.interface !== null ? state.interface : {};
        const held = Reflect.get(own, KEPT) as unknown;
        const map = typeof held === 'object' && held !== null ? { ...held } : {};
        if (next === null) Reflect.deleteProperty(map, environmentId); else Reflect.set(map, environmentId, next);
        const value = { ...own, [KEPT]: map };
        cache.setQueryData(meStateKey, { ...state, interface: value });
        void setMeState('interface', value).catch(() => { void cache.invalidateQueries({ queryKey: meStateKey }); });
      };
      if (mine === null) {
        const words = t('sandboxReadiness.cannot', { mode, place: entry.source.node?.name ?? environment.name, machine, cause: why });
        blocking = words;
        lines.push(<div key="tools" role="status" className="flex min-w-0 items-start gap-2 text-sm text-warning-text" data-start-stop="tool-access">
          <ShieldAlert className="mt-0.5 size-4 shrink-0" aria-hidden />
          <span className="min-w-0 flex-1 wrap-anywhere">{words}</span>
          <Button size="sm" variant="secondary" className="shrink-0" onClick={() => remember(target)}>{t('start.stops.useHere', { mode: name })}</Button>
        </div>);
      } else {
        toolAccess = mine;
        const used = offeredChoice(t, 'sandboxLevel', mine)?.name ?? mine;
        lines.push(<div key="tools" role="status" className="flex min-w-0 items-start gap-2 text-sm text-text-muted" data-start-stop="tool-access-chosen">
          <span className="min-w-0 flex-1 wrap-anywhere">{t('start.stops.usedHere', { mode: used, machine })}</span>
          <Button size="sm" variant="ghost" className="shrink-0" onClick={() => remember(null)}>{t('start.stops.undo')}</Button>
        </div>);
      }
    }
  }

  // A folder that is not in the environment, where the machine takes no writes or the person does not manage the environment.
  if (environment !== undefined && folder.missing && typed !== '') {
    const own = <Button size="sm" variant="secondary" className="shrink-0" onClick={() => onDirectory('')}>{t('start.stops.ownFolder', { environment: environment.name })}</Button>;
    const manages = holds(environment.access, 'environment.manage');
    if (!environment.remote_write) {
      const words = t('start.stops.noWrites', { folder: typed, environment: environment.name, machine: environment.machine?.name ?? environment.name });
      blocking ??= words;
      lines.push(<div key="writes" role="status" className="flex min-w-0 flex-wrap items-start gap-x-2 gap-y-1 text-sm text-warning-text" data-start-stop="no-writes">
        <span className="min-w-0 flex-1 wrap-anywhere">{words}</span>
        {own}
        {environment.machine !== null && <Link to="/resources/machines/$id" params={{ id: environment.machine.id }} search={{ tab: 'policy' }} className="shrink-0 text-accent-text hover:underline" onClick={onLeave}>{t('start.stops.allowWrites', { machine: environment.machine.name })}</Link>}
      </div>);
    }
    if (!manages) {
      const words = denial(t, 'environment.manage', environment.name, environment.owner);
      blocking ??= words;
      lines.push(<div key="manage" role="status" className="flex min-w-0 flex-wrap items-start gap-x-2 gap-y-1 text-sm text-warning-text" data-start-stop="not-manager">
        <span className="min-w-0 flex-1 wrap-anywhere">{words}</span>
        {environment.remote_write ? own : null}
      </div>);
    }
  }

  return { blocking, toolAccess, view: lines.length === 0 ? null : <div className="flex basis-full flex-col gap-2" data-start-stops>{lines}</div> };
}

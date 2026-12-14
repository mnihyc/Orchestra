/** The two doors a machine's own policy keeps shut for Orch as shipped (`environment.remote_write`, `environment.terminal`), as the
 * page knows them: from what the environment reports of its machine, once, for every act that would be refused there. */
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';

import type { Environment } from '@/generated/api-types';
import { CommandBox } from '@/features/resources/Facts';
import { holds } from '@/lib/permissions';
import { cx } from '@/ui/cx';
import { useEnvironment } from './door';

export type MachineDoor = 'files' | 'terminal';
const KEYS = { files: 'environment.remote_write', terminal: 'environment.terminal' } as const;

const record = (value: unknown): Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : {};

/** The machine's own policy keeps the door shut: its owner has not allowed it. `handedOver` is whether the owner gave Orch that
 * key, so that its switch can be turned from here. Null where the door is open or the machine has not reported its policy. */
export function machineShuts(environment: Environment | undefined, door: MachineDoor): { key: string; handedOver: boolean; command: string } | null {
  const policy = record(record(environment?.facts).machine_policy);
  const key = KEYS[door];
  if (policy[key] !== false) return null;
  const handed = policy.handed_over;
  return { key, handedOver: Array.isArray(handed) && handed.includes(key), command: `orch-connector policy set ${key} true` };
}

/** Whether the door is shut by the machine and not to be opened from here: its switch cannot help, only the machine's own command. */
export function shutToOrch(environment: Environment | undefined, door: MachineDoor): boolean {
  const shut = machineShuts(environment, door);
  return shut !== null && !shut.handedOver;
}

/** The refusal as its sentence and, for whoever manages the environment, the command to run on the machine: "<machine> takes no files from Orch." */
export interface ShutParts { sentence: string; command: string | null; machine: string }

export function shutParts(t: TFunction, environment: Environment, door: MachineDoor): ShutParts {
  const machine = environment.machine?.name ?? environment.name;
  const shut = machineShuts(environment, door);
  // Whoever manages the environment is given the way out in place of the request to ask the machine's owner.
  if (shut !== null && holds(environment.access, 'environment.manage')) {
    return { sentence: `${t(door === 'files' ? 'files.menu.why.noWrites' : 'terminal.refused.machineOff', { machine })} ${t('files.menu.why.allowOn', { machine })}`, command: shut.command, machine };
  }
  return { sentence: t(door === 'files' ? 'files.menu.why.noWrites' : 'terminal.refused.machine_policy', { machine }), command: null, machine };
}

/** The refusal in one string (a tooltip, a toast): the sentence, then the command where there is one. */
export function shutWords(t: TFunction, environment: Environment, door: MachineDoor): string {
  const { sentence, command, machine } = shutParts(t, environment, door);
  if (command === null) return sentence;
  return `${t(door === 'files' ? 'files.menu.why.noWrites' : 'terminal.refused.machineOff', { machine })} ${t('files.menu.why.allow', { machine, command })}`;
}

/** The same sentence for a place that has room: the command stands in the product's command box with its copy act. */
export function ShutWords({ parts, className }: { parts: ShutParts; className?: string }) {
  const { t } = useTranslation();
  return <div className={cx('flex min-w-0 flex-col gap-1', className)} data-shut-words>
    <span className="wrap-anywhere">{parts.sentence}</span>
    {parts.command !== null && <CommandBox command={parts.command} label={t('files.menu.why.copy')} />}
  </div>;
}

/** Why an act that changes files is refused where the environment takes none from Orch; null where it takes them. The one question
 * every such act asks (restore, undo, retry with a restore, save, new file), answered from the environment already read. */
export function noFilesReason(t: TFunction, environment: Environment | undefined): string | null {
  if (environment === undefined || environment.remote_write) return null;
  return environment.machine === null ? t('files.menu.why.noWritesHere') : shutWords(t, environment, 'files');
}

/** The same refusal in parts, where the room allows a command box; null where files are taken. */
export function noFilesParts(t: TFunction, environment: Environment | undefined): ShutParts | null {
  if (environment === undefined || environment.remote_write) return null;
  return environment.machine === null ? { sentence: t('files.menu.why.noWritesHere'), command: null, machine: environment.name } : shutParts(t, environment, 'files');
}

/** The same, for a component of a thread: reads the environment (shared with the Files panel) only where `wanted`. */
export function useNoFilesReason(environmentId: string | null | undefined, wanted = true): string | null {
  const { t } = useTranslation();
  const { environment } = useEnvironment(wanted ? environmentId ?? null : null);
  return noFilesReason(t, environment);
}

/** One line under a switch the machine keeps shut: what the machine takes no more of, and the command to run on it. */
export function ShutDoorNote({ environment, door }: { environment: Environment; door: MachineDoor }) {
  const { t } = useTranslation();
  if (!shutToOrch(environment, door)) return null;
  return <div className="text-xs text-text-muted" data-machine-door={door}><ShutWords parts={shutParts(t, environment, door)} /></div>;
}

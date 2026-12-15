/** The folder a new machine is for, and the first environment made there.
 *
 * Add machine asks for one folder to work in; the installer makes it and offers it as the machine's directory for
 * environments. When the machine is online and reports that directory, the dialog registers one environment there by
 * the request the machine's page sends for "Register an environment", and says so in one line.
 */
import { useMutation, useQuery } from '@tanstack/react-query';
import { useEffect, useRef } from 'react';

import { ReceiptAcknowledged } from '@/api/client';
import { registerEnvironment } from '@/api/environments';
import { machineQuery } from '@/api/resources';
import { allowedRoots, readMachineFacts } from '@/features/resources/machines/facts';
import type { Machine, MachineOs } from '@/generated/api-types';
import { useActKey } from '@/lib/forms';

/** What the folder starts as: the person's own place on the machine, in the machine's way of writing it. */
export function defaultFolder(os: MachineOs): string {
  return os === 'windows' ? '%USERPROFILE%\\orch' : '~/orch';
}

const slashed = (path: string): string => path.replace(/\\/gu, '/').replace(/\/+$/u, '');

/** The part of a folder under the person's home as the installer reads it (`~/orch`, `%USERPROFILE%\orch`), or null for another path. */
function underHome(folder: string): string | null {
  const text = slashed(folder.trim());
  const match = /^(?:~|%USERPROFILE%|\$HOME)\/(.+)$/iu.exec(text);
  return match?.[1] ?? null;
}

/** The last part of the folder: what the environment is named after. */
export function folderName(folder: string): string {
  const parts = slashed(folder.trim()).split('/').filter((part) => part !== '');
  return parts.at(-1) ?? folder;
}

/** The directory the machine reports for the folder that was asked for: the one ending in the same path under the home, or the same absolute path. */
export function reportedFolder(roots: readonly string[], folder: string): string | null {
  const home = underHome(folder);
  const wanted = slashed(folder.trim());
  return roots.find((root) => {
    const have = slashed(root);
    return home === null ? have === wanted : have.toLowerCase().endsWith('/' + home.toLowerCase());
  }) ?? null;
}

export interface FirstEnvironment {
  /** Online, with nothing yet said of its directories: the dialog waits for them. */
  checking: boolean;
  /** The machine reports directories, and the folder is not among them: the dialog leaves it to the machine's page. */
  missing: boolean;
  /** The directory the environment is made in. */
  root: string | null;
  pending: boolean;
  environmentId: string | null;
  name: string;
  error: unknown;
}

/** Registers the first environment once the machine, online, reports the folder among its directories. */
export function useFirstEnvironment(machineId: string | undefined, online: boolean, folder: string, wanted: boolean): FirstEnvironment {
  const key = useActKey();
  const sent = useRef(false);
  const row = useQuery({ ...machineQuery(machineId ?? ''), enabled: wanted && online && machineId !== undefined });
  const machine: Machine | undefined = row.data;
  const policy = machine === undefined ? null : readMachineFacts(machine.facts).policy;
  const roots = machine === undefined || policy === null ? null : allowedRoots(readMachineFacts(machine.facts));
  const root = roots === null ? null : reportedFolder(roots, folder);
  const name = machine === undefined ? '' : `${machine.name} · ${folderName(folder)}`;
  const register = useMutation({
    // The server may answer a write that went through with its receipt alone, when what it made changed while the answer was being
    // read: the environment is made, and its receipt names it. A step the dialog takes by itself goes on from it.
    mutationFn: async (body: { name: string; root: string }) => {
      try { return await registerEnvironment(machineId ?? '', body, key(body)); }
      catch (error) {
        if (error instanceof ReceiptAcknowledged) return { environment_id: error.receipt.environment_id };
        throw error;
      }
    },
  });
  const { mutate } = register;
  useEffect(() => {
    if (!wanted || !online || machine === undefined || root === null || sent.current) return;
    sent.current = true;
    mutate({ name, root });
  }, [wanted, online, machine, root, name, mutate]);
  const made = register.data;
  return {
    checking: wanted && online && roots === null,
    missing: wanted && online && roots !== null && root === null,
    root,
    pending: register.isPending || (root !== null && !register.isError && made === undefined),
    environmentId: made === undefined ? null : 'environment_id' in made ? String(made.environment_id) : made.id,
    name,
    error: register.error,
  };
}
